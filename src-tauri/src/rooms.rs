//! A room bridges Minecraft's local TCP connection over WebRTC when possible.
//! The room service only signals peers; game packets use the direct data channel.
//! Local sockets are always bound/connected to loopback; no router changes are needed.

use std::{
    collections::{HashMap, HashSet},
    future::pending,
    net::SocketAddr,
    sync::Arc,
    sync::OnceLock,
};

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use futures::{SinkExt, StreamExt};
use serde::Serialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter};
use tokio::{
    io::{AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{mpsc, watch, Mutex},
    task::JoinSet,
    time::{timeout, Duration, Instant},
};
use tokio_tungstenite::{
    connect_async_with_config,
    tungstenite::{protocol::WebSocketConfig, Message},
};

const ROOM_URL: &str = "wss://rooms.chillpaiper.ru/rooms";
const CODE_ALPHABET: &str = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const MAX_CONTROL_BYTES: usize = 20 * 1024;
const MAX_FRAME_BYTES: usize = 16 * 1024 + 5;
const MAX_WS_MESSAGE_BYTES: usize = 32 * 1024;
const MAX_CONNECTIONS: usize = 32;
const MAX_PENDING: usize = 32;
const OUTBOUND_CAPACITY: usize = 128;
const CONNECTION_QUEUE_CAPACITY: usize = 64;
const MAX_EARLY_DIRECT_FRAMES: usize = 16;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(12);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(12);
const LOCAL_CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
const QUEUE_TIMEOUT: Duration = Duration::from_secs(8);
const LOCAL_WRITE_TIMEOUT: Duration = Duration::from_secs(8);
const OPEN_TIMEOUT: Duration = Duration::from_secs(15);
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(25);
const HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(80);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Host,
    Guest,
}

impl Mode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Host => "host",
            Self::Guest => "guest",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RoomStatus {
    state: String,
    mode: Option<String>,
    code: Option<String>,
    participants: u32,
    local_address: Option<String>,
    host_port: Option<u16>,
    error: Option<String>,
}

impl Default for RoomStatus {
    fn default() -> Self {
        Self {
            state: "idle".into(),
            mode: None,
            code: None,
            participants: 0,
            local_address: None,
            host_port: None,
            error: None,
        }
    }
}

#[derive(Default)]
struct Runtime {
    generation: u64,
    status: RoomStatus,
    stop: Option<watch::Sender<bool>>,
    control: Option<mpsc::Sender<PeerCommand>>,
}

enum PeerCommand {
    Signal {
        peer_id: Option<String>,
        signal: Value,
    },
    State {
        peer_id: Option<String>,
        ready: bool,
    },
    Frame {
        peer_id: String,
        bytes: Vec<u8>,
    },
}

#[derive(Clone, Debug)]
struct ChannelRoute {
    peer_id: String,
    direct: bool,
}

static RUNTIME: OnceLock<Arc<Mutex<Runtime>>> = OnceLock::new();

fn runtime() -> Arc<Mutex<Runtime>> {
    RUNTIME
        .get_or_init(|| Arc::new(Mutex::new(Runtime::default())))
        .clone()
}

fn emit_status(app: &AppHandle, status: &RoomStatus) {
    let _ = app.emit("room-status", status.clone());
}

async fn begin(app: &AppHandle, mode: Mode, code: Option<String>, host_port: Option<u16>) -> u64 {
    let state = runtime();
    let mut guard = state.lock().await;
    if let Some(stop) = guard.stop.take() {
        let _ = stop.send(true);
    }
    guard.control = None;
    guard.generation = guard.generation.wrapping_add(1);
    guard.status = RoomStatus {
        state: "connecting".into(),
        mode: Some(mode.as_str().into()),
        code,
        participants: 0,
        local_address: None,
        host_port,
        error: None,
    };
    emit_status(app, &guard.status);
    guard.generation
}

async fn set_status_if_current(
    app: &AppHandle,
    generation: u64,
    update: impl FnOnce(&mut RoomStatus),
) -> bool {
    let state = runtime();
    let mut guard = state.lock().await;
    if guard.generation != generation {
        return false;
    }
    update(&mut guard.status);
    emit_status(app, &guard.status);
    true
}

async fn fail_connect(app: &AppHandle, generation: u64, error: String) -> String {
    let _ = set_status_if_current(app, generation, |status| {
        status.state = "error".into();
        status.error = Some(error.clone());
    })
    .await;
    error
}

fn room_url() -> String {
    #[cfg(debug_assertions)]
    if let Ok(url) = std::env::var("CHILL_ROOM_WS_URL") {
        if url.starts_with("ws://127.0.0.1:") || url.starts_with("ws://localhost:") {
            return url;
        }
    }
    ROOM_URL.into()
}

fn normalize_code(input: &str) -> Result<String, String> {
    let normalized: String = input
        .chars()
        .filter(|c| !c.is_ascii_whitespace() && *c != '-')
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if normalized.len() != 26 || !normalized.chars().all(|c| CODE_ALPHABET.contains(c)) {
        return Err("Код комнаты должен содержать 26 символов без I, O, 0 и 1".into());
    }
    Ok(normalized)
}

