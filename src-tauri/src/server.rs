use futures::StreamExt;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use tauri::Emitter;
use tokio::process::Command;

const USER_AGENT: &str = "ChillLauncher/1.5.0 (https://chillpaiper.ru)";
const MAX_SERVER_JAR: usize = 160 * 1024 * 1024;
type RunningServers = HashSet<String>;
static RUNNING: OnceLock<Mutex<RunningServers>> = OnceLock::new();
static STARTING: AtomicBool = AtomicBool::new(false);

struct StartingGuard;
impl Drop for StartingGuard {
    fn drop(&mut self) {
        STARTING.store(false, Ordering::SeqCst);
    }
}

fn running() -> &'static Mutex<RunningServers> {
    RUNNING.get_or_init(|| Mutex::new(HashSet::new()))
}

pub fn validate_server_id(id: &str) -> Result<(&str, &str), String> {
    let (platform, version) = id.split_once('-').ok_or("Invalid server identifier")?;
    if !matches!(platform, "paper" | "purpur" | "spigot" | "craftbukkit")
        || version.is_empty()
        || version.len() > 40
        || !version
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'.')
    {
        return Err("Invalid server identifier".into());
    }
    Ok((platform, version))
}

pub fn server_dir(game_dir: &str, id: &str, create: bool) -> Result<PathBuf, String> {
    validate_server_id(id)?;
    let game = crate::path_safety::game_directory(game_dir, create).map_err(|e| e.to_string())?;
    crate::path_safety::child_directory(&game, &["servers", id], create).map_err(|e| e.to_string())
}

fn regular_file(path: &Path) -> Result<bool, String> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_file() => {
            Err("Unsafe server file".into())
        }
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.to_string()),
    }
}

fn http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(std::time::Duration::from_secs(12))
        .timeout(std::time::Duration::from_secs(120))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            let host = attempt.url().host_str().unwrap_or("");
            if attempt.url().scheme() == "https"
                && matches!(
                    host,
                    "fill.papermc.io"
                        | "fill-data.papermc.io"
                        | "api.papermc.io"
                        | "api.purpurmc.org"
                )
                && attempt.previous().len() < 4
            {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .build()
        .map_err(|e| e.to_string())
}

async fn get_json(client: &reqwest::Client, url: &str) -> Result<Value, String> {
    let response = client.get(url).send().await.map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!(
            "Server catalog returned HTTP {}",
            response.status()
        ));
    }
    if response
        .content_length()
        .is_some_and(|size| size > 4 * 1024 * 1024)
    {
        return Err("Server catalog is too large".into());
    }
    let bytes = response.bytes().await.map_err(|e| e.to_string())?;
    if bytes.len() > 4 * 1024 * 1024 {
        return Err("Server catalog is too large".into());
    }
    serde_json::from_slice(&bytes).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn server_versions(platform: String) -> Result<Vec<String>, String> {
    if !matches!(platform.as_str(), "paper" | "purpur") {
        return Ok(Vec::new());
    }
    let client = http_client()?;
    let mut versions = Vec::new();
    if platform == "paper" {
        let data = get_json(&client, "https://fill.papermc.io/v3/projects/paper").await?;
        if let Some(groups) = data["versions"].as_object() {
            for group in groups.values() {
                if let Some(items) = group.as_array() {
                    for item in items {
                        if let Some(version) = item.as_str() {
                            versions.push(version.to_owned());
                        }
                    }
                }
            }
        }
    } else {
        let data = get_json(&client, "https://api.purpurmc.org/v2/purpur/").await?;
        if let Some(items) = data["versions"].as_array() {
            for item in items {
                if let Some(version) = item.as_str() {
                    versions.push(version.to_owned());
                }
            }
        }
    }
    versions.retain(|v| validate_server_id(&format!("{platform}-{v}")).is_ok());
    versions.sort_by(|a, b| {
        let numbers = |value: &str| {
            value
                .split('.')
                .map(|part| part.parse::<u32>().unwrap_or(0))
                .collect::<Vec<_>>()
        };
        numbers(b).cmp(&numbers(a))
    });
    versions.dedup();
    Ok(versions)
}

