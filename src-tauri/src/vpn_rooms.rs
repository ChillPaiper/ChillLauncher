//! Launcher's control channel for the embedded Go room helper. Elevation is
//! confined to adapter setup; the launcher keeps running as the current user.
mod lan;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    io::Write,
    path::PathBuf,
    sync::atomic::{AtomicU8, Ordering},
    sync::OnceLock,
};
use tauri::{AppHandle, Emitter};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    sync::{mpsc, Mutex},
    time::{timeout, Duration, Instant},
};

const HELPER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/chill-vpn-helper.bin"));
const ALPHABET: &str = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const MAX_LINE: u64 = 64 * 1024;
struct Runtime {
    server: bool,
    generation: u64,
    helper_id: u64,
    status: Value,
    control: Option<mpsc::Sender<Value>>,
    discovery: Option<lan::Discovery>,
}
impl Runtime {
    fn new(server: bool) -> Self {
        Self {
            server,
            generation: 0,
            helper_id: 0,
            status: json!({"state":"idle", "directOnly":server}),
            control: None,
            discovery: None,
        }
    }
}
// Each adapter has a distinct Go process, stream and generation sequence.
// A helper handles only one room at a time and cancels it on a new start.
struct Slot {
    state: Mutex<Runtime>,
    startup: Mutex<()>,
}

impl Slot {
    fn new(server: bool) -> Self {
        Self {
            state: Mutex::new(Runtime::new(server)),
            startup: Mutex::new(()),
        }
    }
}

fn slot(server: bool) -> &'static Slot {
    static SLOTS: OnceLock<[Slot; 2]> = OnceLock::new();
    &SLOTS.get_or_init(|| [Slot::new(false), Slot::new(true)])[server as usize]
}

// The tray needs a single synchronous view across both async sessions.
static ACTIVE: AtomicU8 = AtomicU8::new(0);

fn set_status(state: &mut Runtime, mut status: Value) {
    // Go omits the mode on idle and error. The control channel fixes it.
    status["directOnly"] = json!(state.server);
    let bit = 1 << (state.server as u8);
    if matches!(status["state"].as_str(), Some("idle" | "error") | None) {
        ACTIVE.fetch_and(!bit, Ordering::Relaxed);
    } else {
        ACTIVE.fetch_or(bit, Ordering::Relaxed);
    }
    if state.server {
        lan::update(&mut state.discovery, &mut status);
    }
    state.status = status;
}