fn valid_server_code(value: &Value) -> Result<String, String> {
    let raw = value
        .get("code")
        .and_then(Value::as_str)
        .ok_or("Сервер не прислал код комнаты")?;
    normalize_code(raw)
}

fn participant_count(value: &Value, fallback: u32) -> u32 {
    value
        .get("participants")
        .or_else(|| value.get("count"))
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(fallback)
}

fn control_message(message: Message) -> Result<Value, String> {
    let Message::Text(text) = message else {
        return Err("Сервер прислал неожиданный ответ".into());
    };
    if text.len() > MAX_CONTROL_BYTES {
        return Err("Ответ сервера слишком большой".into());
    }
    serde_json::from_str(&text).map_err(|_| "Некорректный ответ сервера".into())
}

async fn connect_room(
    app: AppHandle,
    mode: Mode,
    code: Option<String>,
    host_port: Option<u16>,
) -> Result<RoomStatus, String> {
    // Other dependencies can enable a second rustls backend. Without an
    // explicit provider, the first WSS connection panics inside rustls.
    let _ = rustls::crypto::ring::default_provider().install_default();
    let generation = begin(&app, mode, code.clone(), host_port).await;

    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_WS_MESSAGE_BYTES))
        .max_frame_size(Some(MAX_WS_MESSAGE_BYTES))
        .max_write_buffer_size(1024 * 1024);
    let (mut ws, _) = match timeout(
        CONNECT_TIMEOUT,
        connect_async_with_config(room_url(), Some(config), false),
    )
    .await
    {
        Ok(Ok(result)) => result,
        Ok(Err(e)) => {
            return Err(
                fail_connect(&app, generation, format!("Сервер комнат недоступен: {e}")).await,
            )
        }
        Err(_) => {
            return Err(
                fail_connect(&app, generation, "Сервер комнат не ответил вовремя".into()).await,
            )
        }
    };

    let request = match mode {
        Mode::Host => json!({ "type": "create", "hostPort": host_port }),
        Mode::Guest => json!({ "type": "join", "code": code.as_deref().unwrap_or_default() }),
    };
    if let Err(e) = ws.send(Message::Text(request.to_string().into())).await {
        return Err(fail_connect(
            &app,
            generation,
            format!("Не удалось отправить запрос комнаты: {e}"),
        )
        .await);
    }

    let expected = if mode == Mode::Host {
        "created"
    } else {
        "joined"
    };
    let response = match timeout(HANDSHAKE_TIMEOUT, ws.next()).await {
        Ok(Some(Ok(message))) => match control_message(message) {
            Ok(value) => value,
            Err(e) => return Err(fail_connect(&app, generation, e).await),
        },
        Ok(Some(Err(e))) => {
            return Err(fail_connect(&app, generation, format!("Ошибка ответа сервера: {e}")).await)
        }
        Ok(None) => {
            return Err(fail_connect(&app, generation, "Сервер закрыл соединение".into()).await)
        }
        Err(_) => {
            return Err(fail_connect(&app, generation, "Сервер не подтвердил комнату".into()).await)
        }
    };
    if response.get("type").and_then(Value::as_str) == Some("error") {
        let message = response
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("Не удалось создать или открыть комнату")
            .to_string();
        return Err(fail_connect(&app, generation, message).await);
    }
    if response.get("type").and_then(Value::as_str) != Some(expected) {
        return Err(
            fail_connect(&app, generation, "Неожиданный ответ сервера комнат".into()).await,
        );
    }
    let server_code = match valid_server_code(&response) {
        Ok(code) => code,
        Err(e) => {
            return Err(
                fail_connect(&app, generation, format!("Некорректный ответ сервера: {e}")).await,
            )
        }
    };
    if let Some(join_code) = &code {
        if *join_code != server_code {
            return Err(
                fail_connect(&app, generation, "Сервер подтвердил другую комнату".into()).await,
            );
        }
    }
    let host_port = if mode == Mode::Guest {
        response
            .get("hostPort")
            .and_then(Value::as_u64)
            .and_then(|port| u16::try_from(port).ok())
            .filter(|port| *port > 0)
    } else {
        host_port
    };
    // The guest's loopback port is a local forwarding endpoint. Prefer the
    // world's port so both screens agree, but another local program may own it.
    let guest_listener = if mode == Mode::Guest {
        let preferred = if let Some(port) = host_port {
            TcpListener::bind(("127.0.0.1", port)).await.ok()
        } else {
            None
        };
        match preferred {
            Some(listener) => Some(listener),
            None => match TcpListener::bind("127.0.0.1:0").await {
                Ok(listener) => Some(listener),
                Err(e) => {
                    return Err(fail_connect(
                        &app,
                        generation,
                        format!("Не удалось открыть локальный порт: {e}"),
                    )
                    .await)
                }
            },
        }
    } else {
        None
    };
    let local_address = match &guest_listener {
        Some(listener) => match listener.local_addr() {
            Ok(address) => Some(address.to_string()),
            Err(e) => {
                return Err(fail_connect(
                    &app,
                    generation,
                    format!("Локальный порт недоступен: {e}"),
                )
                .await)
            }
        },
        None => None,
    };
    let status = RoomStatus {
        state: "connected".into(),
        mode: Some(mode.as_str().into()),
        code: Some(server_code),
        participants: participant_count(&response, 1),
        local_address,
        host_port,
        error: None,
    };
    let (stop_tx, stop_rx) = watch::channel(false);
    let (control_tx, control_rx) = mpsc::channel::<PeerCommand>(OUTBOUND_CAPACITY);
    {
        let state = runtime();
        let mut guard = state.lock().await;
        if guard.generation != generation {
            return Err("Запрос комнаты был отменён".into());
        }
        guard.status = status.clone();
        guard.stop = Some(stop_tx);
        guard.control = Some(control_tx);
        emit_status(&app, &guard.status);
    }
    tokio::spawn(run_room_worker(
        app,
        generation,
        mode,
        host_port,
        guest_listener,
        ws,
        stop_rx,
        control_rx,
    ));
    Ok(status)
}