fn valid_download_url(raw: &str, platform: &str) -> Result<(), String> {
    let url = reqwest::Url::parse(raw).map_err(|e| e.to_string())?;
    let trusted = match platform {
        "paper" => matches!(
            url.host_str(),
            Some("fill.papermc.io" | "fill-data.papermc.io" | "api.papermc.io")
        ),
        "purpur" => url.host_str() == Some("api.purpurmc.org"),
        _ => false,
    };
    if url.scheme() != "https" || !trusted || !url.username().is_empty() || url.password().is_some()
    {
        return Err("Untrusted server download URL".into());
    }
    Ok(())
}

async fn download_jar(
    client: &reqwest::Client,
    url: &str,
    platform: &str,
    expected_sha256: Option<&str>,
) -> Result<Vec<u8>, String> {
    valid_download_url(url, platform)?;
    let response = client.get(url).send().await.map_err(|e| e.to_string())?;
    if !response.status().is_success()
        || response
            .content_length()
            .is_some_and(|n| n > MAX_SERVER_JAR as u64)
    {
        return Err(format!(
            "Server download failed: HTTP {}",
            response.status()
        ));
    }
    let mut bytes = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| e.to_string())?;
        if bytes.len() + chunk.len() > MAX_SERVER_JAR {
            return Err("Server JAR is too large".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    if bytes.len() < 100_000 || !bytes.starts_with(b"PK") {
        return Err("Downloaded file is not a server JAR".into());
    }
    if let Some(expected) = expected_sha256 {
        let actual = hex::encode(Sha256::digest(&bytes));
        if !actual.eq_ignore_ascii_case(expected) {
            return Err("Server JAR checksum mismatch".into());
        }
    }
    Ok(bytes)
}

fn install_bytes(directory: &Path, bytes: &[u8]) -> Result<(), String> {
    let target = directory.join("server.jar");
    if regular_file(&target)? {
        return Err(
            "Server already installed. Remove or back up server.jar before replacing it.".into(),
        );
    }
    let temporary = directory.join(format!(".server-{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| -> Result<(), String> {
        std::fs::write(&temporary, bytes).map_err(|e| e.to_string())?;
        std::fs::rename(&temporary, &target).map_err(|e| e.to_string())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(temporary);
    }
    result
}

#[tauri::command]
pub async fn server_install(game_dir: String, server_id: String) -> Result<(), String> {
    let (platform, version) = validate_server_id(&server_id)?;
    if !matches!(platform, "paper" | "purpur") {
        return Err("Build Spigot or CraftBukkit with BuildTools, then import its JAR".into());
    }
    let directory = server_dir(&game_dir, &server_id, true)?;
    if regular_file(&directory.join("server.jar"))? {
        return Err("Server already installed".into());
    }
    let client = http_client()?;
    let (url, sha256) = if platform == "paper" {
        let endpoint =
            format!("https://fill.papermc.io/v3/projects/paper/versions/{version}/builds");
        let builds = get_json(&client, &endpoint).await?;
        let stable = builds
            .as_array()
            .and_then(|items| items.iter().find(|item| item["channel"] == "STABLE"))
            .ok_or("No stable Paper build for this Minecraft version")?;
        let download = &stable["downloads"]["server:default"];
        let url = download["url"]
            .as_str()
            .ok_or("Paper download URL missing")?;
        let hash = download["checksums"]["sha256"]
            .as_str()
            .ok_or("Paper checksum missing")?;
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("Paper checksum invalid".into());
        }
        (url.to_owned(), Some(hash.to_owned()))
    } else {
        (
            format!("https://api.purpurmc.org/v2/purpur/{version}/latest/download"),
            None,
        )
    };
    let bytes = download_jar(&client, &url, platform, sha256.as_deref()).await?;
    install_bytes(&directory, &bytes)
}

#[tauri::command]
pub async fn server_import(game_dir: String, server_id: String) -> Result<bool, String> {
    let (platform, _) = validate_server_id(&server_id)?;
    if !matches!(platform, "spigot" | "craftbukkit") {
        return Err("Use the official download for Paper or Purpur".into());
    }
    let Some(selected) = rfd::AsyncFileDialog::new()
        .add_filter("Server JAR", &["jar"])
        .pick_file()
        .await
    else {
        return Ok(false);
    };
    let path = selected.path();
    let meta = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if meta.file_type().is_symlink()
        || !meta.is_file()
        || meta.len() < 100_000
        || meta.len() > MAX_SERVER_JAR as u64
    {
        return Err("Select a regular server JAR under 160 MB".into());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    if !bytes.starts_with(b"PK") {
        return Err("Selected file is not a JAR".into());
    }
    let directory = server_dir(&game_dir, &server_id, true)?;
    install_bytes(&directory, &bytes)?;
    Ok(true)
}

#[tauri::command]
pub fn server_status(game_dir: String, server_id: String) -> Result<Value, String> {
    let directory = server_dir(&game_dir, &server_id, true)?;
    let installed = regular_file(&directory.join("server.jar"))?;
    let eula_path = directory.join("eula.txt");
    let accepted = regular_file(&eula_path)?
        && std::fs::read_to_string(&eula_path)
            .map_err(|e| e.to_string())?
            .lines()
            .any(|line| line.trim() == "eula=true");
    let active = running()
        .lock()
        .map_err(|e| e.to_string())?
        .contains(&server_id);
    Ok(json!({"installed": installed, "eulaAccepted": accepted, "running": active}))
}

#[tauri::command]
pub fn server_accept_eula(game_dir: String, server_id: String) -> Result<(), String> {
    let directory = server_dir(&game_dir, &server_id, true)?;
    if !regular_file(&directory.join("server.jar"))? {
        return Err("Install the server first".into());
    }
    let path = directory.join("eula.txt");
    if regular_file(&path)?
        && std::fs::read_to_string(&path)
            .map_err(|e| e.to_string())?
            .lines()
            .any(|line| line.trim() == "eula=true")
    {
        return Ok(());
    }
    std::fs::write(
        path,
        "# Accepted in ChillLauncher by the server owner\neula=true\n",
    )
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn server_start(
    app: tauri::AppHandle,
    game_dir: String,
    server_id: String,
    ram_mb: u32,
) -> Result<(), String> {
    if STARTING.swap(true, Ordering::SeqCst) {
        return Err("A server is already starting".into());
    }
    let _starting = StartingGuard;
    let (_, version) = validate_server_id(&server_id)?;
    let directory = server_dir(&game_dir, &server_id, false)?;
    if !regular_file(&directory.join("server.jar"))? {
        return Err("Install the server first".into());
    }
    if !server_status(game_dir.clone(), server_id.clone())?["eulaAccepted"]
        .as_bool()
        .unwrap_or(false)
    {
        return Err("Accept the Minecraft EULA before starting the server".into());
    }
    let available = crate::java::runtime::get_system_ram_mb()
        .saturating_sub(512)
        .clamp(1024, 262_144) as u32;
    if ram_mb < 1024 || ram_mb > available {
        return Err(format!("Server RAM must be 1024–{available} MB"));
    }
    if !running().lock().map_err(|e| e.to_string())?.is_empty() {
        return Err("A server is already running".into());
    }
    let root = crate::path_safety::game_directory(&game_dir, false).map_err(|e| e.to_string())?;
    let java = crate::java::runtime::find_or_install_java(
        &app,
        &root,
        crate::java::runtime::mc_version_to_java_major(version),
    )
    .await
    .map_err(|e| e.to_string())?;
    let mut command = Command::new(java);
    command
        .arg("-Xms1024M")
        .arg(format!("-Xmx{ram_mb}M"))
        .args(["-jar", "server.jar", "nogui"])
        .current_dir(&directory);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Give Java its own console with real stdin/stdout, not pipes owned by
        // the launcher. Players can type server commands directly there.
        const CREATE_NEW_CONSOLE: u32 = 0x00000010;
        command.as_std_mut().creation_flags(CREATE_NEW_CONSOLE);
    }
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    running()
        .lock()
        .map_err(|e| e.to_string())?
        .insert(server_id.clone());
    tauri::async_runtime::spawn(async move {
        let result = child.wait().await;
        if let Ok(mut active) = running().lock() {
            active.remove(&server_id);
        }
        let _ = app.emit(
            "server-exit",
            json!({"serverId": server_id, "code": result.ok().and_then(|s| s.code())}),
        );
    });
    Ok(())
}

#[tauri::command]
pub fn server_open_folder(game_dir: String, server_id: String) -> Result<(), String> {
    let directory = server_dir(&game_dir, &server_id, true)?;
    open::that(directory).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn ids_cannot_escape_server_directory() {
        assert!(super::validate_server_id("paper-1.21.1").is_ok());
        for id in [
            "paper-../bad",
            "paper-",
            "unknown-1.21",
            "paper-1.21\\x",
            "paper-C:",
        ] {
            assert!(super::validate_server_id(id).is_err());
        }
    }
}
