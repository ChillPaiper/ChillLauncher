//! Launcher's control channel for the embedded Go room helper. Elevation is
//! confined to adapter setup; the launcher keeps running as the current user.
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    io::Write,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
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
    generation: u64,
    helper_id: u64,
    status: Value,
    control: Option<mpsc::Sender<Value>>,
}
impl Default for Runtime {
    fn default() -> Self {
        Self {
            generation: 0,
            helper_id: 0,
            status: json!({"state":"idle"}),
            control: None,
        }
    }
}
static RUNTIME: OnceLock<Mutex<Runtime>> = OnceLock::new();
// Mirrors `Runtime::status` for synchronous callers (window close, exit after a game).
static ROOM_ACTIVE: AtomicBool = AtomicBool::new(false);
static STARTUP: OnceLock<Mutex<()>> = OnceLock::new();
fn runtime() -> &'static Mutex<Runtime> {
    RUNTIME.get_or_init(Default::default)
}
fn set_status(state: &mut Runtime, status: Value) {
    let active = !matches!(status["state"].as_str(), Some("idle" | "error") | None);
    ROOM_ACTIVE.store(active, Ordering::Relaxed);
    state.status = status;
}
/// True while the player is in a room or connecting to one. Closing the
/// launcher then would end the room, so it hides to the tray instead.
pub fn room_active() -> bool {
    ROOM_ACTIVE.load(Ordering::Relaxed)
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
async fn status_if_current(app: &AppHandle, generation: u64, status: Value) {
    let mut state = runtime().lock().await;
    if state.generation != generation {
        return;
    }
    set_status(&mut state, status.clone());
    let _ = app.emit("vpn-room-status", status);
}
fn private_folder() -> Result<PathBuf, String> {
    let local = directories::BaseDirs::new()
        .ok_or("Не найдена папка данных лаунчера")?
        .data_local_dir()
        .to_path_buf();
    std::fs::create_dir_all(&local).map_err(|e| e.to_string())?;
    let folder = crate::path_safety::child_directory(
        &local,
        &["ChillLauncher", "Network", env!("CARGO_PKG_VERSION")],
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
fn prepare_helper() -> Result<PathBuf, String> {
    let folder = private_folder()?;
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

async fn line(reader: &mut BufReader<tokio::net::tcp::OwnedReadHalf>) -> Result<Value, String> {
    let mut bytes = Vec::new();
    let read = reader
        .take(MAX_LINE + 1)
        .read_until(b'\n', &mut bytes)
        .await
        .map_err(|e| e.to_string())?;
    if read == 0 || bytes.len() as u64 > MAX_LINE || bytes.last() != Some(&b'\n') {
        return Err("Сетевой помощник закрыл канал управления".into());
    }
    serde_json::from_slice(&bytes).map_err(|e| e.to_string())
}
async fn authenticated(listener: &TcpListener, token: &str) -> Result<TcpStream, String> {
    for _ in 0..32 {
        let (stream, address) = listener.accept().await.map_err(|e| e.to_string())?;
        if !address.ip().is_loopback() {
            continue;
        }
        let (read, write) = stream.into_split();
        let mut reader = BufReader::new(read);
        let auth = timeout(Duration::from_secs(2), line(&mut reader)).await;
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
async fn helper(app: &AppHandle) -> Result<mpsc::Sender<Value>, String> {
    let _guard = STARTUP.get_or_init(Default::default).lock().await;
    if let Some(control) = runtime()
        .lock()
        .await
        .control
        .as_ref()
        .filter(|tx| !tx.is_closed())
    {
        return Ok(control.clone());
    }
    let executable = prepare_helper()?;
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| e.to_string())?;
    let token = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let bootstrap = private_folder()?.join(format!("session-{}.json", uuid::Uuid::new_v4()));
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
        let mut state = runtime().lock().await;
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
        loop {
            tokio::select! {
                value=line(&mut reader)=>match value {
                    Ok(mut value) if value["type"]=="status" => {
                        last_seen = Instant::now();
                        if let Some(generation)=value["generation"].as_u64() {
                            if value["state"]=="connected" && (value["code"].as_str().is_none_or(|c|normalize_code(c).is_err()) || value["participants"].as_u64().is_none_or(|n|n<1||n>14)){break;}
                            if let Some(object)=value.as_object_mut(){object.remove("type");object.remove("generation");}
                            status_if_current(&app,generation,value).await;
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
        let mut state = runtime().lock().await;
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
async fn start(app: AppHandle, mode: &str, code: String, profile: Value) -> Result<Value, String> {
    let (generation, status) = {
        let mut state = runtime().lock().await;
        state.generation += 1;
        set_status(
            &mut state,
            json!({"state":"connecting","mode":mode,"transport":"vpn"}),
        );
        (state.generation, state.status.clone())
    };
    let _ = app.emit("vpn-room-status", status.clone());
    let mode = mode.to_owned();
    tokio::spawn(async move {
        match helper(&app).await {
            Ok(control) => {
                if runtime().lock().await.generation != generation {
                    return;
                }
                if control.send(json!({"type":"start","mode":mode,"code":code,"profile":profile,"generation":generation})).await.is_err(){status_if_current(&app,generation,json!({"state":"error","error":"Канал сетевого помощника недоступен"})).await;}
            }
            Err(error) => {
                status_if_current(
                    &app,
                    generation,
                    json!({"state":"error","mode":mode,"error":error}),
                )
                .await
            }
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
    start(app, "host", String::new(), profile).await
}
#[tauri::command]
pub async fn vpn_room_join(
    app: AppHandle,
    code: String,
    account_uuid: String,
    avatar: Option<String>,
) -> Result<Value, String> {
    let profile = room_profile(&account_uuid, avatar)?;
    start(app, "guest", normalize_code(&code)?, profile).await
}
#[tauri::command]
pub async fn vpn_room_leave(app: AppHandle) -> Result<Value, String> {
    let (generation, control) = {
        let mut state = runtime().lock().await;
        state.generation += 1;
        set_status(&mut state, json!({"state":"idle"}));
        (state.generation, state.control.clone())
    };
    if let Some(control) = control {
        let _ = control
            .send(json!({"type":"leave","generation":generation}))
            .await;
    }
    let status = json!({"state":"idle"});
    let _ = app.emit("vpn-room-status", status.clone());
    Ok(status)
}
#[tauri::command]
pub async fn vpn_room_status() -> Result<Value, String> {
    Ok(runtime().lock().await.status.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn short_code_validation_is_canonical() {
        assert_eq!(normalize_code(" ab cdef ").unwrap(), "ABCDEF");
        for bad in ["ABC", "ABCDEFGHIJKLMNOP", "ABC0EF", "ABIOEF", "ABC/EF"] {
            assert!(normalize_code(bad).is_err());
        }
    }
}