#[tauri::command]
pub async fn room_create(app: AppHandle, port: u16) -> Result<RoomStatus, String> {
    if port == 0 {
        return Err("Укажите порт мира Minecraft от 1 до 65535".into());
    }
    connect_room(app, Mode::Host, None, Some(port)).await
}

#[tauri::command]
pub async fn room_join(app: AppHandle, code: String) -> Result<RoomStatus, String> {
    let code = normalize_code(&code)?;
    connect_room(app, Mode::Guest, Some(code), None).await
}

#[tauri::command]
pub async fn room_leave(app: AppHandle) -> Result<(), String> {
    let state = runtime();
    let mut guard = state.lock().await;
    guard.generation = guard.generation.wrapping_add(1);
    if let Some(stop) = guard.stop.take() {
        let _ = stop.send(true);
    }
    guard.control = None;
    guard.status = RoomStatus::default();
    emit_status(&app, &guard.status);
    Ok(())
}

#[tauri::command]
pub async fn room_status() -> RoomStatus {
    runtime().lock().await.status.clone()
}

async fn send_peer_command(command: PeerCommand) -> Result<(), String> {
    let sender = runtime()
        .lock()
        .await
        .control
        .clone()
        .ok_or("Комната не подключена")?;
    sender
        .try_send(command)
        .map_err(|_| "Очередь комнаты заполнена".into())
}

fn valid_peer_id(peer_id: &str) -> bool {
    peer_id == "host" || uuid::Uuid::parse_str(peer_id).is_ok()
}

#[tauri::command]
pub async fn room_signal(peer_id: Option<String>, signal: Value) -> Result<(), String> {
    if peer_id.as_deref().is_some_and(|id| !valid_peer_id(id))
        || serde_json::to_vec(&signal).map_or(true, |bytes| bytes.len() > 12 * 1024)
        || !matches!(
            signal.get("kind").and_then(Value::as_str),
            Some("offer" | "answer" | "candidate")
        )
    {
        return Err("Некорректный сигнал подключения".into());
    }
    send_peer_command(PeerCommand::Signal { peer_id, signal }).await
}

#[tauri::command]
pub async fn room_p2p_state(peer_id: Option<String>, ready: bool) -> Result<(), String> {
    if peer_id.as_deref().is_some_and(|id| !valid_peer_id(id)) {
        return Err("Некорректный участник комнаты".into());
    }
    send_peer_command(PeerCommand::State { peer_id, ready }).await
}

#[tauri::command]
pub async fn room_p2p_frame(peer_id: String, data: String) -> Result<(), String> {
    if !valid_peer_id(&peer_id) || data.len() > MAX_FRAME_BYTES * 2 {
        return Err("Некорректный пакет комнаты".into());
    }
    let bytes = BASE64
        .decode(data)
        .map_err(|_| "Некорректный пакет комнаты")?;
    let (op, _, _) = parse_frame(&bytes)?;
    if op != 1 {
        return Err("Некорректный пакет комнаты".into());
    }
    send_peer_command(PeerCommand::Frame { peer_id, bytes }).await
}

fn frame(op: u8, id: u32, payload: &[u8]) -> Vec<u8> {
    let mut result = Vec::with_capacity(5 + payload.len());
    result.push(op);
    result.extend_from_slice(&id.to_be_bytes());
    result.extend_from_slice(payload);
    result
}

fn parse_frame(bytes: &[u8]) -> Result<(u8, u32, &[u8]), String> {
    if bytes.len() < 5 || bytes.len() > MAX_FRAME_BYTES {
        return Err("Неверный размер пакета комнаты".into());
    }
    let op = bytes[0];
    let id = u32::from_be_bytes(bytes[1..5].try_into().unwrap());
    if id == 0 || !(op == 1 || op == 2) || (op == 2 && bytes.len() != 5) {
        return Err("Неверный пакет комнаты".into());
    }
    Ok((op, id, &bytes[5..]))
}

struct PendingGuest {
    stream: TcpStream,
    created: Instant,
}

struct BridgeHandle {
    inbound: mpsc::Sender<Vec<u8>>,
    stop: watch::Sender<bool>,
}

enum InternalEvent {
    HostConnected(u32, Result<TcpStream, String>),
    BridgeClosed(u32),
}

