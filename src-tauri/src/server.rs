use chill_core::{Artifact, Engine, JAR_LIMIT};
use futures::StreamExt;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use tauri::Emitter;
use tokio::process::Command;

const USER_AGENT: &str = chill_core::AGENT;
const MAX_SERVER_JAR: usize = JAR_LIMIT as usize;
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
    if !matches!(
        platform,
        "paper" | "purpur" | "vanilla" | "spigot" | "craftbukkit"
    ) || (platform == "vanilla" && chill_core::validate_version(version).is_err())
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
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())
}

async fn fetch(client: &reqwest::Client, url: &str, limit: usize) -> Result<Vec<u8>, String> {
    let response = client.get(url).send().await.map_err(|e| e.to_string())?;
    if !response.status().is_success()
        || response.content_length().is_some_and(|n| n > limit as u64)
    {
        return Err(format!(
            "Server catalog: HTTP {} or size limit exceeded",
            response.status()
        ));
    }
    let mut bytes = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| e.to_string())?;
        if bytes.len() + chunk.len() > limit {
            return Err("Server file too large".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}
async fn catalog(
    client: &reqwest::Client,
    url: &str,
    artifact: Option<&Artifact>,
) -> Result<Value, String> {
    let bytes = fetch(client, url, 8 * 1024 * 1024).await?;
    if let Some(a) = artifact {
        a.verify(&bytes).map_err(|e| e.to_string())?;
    }
    serde_json::from_slice(&bytes).map_err(|e| e.to_string())
}
#[tauri::command]
pub async fn server_versions(platform: String) -> Result<Vec<String>, String> {
    let Ok(engine) = platform.parse::<Engine>() else {
        return Ok(Vec::new());
    };
    let client = http_client()?;
    engine
        .versions(&catalog(&client, engine.index(), None).await?)
        .map_err(|e| e.to_string())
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
    let engine = platform.parse::<Engine>().map_err(|_| {
        "Build Spigot or CraftBukkit with BuildTools, then import its JAR".to_string()
    })?;
    let directory = server_dir(&game_dir, &server_id, true)?;
    if regular_file(&directory.join("server.jar"))? {
        return Err("Server already installed".into());
    }
    let client = http_client()?;
    let url = engine.catalog_url(version).map_err(|e| e.to_string())?;
    let index = catalog(&client, &url, None).await?;
    let data = if engine == Engine::Vanilla {
        let release = chill_core::release(&index, version).map_err(|e| e.to_string())?;
        catalog(&client, &release.url, Some(&release)).await?
    } else {
        index
    };
    let jar = engine.jar(version, &data).map_err(|e| e.to_string())?;
    let bytes = fetch(&client, &jar.url, MAX_SERVER_JAR).await?;
    jar.verify_jar(&bytes).map_err(|e| e.to_string())?;
    install_bytes(&directory, &bytes)
}

#[tauri::command]
pub async fn server_import(game_dir: String, server_id: String) -> Result<bool, String> {
    let (platform, _) = validate_server_id(&server_id)?;
    if !matches!(platform, "spigot" | "craftbukkit") {
        return Err("Use the official download for Paper, Purpur or Vanilla".into());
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

fn parse_online_mode(content: &str) -> bool {
    let mut mode = true;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('!') {
            continue;
        }
        if let Some((key, value)) = trimmed.split_once('=') {
            if key.trim() == "online-mode" {
                mode = !value.trim().eq_ignore_ascii_case("false");
            }
        }
    }
    mode
}

fn read_online_mode(directory: &Path) -> Result<(bool, bool), String> {
    let path = directory.join("server.properties");
    if !regular_file(&path)? {
        return Ok((true, false));
    }
    let content = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    Ok((parse_online_mode(&content), true))
}

fn update_properties_online_mode(content: &str, online_mode: bool) -> String {
    let value = if online_mode { "true" } else { "false" };
    let mut updated = false;
    let mut lines: Vec<String> = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('#') && !trimmed.starts_with('!') {
            if let Some((key, _)) = trimmed.split_once('=') {
                if key.trim() == "online-mode" {
                    if !updated {
                        lines.push(format!("online-mode={value}"));
                        updated = true;
                    }
                    continue;
                }
            }
        }
        lines.push(line.to_string());
    }
    if !updated {
        lines.push(format!("online-mode={value}"));
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

fn write_online_mode(directory: &Path, online_mode: bool) -> Result<(), String> {
    let path = directory.join("server.properties");
    let next = if regular_file(&path)? {
        let content = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        update_properties_online_mode(&content, online_mode)
    } else {
        format!(
            "# Updated by ChillLauncher\nonline-mode={}\n",
            if online_mode { "true" } else { "false" }
        )
    };
    let temporary = directory.join(format!(".server-properties-{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| -> Result<(), String> {
        std::fs::write(&temporary, next).map_err(|e| e.to_string())?;
        std::fs::rename(&temporary, &path).map_err(|e| e.to_string())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(temporary);
    }
    result
}

#[tauri::command]
pub fn server_set_online_mode(
    game_dir: String,
    server_id: String,
    online_mode: bool,
) -> Result<(), String> {
    let directory = server_dir(&game_dir, &server_id, true)?;
    if running()
        .lock()
        .map_err(|e| e.to_string())?
        .contains(&server_id)
    {
        return Err("Останови сервер перед сменой режима входа".into());
    }
    write_online_mode(&directory, online_mode)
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
    let (online_mode, has_properties) = read_online_mode(&directory)?;
    let active = running()
        .lock()
        .map_err(|e| e.to_string())?
        .contains(&server_id);
    Ok(json!({
        "installed": installed, "eulaAccepted": accepted,
        "running": active, "cpuAvailable": available_processors(),
        "onlineMode": online_mode, "hasProperties": has_properties
    }))
}

fn available_processors() -> usize {
    std::thread::available_parallelism().map_or(1, usize::from)
}

fn processor_option(cpu: usize, available: usize) -> Result<Option<String>, String> {
    if cpu > available {
        return Err(format!(
            "Для Java доступно до {available} логических процессоров. Выбери меньше или «Авто»."
        ));
    }
    // Let the JVM detect its own processor count in automatic mode.
    Ok((cpu > 0).then(|| format!("-XX:ActiveProcessorCount={cpu}")))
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
    cpu: Option<usize>,
    online_mode: Option<bool>,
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
    if let Some(mode) = online_mode {
        write_online_mode(&directory, mode)?;
    }
    let available = crate::java::runtime::get_system_ram_mb()
        .saturating_sub(512)
        .clamp(1024, 262_144) as u32;
    if ram_mb < 1024 || ram_mb > available {
        return Err(format!("Server RAM must be 1024–{available} MB"));
    }
    let cpu_option = processor_option(cpu.unwrap_or_default(), available_processors())?;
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
        .args(cpu_option)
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
    fn local_server_cpu_follows_jvm_or_selects_an_available_count() {
        assert!(super::available_processors() > 0);
        assert_eq!(super::processor_option(0, 8).unwrap(), None);
        for count in [1, 4, 8] {
            assert_eq!(
                super::processor_option(count, 8).unwrap(),
                Some(format!("-XX:ActiveProcessorCount={count}"))
            );
        }
        assert!(super::processor_option(9, 8).is_err());
        assert!(super::processor_option(usize::MAX, 8).is_err());
    }

    #[test]
    fn online_mode_preserves_properties_and_deduplicates() {
        assert!(super::parse_online_mode("motd=Hello\n"));
        assert!(!super::parse_online_mode("# online-mode=true\nonline-mode=false\n"));
        let original = "#Minecraft server properties\nmotd=Test\nonline-mode=true\nserver-port=25565\nonline-mode=true\n";
        let updated = super::update_properties_online_mode(original, false);
        assert_eq!(
            updated,
            "#Minecraft server properties\nmotd=Test\nonline-mode=false\nserver-port=25565\n"
        );
        assert!(!super::parse_online_mode(&updated));
        let appended = super::update_properties_online_mode("motd=Hi\n", false);
        assert_eq!(appended, "motd=Hi\nonline-mode=false\n");
        let dir = std::env::temp_dir().join(format!(
            "chill-server-props-test-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(super::read_online_mode(&dir).unwrap(), (true, false));
        super::write_online_mode(&dir, false).unwrap();
        assert_eq!(super::read_online_mode(&dir).unwrap(), (false, true));
        super::write_online_mode(&dir, true).unwrap();
        assert_eq!(super::read_online_mode(&dir).unwrap(), (true, true));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ids_cannot_escape_server_directory() {
        assert!(super::validate_server_id("paper-1.21.1").is_ok());
        assert!(super::validate_server_id("vanilla-1.21.11").is_ok());
        assert!(super::validate_server_id("vanilla-1..21").is_err());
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