/// Closing the launcher would disconnect both adapters. Hide it in the tray
/// if either room is active or starting.
pub fn room_active() -> bool {
    ACTIVE.load(Ordering::Relaxed) != 0
}
fn normalize_code(raw: &str) -> Result<String, String> {
    let code: String = raw
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_uppercase)
        .collect();
    if code.len() != 6 || !code.chars().all(|c| ALPHABET.contains(c)) {
        return Err("Код комнаты должен содержать 6 символов без I, O, 0 и 1".into());
    }
    Ok(code)
}
fn parse_invite(raw: &str) -> Result<(String, bool), String> {
    let input = raw.trim().to_ascii_uppercase();
    let Some(body) = input.strip_prefix("CS-") else {
        return normalize_code(&input).map(|s| (s, false));
    };
    let body: String = body.chars().filter(|c| !c.is_whitespace()).collect();
    if (body.len() == 20 && body.bytes().all(|c| c.is_ascii_hexdigit()))
        || normalize_code(&body).is_ok()
    {
        return Ok((body, true));
    }
    Err("Проверь код сервера. Скопируй его целиком вместе с CS-.".into())
}
fn valid_room(status: &Value) -> bool {
    let max = if status["directOnly"] == true {
        254
    } else {
        14
    };
    status["code"]
        .as_str()
        .is_some_and(|c| normalize_code(c).is_ok())
        && status["participants"]
            .as_u64()
            .is_some_and(|n| (1..=max).contains(&n))
}
async fn status_if_current(app: &AppHandle, room: &Slot, generation: u64, status: Value) {
    let mut state = room.state.lock().await;
    if state.generation != generation {
        return;
    }
    set_status(&mut state, status);
    let _ = app.emit("vpn-room-status", &state.status);
}
fn private_folder(server: bool) -> Result<PathBuf, String> {
    // Creating common parent directories must be atomic across simultaneous
    // starts. The per-adapter folder also isolates Wintun extraction.
    static PREPARE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = PREPARE.lock().unwrap_or_else(|e| e.into_inner());
    let local = directories::BaseDirs::new()
        .ok_or("Не найдена папка данных лаунчера")?
        .data_local_dir()
        .to_path_buf();
    std::fs::create_dir_all(&local).map_err(|e| e.to_string())?;
    let folder = crate::path_safety::child_directory(
        &local,
        &[
            "ChillLauncher",
            "Network",
            env!("CARGO_PKG_VERSION"),
            if server { "server" } else { "room" },
        ],
        true,
    )
    .map_err(|e| e.to_string())?;
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| e.to_string())?;
    }
    Ok(folder)
}
fn prepare_helper(folder: &std::path::Path) -> Result<PathBuf, String> {
    let path = folder.join(if cfg!(windows) {
        "chill-vpn-helper.exe"
    } else {
        "chill-vpn-helper"
    });
    let expected = Sha256::digest(HELPER);
    match std::fs::symlink_metadata(&path) {
        Ok(metadata) => {
            if !metadata.is_file() || metadata.file_type().is_symlink() {
                return Err("Сетевой помощник должен быть обычным файлом".into());
            }
            if metadata.len() == HELPER.len() as u64 {
                let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
                if Sha256::digest(&bytes) == expected {
                    return Ok(path);
                }
            }
            std::fs::remove_file(&path).map_err(|e| e.to_string())?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.to_string()),
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| e.to_string())?;
    file.write_all(HELPER)
        .and_then(|_| file.sync_all())
        .map_err(|e| e.to_string())?;
    Ok(path)
}
#[cfg(windows)]
fn start_helper(helper: &std::path::Path, config: &std::path::Path) -> Result<(), String> {
    use std::os::windows::fs::OpenOptionsExt;
    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteW(
            hwnd: usize,
            operation: *const u16,
            file: *const u16,
            parameters: *const u16,
            directory: *const u16,
            show: i32,
        ) -> isize;
    }
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }
    // Keep a read-only, non-deletable handle through the UAC launch, so the
    // verified helper cannot be swapped between checksum verification and load.
    let mut lock = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(helper)
        .map_err(|e| e.to_string())?;
    let mut hash = Sha256::new();
    std::io::copy(&mut lock, &mut hash).map_err(|e| e.to_string())?;
    if hash.finalize() != Sha256::digest(HELPER) {
        return Err("Проверка сетевого помощника не пройдена".into());
    }
    let operation = wide("runas");
    let file = wide(&helper.to_string_lossy());
    let params = wide(&format!("--control-file \"{}\"", config.display()));
    let result = unsafe {
        ShellExecuteW(
            0,
            operation.as_ptr(),
            file.as_ptr(),
            params.as_ptr(),
            std::ptr::null(),
            0,
        )
    };
    if result <= 32 {
        return Err("Windows не разрешила запуск сетевого помощника. Разреши создание виртуального адаптера в окне Windows.".into());
    }
    Ok(())
}
#[cfg(target_os = "linux")]
fn start_helper(helper: &std::path::Path, config: &std::path::Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(helper, std::fs::Permissions::from_mode(0o700))
        .map_err(|e| e.to_string())?;
    // The control channel and networking stay unprivileged. Only creation of
    // the transient TUN uses a one-shot polkit prompt in the Go adapter.
    let mut command = std::process::Command::new(helper);
    crate::platform::clean_child_env(&mut command);
    let mut child = command
        .arg("--control-file")
        .arg(config)
        .stdin(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("Не удалось запустить сетевой помощник ({e})"))?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

// Keep partially read frames when select! picks a simultaneous command.
async fn line(
    reader: &mut BufReader<tokio::net::tcp::OwnedReadHalf>,
    bytes: &mut Vec<u8>,
) -> Result<Value, String> {
    let read = reader
        .take(MAX_LINE + 1 - bytes.len() as u64)
        .read_until(b'\n', bytes)
        .await
        .map_err(|e| e.to_string())?;
    if read == 0 || bytes.len() as u64 > MAX_LINE || bytes.last() != Some(&b'\n') {
        return Err("Сетевой помощник закрыл канал управления".into());
    }
    let result = serde_json::from_slice(bytes).map_err(|e| e.to_string());
    bytes.clear();
    result
}
async fn authenticated(listener: &TcpListener, token: &str) -> Result<TcpStream, String> {
    for _ in 0..32 {
        let (stream, address) = listener.accept().await.map_err(|e| e.to_string())?;
        if !address.ip().is_loopback() {
            continue;
        }
        let (read, write) = stream.into_split();
        let mut reader = BufReader::new(read);
        let auth = timeout(Duration::from_secs(2), line(&mut reader, &mut Vec::new())).await;
        if matches!(auth,Ok(Ok(ref value)) if value["type"]=="authenticate" && value["token"].as_str()==Some(token))
        {
            if !reader.buffer().is_empty() {
                continue;
            }
            return reader
                .into_inner()
                .reunite(write)
                .map_err(|e| e.to_string());
        }
    }
    Err("Не удалось подтвердить сетевого помощника".into())
}
async fn helper(
    app: &AppHandle,
    room: &'static Slot,
    generation: u64,
) -> Result<mpsc::Sender<Value>, String> {
    let _guard = room.startup.lock().await;
    let state = room.state.lock().await;
    if state.generation != generation {
        return Err("Подключение отменено".into());
    }
    let server = state.server;
    if let Some(control) = state.control.as_ref().filter(|tx| !tx.is_closed()) {
        return Ok(control.clone());
    }
    drop(state);
    let folder = private_folder(server)?;
    let executable = prepare_helper(&folder)?;
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| e.to_string())?;
    let token = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let bootstrap = folder.join(format!("session-{}.json", uuid::Uuid::new_v4()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&bootstrap)
        .map_err(|e| e.to_string())?;
    file.write_all(
        serde_json::to_vec(
            &json!({"port":listener.local_addr().map_err(|e|e.to_string())?.port(),"token":token}),
        )
        .map_err(|e| e.to_string())?
        .as_slice(),
    )
    .map_err(|e| e.to_string())?;
    file.sync_all().map_err(|e| e.to_string())?;
    drop(file);
    let config = bootstrap.clone();
    let launched = tokio::task::spawn_blocking(move || start_helper(&executable, &config))
        .await
        .map_err(|e| e.to_string());
    match launched {
        Ok(Ok(())) => {}
        Ok(Err(error)) | Err(error) => {
            let _ = std::fs::remove_file(&bootstrap);
            return Err(error);
        }
    }
    let stream = timeout(Duration::from_secs(25), authenticated(&listener, &token)).await;
    let _ = std::fs::remove_file(&bootstrap);
    let stream = stream.map_err(|_| "Сетевой помощник не ответил вовремя".to_string())??;
    let (control, mut commands) = mpsc::channel::<Value>(16);
    let helper_id = {
        let mut state = room.state.lock().await;
        state.helper_id += 1;
        state.control = Some(control.clone());
        state.helper_id
    };
    let app = app.clone();
    tokio::spawn(async move {
        let (read, mut writer) = stream.into_split();
        let mut reader = BufReader::new(read);
        let mut heartbeat = tokio::time::interval(Duration::from_secs(20));
        let mut last_seen = Instant::now();
        let mut frame = Vec::new();
        loop {
            tokio::select! {
                value=line(&mut reader, &mut frame)=>match value {
                    Ok(mut value) if value["type"]=="status" => {
                        last_seen = Instant::now();
                        if let Some(generation)=value["generation"].as_u64() {
                            if value["state"]=="connected" &&
                                (value["directOnly"].as_bool().unwrap_or(false) != server || !valid_room(&value)) {
                                break;
                            }
                            if let Some(object)=value.as_object_mut(){object.remove("type");object.remove("generation");}
                            status_if_current(&app,room,generation,value).await;
                        }
                    }
                    Ok(value) if value["type"]=="pong" => {last_seen = Instant::now();},
                    _=>break,
                },
                command=commands.recv()=> {
                    let Some(command)=command else{break;};let mut bytes=serde_json::to_vec(&command).unwrap_or_default();bytes.push(b'\n');
                    if !matches!(timeout(Duration::from_secs(5),writer.write_all(&bytes)).await,Ok(Ok(()))){break;}
                },
                _=heartbeat.tick()=>{if last_seen.elapsed()>Duration::from_secs(75) || !matches!(timeout(Duration::from_secs(5),writer.write_all(b"{\"type\":\"ping\"}\n")).await,Ok(Ok(()))){break;}}
            }
        }
        let mut state = room.state.lock().await;
        if state.helper_id == helper_id {
            state.control = None;
            if state.status["state"] != "idle" {
                set_status(
                    &mut state,
                    json!({"state":"error","error":"Сетевой помощник завершился. Создай комнату снова."}),
                );
                let _ = app.emit("vpn-room-status", state.status.clone());
            }
        }
    });
    Ok(control)
}
// Do not hold the state lock while waiting for queue capacity. Test the
// generation only after reserving a position so a delayed start or leave
// cannot replace the user's newer choice.
async fn send_if_current(
    room: &Slot,
    generation: u64,
    control: &mpsc::Sender<Value>,
    command: Value,
) -> Result<(), String> {
    let error = "Канал сетевого помощника недоступен";
    let permit = control.reserve().await.map_err(|_| error)?;
    let state = room.state.lock().await;
    if state.generation == generation {
        if !state
            .control
            .as_ref()
            .is_some_and(|tx| tx.same_channel(control))
        {
            return Err(error.into());
        }
        permit.send(command);
    }
    Ok(())
}

async fn start(
    app: AppHandle,
    mode: &str,
    code: String,
    profile: Value,
    direct_only: bool,
    ticket: String,
) -> Result<Value, String> {
    let room = slot(direct_only);
    let (generation, status) = {
        let mut state = room.state.lock().await;
        state.generation += 1;
        set_status(
            &mut state,
            json!({"state":"connecting","mode":mode,"transport":"vpn"}),
        );
        let _ = app.emit("vpn-room-status", &state.status);
        (state.generation, state.status.clone())
    };
    let mode = mode.to_owned();
    tokio::spawn(async move {
        let result = match helper(&app, room, generation).await {
            Ok(control) => {
                let command = json!({
                    "type":"start","directOnly":direct_only,"mode":mode,"code":code,
                    "ticket":ticket,"profile":profile,"generation":generation
                });
                send_if_current(room, generation, &control, command).await
            }
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            status_if_current(
                &app,
                room,
                generation,
                json!({"state":"error","mode":mode,"error":error}),
            )
            .await
        }
    });
    Ok(status)
}
fn room_profile(account_uuid: &str, avatar: Option<String>) -> Result<Value, String> {
    let accounts =
        crate::storage::accounts::AccountStorage::list_sanitized().map_err(|e| e.to_string())?;
    let account = accounts
        .as_array()
        .and_then(|list| {
            list.iter()
                .find(|a| a["uuid"].as_str() == Some(account_uuid))
        })
        .ok_or("Выбери аккаунт перед входом в комнату")?;
    let nickname = account["username"].as_str().ok_or("У аккаунта нет ника")?;
    let provider = account["type"]
        .as_str()
        .ok_or("У аккаунта нет способа входа")?;
    if nickname.is_empty()
        || nickname.len() > 64
        || nickname.chars().any(char::is_control)
        || !matches!(provider, "microsoft" | "elyby" | "offline")
    {
        return Err("Некорректный профиль комнаты".into());
    }
    let avatar = avatar.unwrap_or_default();
    if avatar.len() > 2048 || (!avatar.is_empty() && !avatar.starts_with("data:image/png;base64,"))
    {
        return Err("Некорректное изображение скина".into());
    }
    Ok(json!({"nickname":nickname,"provider":provider,"avatar":avatar}))
}
#[tauri::command]
pub async fn vpn_room_create(
    app: AppHandle,
    account_uuid: String,
    avatar: Option<String>,
) -> Result<Value, String> {
    let profile = room_profile(&account_uuid, avatar)?;
    start(app, "host", String::new(), profile, false, String::new()).await
}
#[tauri::command]
pub async fn vpn_room_join(
    app: AppHandle,
    code: String,
    account_uuid: String,
    avatar: Option<String>,
) -> Result<Value, String> {
    let profile = room_profile(&account_uuid, avatar)?;
    let raw = code.trim();
    if let Some(body) = raw
        .get(5..)
        .filter(|_| raw[..5].eq_ignore_ascii_case("CST1-"))
    {
        if body.is_empty()
            || raw.len() > 4096
            || !body
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err("Повреждён билет ChillServer. Скопируй его целиком.".into());
        }
        return start(
            app,
            "guest",
            String::new(),
            profile,
            true,
            format!("CST1-{body}"),
        )
        .await;
    }
    let (code, server) = parse_invite(raw)?;
    start(app, "guest", code, profile, server, String::new()).await
}
#[tauri::command]
pub async fn vpn_room_leave(app: AppHandle, server: Option<bool>) -> Result<Value, String> {
    let room = slot(server.unwrap_or(false));
    let (generation, control, status) = {
        let mut state = room.state.lock().await;
        state.generation += 1;
        set_status(&mut state, json!({"state":"idle"}));
        let _ = app.emit("vpn-room-status", &state.status);
        (
            state.generation,
            state.control.clone(),
            state.status.clone(),
        )
    };
    if let Some(control) = control {
        let _ = send_if_current(
            room,
            generation,
            &control,
            json!({"type":"leave","generation":generation}),
        )
        .await;
    }
    Ok(status)
}
#[tauri::command]
pub async fn vpn_room_status(server: Option<bool>) -> Result<Value, String> {
    Ok(slot(server.unwrap_or(false))
        .state
        .lock()
        .await
        .status
        .clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn concurrent_rooms_keep_separate_state_and_commands() {
        let normal = slot(false);
        let server = slot(true);
        assert!(normal.startup.try_lock().is_ok());
        let starting = server.startup.lock().await;
        assert!(normal.startup.try_lock().is_ok());
        drop(starting);
        let (normal_tx, mut normal_rx) = mpsc::channel(2);
        let (server_tx, mut server_rx) = mpsc::channel(2);
        for (room, tx) in [(normal, normal_tx.clone()), (server, server_tx.clone())] {
            let mut state = room.state.lock().await;
            state.generation = 1;
            state.control = Some(tx);
            set_status(&mut state, json!({"state":"connecting", "mode":"guest"}));
        }
        let a = vpn_room_status(None).await.unwrap();
        let b = vpn_room_status(Some(true)).await.unwrap();
        assert_eq!(a["directOnly"], false);
        assert_eq!(b["directOnly"], true);
        assert!(room_active());

        // A stale request for one adapter cannot replace a newer leave, or
        // enter a helper for the other adapter, even with matching generations.
        {
            let mut state = server.state.lock().await;
            state.generation = 2;
            set_status(&mut state, json!({"state":"idle"}));
        }
        send_if_current(server, 1, &server_tx, json!({"type":"start"}))
            .await
            .unwrap();
        assert!(
            send_if_current(normal, 1, &server_tx, json!({"type":"start"}))
                .await
                .is_err()
        );
        send_if_current(server, 2, &server_tx, json!({"type":"leave"}))
            .await
            .unwrap();
        assert!(normal_rx.try_recv().is_err());
        assert_eq!(server_rx.try_recv().unwrap()["type"], "leave");
        assert!(server_rx.try_recv().is_err());
        assert_eq!(vpn_room_status(Some(false)).await.unwrap(), a);
        assert_eq!(
            vpn_room_status(Some(true)).await.unwrap(),
            json!({"state":"idle","directOnly":true})
        );
        assert!(room_active());

        {
            let mut state = server.state.lock().await;
            set_status(&mut state, json!({"state":"reconnecting"}));
        }
        {
            let mut state = normal.state.lock().await;
            set_status(&mut state, json!({"state":"error"}));
            assert_eq!(state.status["directOnly"], false);
            state.control = None;
        }
        assert!(room_active());
        {
            let mut state = server.state.lock().await;
            set_status(&mut state, json!({"state":"error"}));
            assert_eq!(state.status["directOnly"], true);
            state.control = None;
        }
        assert!(!room_active());
        *normal.state.lock().await = Runtime::new(false);
        *server.state.lock().await = Runtime::new(true);
    }

    #[test]
    fn short_code_validation_is_canonical() {
        assert_eq!(normalize_code(" ab cdef ").unwrap(), "ABCDEF");
        for bad in ["ABC", "ABCDEFGHIJKLMNOP", "ABC0EF", "ABIOEF", "ABC/EF"] {
            assert!(normalize_code(bad).is_err());
        }
    }

    #[test]
    fn persistent_server_codes_require_prefix_and_strict_hex() {
        assert_eq!(parse_invite(" abcdef ").unwrap(), ("ABCDEF".into(), false));
        assert_eq!(parse_invite("CS-abcDef").unwrap(), ("ABCDEF".into(), true));
        assert_eq!(
            parse_invite(" cs-a0f1bbccddee 99887766 ").unwrap(),
            ("A0F1BBCCDDEE99887766".into(), true)
        );
        for bad in [
            "A0F1BBCCDDEE99887766",
            "CS-aaaaaaaaaaaaaaaaaaaZ",
            "CS-",
            "CS-abcdefgh",
        ] {
            assert!(parse_invite(bad).is_err());
        }
    }

    #[test]
    fn guest_count_respects_room_size() {
        let mut status = json!({"code":"ABCDEF","participants":254,"directOnly":true});
        assert!(valid_room(&status));
        status["participants"] = json!(255);
        assert!(!valid_room(&status));
        status["directOnly"] = json!(false);
        status["participants"] = json!(15);
        assert!(!valid_room(&status));
        status["participants"] = json!(14);
        assert!(valid_room(&status));
    }
}