fn spawn_bridge(
    id: u32,
    stream: TcpStream,
    ws_tx: mpsc::Sender<Message>,
    internal_tx: mpsc::Sender<InternalEvent>,
    children: &mut JoinSet<()>,
    bridges: &mut HashMap<u32, BridgeHandle>,
) {
    let (inbound_tx, inbound_rx) = mpsc::channel(CONNECTION_QUEUE_CAPACITY);
    let (stop_tx, stop_rx) = watch::channel(false);
    bridges.insert(
        id,
        BridgeHandle {
            inbound: inbound_tx,
            stop: stop_tx,
        },
    );
    children.spawn(async move {
        relay_tcp(id, stream, inbound_rx, ws_tx, stop_rx).await;
        let _ = internal_tx.send(InternalEvent::BridgeClosed(id)).await;
    });
}

// A channel can be closed by the guest while the local TCP dial is still in
// progress. Its late result must never create a bridge or acknowledge the
// already removed channel to the relay.
fn finish_host_dial(
    id: u32,
    result: Result<TcpStream, String>,
    host_dials: &mut HashSet<u32>,
    bridges: &mut HashMap<u32, BridgeHandle>,
    outbound_tx: &mpsc::Sender<Message>,
    internal_tx: &mpsc::Sender<InternalEvent>,
    children: &mut JoinSet<()>,
) -> Option<Message> {
    if !host_dials.remove(&id) {
        return None;
    }
    match result {
        Ok(stream) if bridges.len() < MAX_CONNECTIONS => {
            spawn_bridge(
                id,
                stream,
                outbound_tx.clone(),
                internal_tx.clone(),
                children,
                bridges,
            );
            Some(Message::Text(
                json!({"type":"ready","id":id}).to_string().into(),
            ))
        }
        Ok(_) => Some(Message::Text(
            json!({"type":"error","id":id,"message":"Слишком много соединений"})
                .to_string()
                .into(),
        )),
        Err(message) => Some(Message::Text(
            json!({"type":"error","id":id,"message":message})
                .to_string()
                .into(),
        )),
    }
}

#[derive(Debug, PartialEq, Eq)]
enum ErrorScope {
    Request(String),
    Channel(u32),
    Room,
}

fn error_scope(value: &Value) -> ErrorScope {
    if let Some(request) = value.get("request").and_then(value_to_request) {
        ErrorScope::Request(request)
    } else if let Some(id) = value
        .get("id")
        .and_then(Value::as_u64)
        .and_then(|value| u32::try_from(value).ok())
        .filter(|id| *id > 0)
    {
        ErrorScope::Channel(id)
    } else {
        ErrorScope::Room
    }
}

#[derive(Debug, PartialEq, Eq)]
enum LocalWrite {
    Complete,
    Cancelled,
    Failed,
}

async fn write_local_chunk<W: AsyncWrite + Unpin>(
    writer: &mut W,
    bytes: &[u8],
    stop: &mut watch::Receiver<bool>,
    limit: Duration,
) -> LocalWrite {
    if *stop.borrow() {
        return LocalWrite::Cancelled;
    }
    tokio::select! {
        biased;
        _ = stop.changed() => LocalWrite::Cancelled,
        result = timeout(limit, writer.write_all(bytes)) => {
            if matches!(result, Ok(Ok(()))) {
                LocalWrite::Complete
            } else {
                LocalWrite::Failed
            }
        }
    }
}

async fn relay_tcp(
    id: u32,
    stream: TcpStream,
    mut inbound: mpsc::Receiver<Vec<u8>>,
    outbound: mpsc::Sender<Message>,
    mut stop: watch::Receiver<bool>,
) {
    let (mut reader, mut writer) = stream.into_split();
    let mut buffer = [0u8; 16 * 1024];
    let mut send_close = true;
    loop {
        tokio::select! {
            biased;
            changed = stop.changed() => {
                if changed.is_err() || *stop.borrow() {
                    send_close = false;
                    break;
                }
            }
            read = reader.read(&mut buffer) => {
                match read {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let packet = Message::Binary(frame(1, id, &buffer[..n]).into());
                        if !matches!(timeout(QUEUE_TIMEOUT, outbound.send(packet)).await, Ok(Ok(()))) { break; }
                    }
                }
            }
            chunk = inbound.recv() => {
                match chunk {
                    Some(bytes) => match write_local_chunk(
                        &mut writer, &bytes, &mut stop, LOCAL_WRITE_TIMEOUT,
                    ).await {
                        LocalWrite::Complete => {}
                        LocalWrite::Cancelled => {
                            send_close = false;
                            break;
                        }
                        LocalWrite::Failed => break,
                    },
                    _ => break,
                }
            }
        }
    }
    if send_close {
        let _ = timeout(
            QUEUE_TIMEOUT,
            outbound.send(Message::Binary(frame(2, id, &[]).into())),
        )
        .await;
    }
}

async fn ws_send<S: SinkExt<Message> + Unpin>(sink: &mut S, message: Message) -> bool {
    matches!(timeout(QUEUE_TIMEOUT, sink.send(message)).await, Ok(Ok(())))
}

async fn run_room_worker(
    app: AppHandle,
    generation: u64,
    mode: Mode,
    host_port: Option<u16>,
    guest_listener: Option<TcpListener>,
    ws: tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>,
    mut stop: watch::Receiver<bool>,
    mut control_rx: mpsc::Receiver<PeerCommand>,
) {
    let (mut ws_sink, mut ws_stream) = ws.split();
    let (outbound_tx, mut outbound_rx) = mpsc::channel::<Message>(OUTBOUND_CAPACITY);
    let (internal_tx, mut internal_rx) = mpsc::channel::<InternalEvent>(MAX_CONNECTIONS * 2);
    let mut children = JoinSet::new();
    let mut pending_guest = HashMap::<String, PendingGuest>::new();
    let mut awaiting_ready = HashMap::<u32, PendingGuest>::new();
    let mut early_direct = HashMap::<u32, Vec<Vec<u8>>>::new();
    let mut host_dials = HashSet::<u32>::new();
    let mut bridges = HashMap::<u32, BridgeHandle>::new();
    let mut routes = HashMap::<u32, ChannelRoute>::new();
    let mut request_number: u64 = 0;
    let mut heartbeat = tokio::time::interval(HEARTBEAT_INTERVAL);
    let mut last_received = Instant::now();
    let mut disconnect_reason = "Соединение с сервером комнат прервано".to_string();

    loop {
        tokio::select! {
            changed = stop.changed() => {
                if changed.is_err() || *stop.borrow() {
                    let _ = ws_send(&mut ws_sink, Message::Close(None)).await;
                    disconnect_reason.clear();
                    break;
                }
            }
            _ = heartbeat.tick() => {
                if last_received.elapsed() > HEARTBEAT_TIMEOUT {
                    disconnect_reason = "Сервер комнат перестал отвечать".into();
                    break;
                }
                if !ws_send(&mut ws_sink, Message::Ping(Vec::new().into())).await {
                    break;
                }
                let expired: Vec<String> = pending_guest.iter()
                    .filter(|(_, pending)| pending.created.elapsed() > OPEN_TIMEOUT)
                    .map(|(request, _)| request.clone())
                    .collect();
                for request in expired { pending_guest.remove(&request); }
                let expired_ready: Vec<u32> = awaiting_ready.iter()
                    .filter(|(_, pending)| pending.created.elapsed() > OPEN_TIMEOUT)
                    .map(|(id, _)| *id)
                    .collect();
                for id in expired_ready {
                    awaiting_ready.remove(&id);
                    routes.remove(&id);
                    early_direct.remove(&id);
                    let _ = outbound_tx.try_send(Message::Binary(frame(2, id, &[]).into()));
                }
            }
            outgoing = outbound_rx.recv() => {
                match outgoing {
                    Some(message) => {
                        if let Message::Binary(bytes) = &message {
                            if let Ok((1, id, _)) = parse_frame(bytes) {
                                if let Some(route) = routes.get(&id).filter(|route| route.direct) {
                                    let payload = json!({"peerId":route.peer_id,"data":BASE64.encode(bytes)});
                                    if app.emit("room-p2p-outbound", payload).is_err() { break; }
                                    continue;
                                }
                                // A signaling server must never receive Minecraft bytes.
                                if let Some(bridge) = bridges.remove(&id) { let _ = bridge.stop.send(true); }
                                routes.remove(&id);
                                continue;
                            }
                        }
                        if !ws_send(&mut ws_sink, message).await { break; }
                    }
                    None => break,
                }
            }
            command = control_rx.recv() => {
                let Some(command) = command else { break; };
                match command {
                    PeerCommand::Signal { peer_id, signal } => {
                        let message = json!({"type":"signal","peerId":peer_id,"signal":signal});
                        if !ws_send(&mut ws_sink, Message::Text(message.to_string().into())).await { break; }
                    }
                    PeerCommand::State { peer_id, ready } => {
                        let message = json!({"type":"p2p-state","peerId":peer_id,"ready":ready});
                        if !ws_send(&mut ws_sink, Message::Text(message.to_string().into())).await { break; }
                    }
                    PeerCommand::Frame { peer_id, bytes } => {
                        let Ok((_, id, payload)) = parse_frame(&bytes) else { continue; };
                        if routes.get(&id).is_some_and(|route| route.direct && route.peer_id == peer_id) {
                            if let Some(bridge) = bridges.get(&id) {
                                if bridge.inbound.try_send(payload.to_vec()).is_err() {
                                    if let Some(bridge) = bridges.remove(&id) { let _ = bridge.stop.send(true); }
                                    routes.remove(&id);
                                    let _ = outbound_tx.try_send(Message::Binary(frame(2, id, &[]).into()));
                                }
                            } else if awaiting_ready.contains_key(&id) {
                                let buffered = early_direct.entry(id).or_default();
                                if buffered.len() < MAX_EARLY_DIRECT_FRAMES {
                                    buffered.push(payload.to_vec());
                                } else {
                                    awaiting_ready.remove(&id);
                                    early_direct.remove(&id);
                                    routes.remove(&id);
                                    let _ = outbound_tx.try_send(Message::Binary(frame(2, id, &[]).into()));
                                }
                            }
                        }
                    }
                }
            }
            accepted = async {
                match &guest_listener {
                    Some(listener) => listener.accept().await,
                    None => pending::<std::io::Result<(TcpStream, SocketAddr)>>().await,
                }
            } => {
                if let Ok((stream, _)) = accepted {
                    if pending_guest.len() + awaiting_ready.len() + bridges.len() >= MAX_PENDING {
                        drop(stream);
                        continue;
                    }
                    request_number = request_number.wrapping_add(1);
                    let request = request_number.to_string();
                    pending_guest.insert(request.clone(), PendingGuest { stream, created: Instant::now() });
                    if !ws_send(&mut ws_sink, Message::Text(json!({"type":"open","request":request}).to_string().into())).await {
                        break;
                    }
                }
            }
            event = internal_rx.recv() => {
                match event {
                    Some(InternalEvent::HostConnected(id, result)) => {
                        if let Some(reply) = finish_host_dial(
                            id, result, &mut host_dials, &mut bridges,
                            &outbound_tx, &internal_tx, &mut children,
                        ) {
                            if !ws_send(&mut ws_sink, reply).await { break; }
                            if bridges.contains_key(&id) {
                                let _ = set_status_if_current(&app, generation, |s| s.error = None).await;
                            }
                        }
                    }
                    Some(InternalEvent::BridgeClosed(id)) => { bridges.remove(&id); routes.remove(&id); early_direct.remove(&id); }
                    None => break,
                }
            }
            incoming = ws_stream.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        last_received = Instant::now();
                        if text.len() > MAX_CONTROL_BYTES { disconnect_reason = "Слишком большой ответ сервера".into(); break; }
                        let Ok(value) = serde_json::from_str::<Value>(&text) else { continue; };
                        let msg_type = value.get("type").and_then(Value::as_str).unwrap_or_default();
                        match msg_type {
                            "signal" => {
                                if let (Some(peer_id), Some(signal)) = (value.get("peerId").and_then(Value::as_str), value.get("signal")) {
                                    if valid_peer_id(peer_id) {
                                        let _ = app.emit("room-signal", json!({"peerId":peer_id,"signal":signal}));
                                    }
                                }
                            }
                            "direct-ready" | "direct-lost" => {
                                if let Some(peer_id) = value.get("peerId").and_then(Value::as_str).filter(|id| valid_peer_id(id)) {
                                    let _ = app.emit(if msg_type == "direct-ready" { "room-direct-ready" } else { "room-direct-lost" }, json!({"peerId":peer_id}));
                                }
                            }
                            "peer-joined" | "peer-left" if mode == Mode::Host => {
                                if let Some(peer_id) = value.get("peerId").and_then(Value::as_str).filter(|id| valid_peer_id(id)) {
                                    let _ = app.emit(if msg_type == "peer-joined" { "room-peer-joined" } else { "room-peer-left" }, json!({"peerId":peer_id}));
                                    if msg_type == "peer-left" {
                                        let stale: Vec<u32> = routes.iter().filter(|(_, route)| route.peer_id == peer_id).map(|(id, _)| *id).collect();
                                        for id in stale {
                                            routes.remove(&id);
                                            host_dials.remove(&id);
                                            early_direct.remove(&id);
                                            if let Some(bridge) = bridges.remove(&id) {
                                                let _ = bridge.stop.send(true);
                                            }
                                        }
                                    }
                                }
                            }
                            "presence" => {
                                let count = participant_count(&value, 1);
                                let _ = set_status_if_current(&app, generation, |s| s.participants = count).await;
                            }
                            "opened" if mode == Mode::Guest => {
                                let request = value.get("request").and_then(value_to_request);
                                let id = value.get("id").and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok()).filter(|id| *id > 0);
                                if let (Some(request), Some(id)) = (request, id) {
                                    if let Some(pending) = pending_guest.remove(&request) {
                                        if value.get("transport").and_then(Value::as_str) != Some("direct") {
                                            let _ = outbound_tx.try_send(Message::Binary(frame(2, id, &[]).into()));
                                            let _ = set_status_if_current(&app, generation, |s| s.error = Some("Прямое соединение недоступно. Попробуй Radmin VPN.".into())).await;
                                        } else if awaiting_ready.contains_key(&id) || bridges.contains_key(&id) {
                                            let _ = outbound_tx.try_send(Message::Binary(frame(2, id, &[]).into()));
                                        } else if awaiting_ready.len() + bridges.len() < MAX_CONNECTIONS {
                                            routes.insert(id, ChannelRoute { peer_id: "host".into(), direct: true });
                                            awaiting_ready.insert(id, pending);
                                        } else {
                                            let _ = outbound_tx.try_send(Message::Binary(frame(2, id, &[]).into()));
                                        }
                                    } else {
                                        let _ = outbound_tx.try_send(Message::Binary(frame(2, id, &[]).into()));
                                    }
                                }
                            }
                            "open" if mode == Mode::Host => {
                                let id = value.get("id").and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok()).filter(|id| *id > 0);
                                if let (Some(id), Some(port)) = (id, host_port) {
                                    if value.get("transport").and_then(Value::as_str) != Some("direct") {
                                        let _ = outbound_tx.try_send(Message::Text(json!({"type":"error","id":id,"message":"Требуется прямое соединение"}).to_string().into()));
                                        continue;
                                    }
                                    if host_dials.contains(&id) || bridges.contains_key(&id) { continue; }
                                    if host_dials.len() + bridges.len() >= MAX_CONNECTIONS {
                                        let _ = outbound_tx.try_send(Message::Text(json!({"type":"error","id":id,"message":"Слишком много соединений"}).to_string().into()));
                                        continue;
                                    }
                                    let Some(peer_id) = value.get("peerId").and_then(Value::as_str).filter(|id| valid_peer_id(id)) else {
                                        let _ = outbound_tx.try_send(Message::Text(json!({"type":"error","id":id,"message":"Неверный идентификатор участника"}).to_string().into()));
                                        continue;
                                    };
                                    routes.insert(id, ChannelRoute { peer_id: peer_id.into(), direct: true });
                                    host_dials.insert(id);
                                    let sender = internal_tx.clone();
                                    children.spawn(async move {
                                        let result = match timeout(LOCAL_CONNECT_TIMEOUT, TcpStream::connect(("127.0.0.1", port))).await {
                                            Ok(Ok(stream)) => Ok(stream),
                                            Ok(Err(e)) => Err(format!("Мир не открыт на порту {port}: {e}")),
                                            Err(_) => Err(format!("Мир не ответил на порту {port}")),
                                        };
                                        let _ = sender.send(InternalEvent::HostConnected(id, result)).await;
                                    });
                                }
                            }
                            "ready" if mode == Mode::Guest => {
                                if let Some(id) = value.get("id").and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok()) {
                                    if let Some(pending) = awaiting_ready.remove(&id) {
                                        spawn_bridge(id, pending.stream, outbound_tx.clone(), internal_tx.clone(), &mut children, &mut bridges);
                                        if let Some(buffered) = early_direct.remove(&id) {
                                            for bytes in buffered {
                                                if bridges.get(&id).is_none_or(|bridge| bridge.inbound.try_send(bytes).is_err()) {
                                                    if let Some(bridge) = bridges.remove(&id) { let _ = bridge.stop.send(true); }
                                                    routes.remove(&id);
                                                    let _ = outbound_tx.try_send(Message::Binary(frame(2, id, &[]).into()));
                                                    break;
                                                }
                                            }
                                        }
                                        let _ = set_status_if_current(&app, generation, |s| s.error = None).await;
                                    }
                                }
                            }
                            "error" => {
                                let message = value.get("message").and_then(Value::as_str)
                                    .unwrap_or("Не удалось подключиться к миру").to_string();
                                match error_scope(&value) {
                                    ErrorScope::Request(request) => {
                                        if pending_guest.remove(&request).is_some() {
                                            let _ = set_status_if_current(&app, generation, |s| s.error = Some(message)).await;
                                        }
                                    }
                                    ErrorScope::Channel(id) => {
                                        host_dials.remove(&id);
                                        awaiting_ready.remove(&id);
                                        early_direct.remove(&id);
                                        routes.remove(&id);
                                        if let Some(bridge) = bridges.remove(&id) { let _ = bridge.stop.send(true); }
                                        let _ = set_status_if_current(&app, generation, |s| s.error = Some(message)).await;
                                    }
                                    ErrorScope::Room => {
                                        disconnect_reason = message;
                                        break;
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    Some(Ok(Message::Binary(bytes))) => {
                        last_received = Instant::now();
                        let Ok((op, id, payload)) = parse_frame(&bytes) else { continue; };
                        if op == 2 {
                            host_dials.remove(&id);
                            routes.remove(&id);
                            if let Some(bridge) = bridges.remove(&id) { let _ = bridge.stop.send(true); }
                            awaiting_ready.remove(&id);
                            early_direct.remove(&id);
                        } else { let _ = payload; /* Game bytes never arrive over signaling. */ }
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        last_received = Instant::now();
                        if !ws_send(&mut ws_sink, Message::Pong(payload)).await { break; }
                    }
                    Some(Ok(Message::Pong(_))) => { last_received = Instant::now(); }
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(_)) => {}
                    Some(Err(e)) => { disconnect_reason = format!("Ошибка соединения с комнатой: {e}"); break; }
                }
            }
        }
    }

    children.abort_all();
    for (_, bridge) in bridges {
        let _ = bridge.stop.send(true);
    }
    pending_guest.clear();
    awaiting_ready.clear();
    let state = runtime();
    let mut guard = state.lock().await;
    if guard.generation == generation {
        guard.stop = None;
        guard.control = None;
        guard.status.state = if disconnect_reason.is_empty() {
            "idle"
        } else {
            "disconnected"
        }
        .into();
        if !disconnect_reason.is_empty() {
            guard.status.error = Some(disconnect_reason);
        }
        emit_status(&app, &guard.status);
    }
}

fn value_to_request(value: &Value) -> Option<String> {
    match value {
        Value::String(s) if !s.is_empty() && s.len() <= 20 => Some(s.clone()),
        Value::Number(n) => n.as_u64().map(|n| n.to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn room_codes_are_canonical_and_reject_invalid_alphabet() {
        assert_eq!(
            normalize_code("abcdefghjklmnpqrstuvwxyz23").unwrap(),
            "ABCDEFGHJKLMNPQRSTUVWXYZ23"
        );
        assert_eq!(
            normalize_code("abcd-efgh jklm-npqr-stuv-wxyz-23").unwrap(),
            "ABCDEFGHJKLMNPQRSTUVWXYZ23"
        );
        assert!(normalize_code("00000000000000000000000000").is_err());
        assert!(normalize_code("AAAAAAAAAAAAAAAAAAAAAAAAA").is_err());
    }

    #[test]
    fn binary_frames_round_trip_and_bound_payloads() {
        let encoded = frame(1, 0x12345678, b"minecraft");
        let (op, id, bytes) = parse_frame(&encoded).unwrap();
        assert_eq!((op, id, bytes), (1, 0x12345678, b"minecraft".as_slice()));
        assert_eq!(parse_frame(&frame(2, 7, &[])).unwrap().0, 2);
        assert!(parse_frame(&frame(2, 7, b"bad")).is_err());
        assert!(parse_frame(&frame(1, 0, b"bad")).is_err());
        assert!(parse_frame(&vec![1; MAX_FRAME_BYTES + 1]).is_err());
    }

    #[test]
    fn request_errors_do_not_disconnect_the_room() {
        assert_eq!(
            error_scope(&json!({"type":"error","request":"17","message":"Full"})),
            ErrorScope::Request("17".into())
        );
        assert_eq!(
            error_scope(&json!({"type":"error","id":42,"message":"Host unavailable"})),
            ErrorScope::Channel(42)
        );
        assert_eq!(
            error_scope(&json!({"type":"error","message":"Room closed"})),
            ErrorScope::Room
        );
    }

    #[tokio::test]
    async fn cancelled_host_dial_does_not_reopen_a_closed_channel() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut local_world = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (late_connection, _) = listener.accept().await.unwrap();
        let (outbound_tx, mut outbound_rx) = mpsc::channel(4);
        let (internal_tx, _internal_rx) = mpsc::channel(4);
        let mut children = JoinSet::new();
        let mut host_dials = HashSet::from([42]);
        let mut bridges = HashMap::new();

        // The guest closes channel 42 while the host's TCP connect is pending.
        assert!(host_dials.remove(&42));
        let response = finish_host_dial(
            42,
            Ok(late_connection),
            &mut host_dials,
            &mut bridges,
            &outbound_tx,
            &internal_tx,
            &mut children,
        );

        assert!(response.is_none());
        assert!(bridges.is_empty());
        assert!(children.is_empty());
        let mut byte = [0];
        assert_eq!(
            timeout(Duration::from_secs(2), local_world.read(&mut byte))
                .await
                .unwrap()
                .unwrap(),
            0
        );
        assert!(outbound_rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn remote_close_does_not_echo_close_frame() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let _client = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (bridge_socket, _) = listener.accept().await.unwrap();
        let (out_tx, mut out_rx) = mpsc::channel(4);
        let (_in_tx, in_rx) = mpsc::channel(4);
        let (stop_tx, stop_rx) = watch::channel(false);
        let task = tokio::spawn(relay_tcp(42, bridge_socket, in_rx, out_tx, stop_rx));

        stop_tx.send(true).unwrap();
        timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap();
        assert!(out_rx.recv().await.is_none());
    }

    #[tokio::test]
    async fn blocked_local_write_is_cancelled_by_channel_close() {
        let (mut writer, mut reader) = tokio::io::duplex(1);
        let (stop_tx, mut stop_rx) = watch::channel(false);
        let task = tokio::spawn(async move {
            write_local_chunk(
                &mut writer,
                &[7; 4096],
                &mut stop_rx,
                Duration::from_secs(30),
            )
            .await
        });

        // Reading one byte proves the write started, while the remaining bytes
        // cannot fit in the duplex buffer until the reader drains it.
        let mut first = [0];
        timeout(Duration::from_secs(2), reader.read_exact(&mut first))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(first, [7]);
        stop_tx.send(true).unwrap();
        assert_eq!(
            timeout(Duration::from_secs(2), task)
                .await
                .unwrap()
                .unwrap(),
            LocalWrite::Cancelled
        );
    }

    #[tokio::test]
    async fn blocked_local_write_times_out() {
        let (mut writer, _reader) = tokio::io::duplex(1);
        let (_stop_tx, mut stop_rx) = watch::channel(false);
        assert_eq!(
            write_local_chunk(
                &mut writer,
                &[7; 4096],
                &mut stop_rx,
                Duration::from_millis(50),
            )
            .await,
            LocalWrite::Failed
        );
    }

    #[tokio::test]
    async fn local_bridge_relays_bytes_in_both_directions_and_closes() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (bridge_socket, _) = listener.accept().await.unwrap();
        let (out_tx, mut out_rx) = mpsc::channel(8);
        let (in_tx, in_rx) = mpsc::channel(8);
        let (_stop_tx, stop_rx) = watch::channel(false);
        let task = tokio::spawn(relay_tcp(42, bridge_socket, in_rx, out_tx, stop_rx));
        let (mut client_read, mut client_write) = client.into_split();
        client_write.write_all(b"hello").await.unwrap();
        let sent = timeout(Duration::from_secs(2), out_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            parse_frame(&sent.into_data()).unwrap(),
            (1, 42, b"hello".as_slice())
        );
        in_tx.send(b"world".to_vec()).await.unwrap();
        let mut received = [0; 5];
        timeout(
            Duration::from_secs(2),
            client_read.read_exact(&mut received),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(&received, b"world");
        drop(client_write);
        timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap();
        let closed = timeout(Duration::from_secs(2), out_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(parse_frame(&closed.into_data()).unwrap(), (2, 42, &[][..]));
    }
}
