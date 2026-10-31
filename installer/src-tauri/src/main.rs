// Prevents additional console window on Windows in release
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use serde::Serialize;
use std::fs::{self, File};
use std::io::{BufWriter, Read};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;
use tauri::{Emitter, Window};
use winreg::enums::*;
use winreg::RegKey;

#[path = "../../../setup-common/filesystem.rs"]
mod filesystem;
#[path = "../../../setup-common/webview2.rs"]
mod webview2;

static DOWNLOADED_JAVA_MSI: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);
static INSTALLED_LAUNCHER_PATH: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);
static INSTALL_ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
struct InstallGuard;
impl Drop for InstallGuard {
    fn drop(&mut self) { INSTALL_ACTIVE.store(false, std::sync::atomic::Ordering::SeqCst); }
}
const MAX_JAVA_MSI_SIZE: u64 = 512 * 1024 * 1024;
const MAX_LAUNCHER_PAYLOAD_SIZE: u64 = 512 * 1024 * 1024;

struct TemporaryFile {
    path: PathBuf,
    armed: bool,
}

impl Drop for TemporaryFile {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct JavaCheckResult {
    pub found: bool,
    pub compatible: bool,
    pub major: Option<u32>,
    pub path: Option<String>,
}

#[derive(Clone, Serialize)]
pub struct DownloadProgress {
    pub downloaded: u64,
    pub total: u64,
    pub percent: u32,
    pub speed_mb_s: f64,
}

#[tauri::command]
fn win_minimize(window: Window) {
    let _ = window.minimize();
}

#[tauri::command]
fn win_maximize(window: Window) {
    if window.is_maximized().unwrap_or(false) {
        let _ = window.unmaximize();
    } else {
        let _ = window.maximize();
    }
}

#[tauri::command]
fn win_close(window: Window) {
    if INSTALL_ACTIVE.load(std::sync::atomic::Ordering::SeqCst) { return; }
    let _ = window.close();
}

#[tauri::command]
fn win_drag(window: Window) {
    let _ = window.start_dragging();
}

fn parse_major_from_str(s: &str) -> Option<u32> {
    let mut clean = s;
    if let Some(pos) = clean.find("version \"") {
        let start = pos + 9;
        if clean.is_char_boundary(start) {
            clean = &clean[start..];
        }
    } else if let Some(pos) = clean.find("jdk-").or_else(|| clean.find("JDK-")) {
        let start = pos + 4;
        if clean.is_char_boundary(start) {
            clean = &clean[start..];
        }
    } else if let Some(pos) = clean.find("jre-").or_else(|| clean.find("JRE-")) {
        let start = pos + 4;
        if clean.is_char_boundary(start) {
            clean = &clean[start..];
        }
    }

    let parts: Vec<&str> = clean
        .split(|c: char| !c.is_ascii_digit())
        .filter(|p| !p.is_empty())
        .collect();
    if parts.is_empty() {
        return None;
    }

    if parts[0] == "1" && parts.len() > 1 {
        parts[1].parse::<u32>().ok()
    } else {
        parts[0].parse::<u32>().ok()
    }
}

fn probe_java_binary(path_str: &str) -> Option<(String, u32)> {
    let p = Path::new(path_str);
    if !p.is_file() {
        return None;
    }

    let mut cmd = Command::new(path_str);
    cmd.arg("-version");
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    if let Ok(output) = cmd.output() {
        if !output.status.success() {
            return None;
        }
        let text = format!(
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let major = parse_major_from_str(&text)?;
        return Some((path_str.to_string(), major));
    }

    None
}

#[tauri::command]
fn check_system_java() -> JavaCheckResult {
    let mut list = Vec::new();
    let mut seen = std::collections::HashSet::new();

    let candidate_dirs = vec![
        r"C:\Program Files\Java",
        r"C:\Program Files\Eclipse Adoptium",
        r"C:\Program Files\Microsoft",
        r"C:\Program Files\BellSoft",
        r"C:\Program Files\Zulu",
        r"C:\Program Files (x86)\Java",
    ];

    for base in candidate_dirs {
        if let Ok(entries) = fs::read_dir(base) {
            for entry in entries.flatten() {
                let bin = entry.path().join("bin").join("java.exe");
                let bin_str = bin.to_string_lossy().to_string();
                if bin.is_file() && seen.insert(bin_str.to_lowercase()) {
                    if let Some(inst) = probe_java_binary(&bin_str) {
                        list.push(inst);
                    }
                }
            }
        }
    }

    for env_key in &["JAVA_HOME", "JDK_HOME"] {
        if let Ok(home) = std::env::var(env_key) {
            let bin = Path::new(&home).join("bin").join("java.exe");
            let bin_str = bin.to_string_lossy().to_string();
            if bin.is_file() && seen.insert(bin_str.to_lowercase()) {
                if let Some(inst) = probe_java_binary(&bin_str) {
                    list.push(inst);
                }
            }
        }
    }

    if let Ok(path_var) = std::env::var("PATH") {
        for part in path_var.split(';') {
            let bin = Path::new(part).join("bin").join("java.exe");
            let bin_str = bin.to_string_lossy().to_string();
            if bin.is_file() && seen.insert(bin_str.to_lowercase()) {
                if let Some(inst) = probe_java_binary(&bin_str) {
                    list.push(inst);
                }
            }

            let direct = Path::new(part).join("java.exe");
            let direct_str = direct.to_string_lossy().to_string();
            if direct.is_file() && seen.insert(direct_str.to_lowercase()) {
                if let Some(inst) = probe_java_binary(&direct_str) {
                    list.push(inst);
                }
            }
        }
    }

    if list.is_empty() {
        let mut cmd = Command::new("java");
        cmd.arg("-version");
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        if let Ok(output) = cmd.output() {
            if !output.status.success() {
                return JavaCheckResult {
                    found: false,
                    compatible: false,
                    major: None,
                    path: None,
                };
            }
            let text = format!(
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            if let Some(major) = parse_major_from_str(&text) {
                list.push(("java".to_string(), major));
            }
        }
    }

    if list.is_empty() {
        return JavaCheckResult {
            found: false,
            compatible: false,
            major: None,
            path: None,
        };
    }

    // The bundled launcher targets Java 21 for current Minecraft releases.
    if let Some((path, major)) = list.iter().find(|(_, m)| *m == 21) {
        return JavaCheckResult {
            found: true,
            compatible: true,
            major: Some(*major),
            path: Some(path.clone()),
        };
    }

    if let Some((path, major)) = list.iter().find(|(_, m)| *m == 22) {
        return JavaCheckResult {
            found: true,
            compatible: true,
            major: Some(*major),
            path: Some(path.clone()),
        };
    }

    // Found but incompatible
    let (path, major) = &list[0];
    JavaCheckResult {
        found: true,
        compatible: false,
        major: Some(*major),
        path: Some(path.clone()),
    }
}

#[tauri::command]
fn get_default_install_dir() -> String {
    let mut args = std::env::args_os();
    while let Some(arg) = args.next() {
        if arg == "--update-dir" {
            if let Some(path) = args.next() {
                if let Some(path) = path.to_str() {
                    if validate_install_dir(path).is_ok() { return path.to_string(); }
                }
            }
            break;
        }
    }
    if let Some(dirs) = directories::BaseDirs::new() {
        dirs.data_local_dir()
            .join("Programs")
            .join("ChillLauncher")
            .to_string_lossy()
            .to_string()
    } else {
        r"C:\Program Files\ChillLauncher".to_string()
    }
}

#[tauri::command]
fn select_install_folder() -> Option<String> {
    rfd::FileDialog::new()
        .set_title("Выберите папку для установки ChillLauncher")
        .pick_folder()
        .map(|p| p.to_string_lossy().to_string())
}

fn verify_msi_signature(path: &Path) -> Result<(), String> {
    if !path.is_file()
        || !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("msi"))
    {
        return Err("Java installer is not a valid MSI file".to_string());
    }

    #[cfg(target_os = "windows")]
    {
        let windows_dir = std::env::var_os("WINDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        let powershell = windows_dir
            .join("System32")
            .join("WindowsPowerShell")
            .join("v1.0")
            .join("powershell.exe");
        let script = "$sig=Get-AuthenticodeSignature -LiteralPath $args[0]; if($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Subject -notmatch 'Eclipse|Adoptium'){exit 1}";
        let output = Command::new(powershell)
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .arg(path)
            .output()
            .map_err(|e| format!("Failed to verify Java installer signature: {e}"))?;
        if !output.status.success() {
            return Err(
                "Java installer signature is missing, invalid, or not issued to Adoptium"
                    .to_string(),
            );
        }
    }

    #[cfg(not(target_os = "windows"))]
    return Err("MSI signature verification is only supported on Windows".to_string());

    Ok(())
}

fn validate_install_dir(target_dir: &str) -> Result<PathBuf, String> {
    let trimmed = target_dir.trim();
    if trimmed.is_empty() || trimmed != target_dir {
        return Err("Installation directory is empty or contains outer whitespace".to_string());
    }
    if trimmed.starts_with(r"\\") || trimmed.starts_with("//") {
        return Err("Network installation directories are not allowed".to_string());
    }
    let path = PathBuf::from(trimmed);
    if !path.is_absolute()
        || path
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return Err("Installation directory must be an absolute local path".to_string());
    }
    if !path
        .file_name()
        .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("ChillLauncher"))
    {
        return Err("Installation directory must end with ChillLauncher".to_string());
    }
    filesystem::checked_directory(&path)
}

fn verify_windows_executable(path: &Path) -> Result<(), String> {
    let mut file =
        File::open(path).map_err(|e| format!("Failed to verify {}: {e}", path.display()))?;
    let mut magic = [0u8; 2];
    file.read_exact(&mut magic)
        .map_err(|e| format!("Incomplete executable {}: {e}", path.display()))?;
    if magic != *b"MZ" {
        return Err(format!(
            "Invalid Windows executable payload: {}",
            path.display()
        ));
    }
    Ok(())
}

fn commit_staged_file(staged: &Path, destination: &Path, backup: &Path) -> Result<bool, String> {
    let had_destination = match fs::symlink_metadata(destination) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
                return Err(format!(
                    "Refusing to replace non-regular file {}",
                    destination.display()
                ));
            }
            fs::rename(destination, backup)
                .map_err(|e| format!("Failed to preserve {}: {e}", destination.display()))?;
            true
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => {
            return Err(format!(
                "Failed to inspect {}: {error}",
                destination.display()
            ))
        }
    };
    if let Err(error) = fs::rename(staged, destination) {
        let restore_error = if had_destination {
            fs::rename(backup, destination).err()
        } else {
            None
        };
        return Err(restore_error.map_or_else(
            || format!("Failed to finalize {}: {error}", destination.display()),
            |restore| {
                format!(
                    "Failed to finalize {}: {error}; failed to restore previous file: {restore}",
                    destination.display()
                )
            },
        ));
    }
    Ok(had_destination)
}

fn rollback_committed_file(
    destination: &Path,
    backup: &Path,
    had_destination: bool,
) -> Result<(), String> {
    match fs::remove_file(destination) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(format!(
                "Failed to remove {} during rollback: {error}",
                destination.display()
            ));
        }
    }
    if had_destination {
        fs::rename(backup, destination).map_err(|error| {
            format!(
                "Failed to restore {} during rollback: {error}",
                destination.display()
            )
        })?;
    }
    Ok(())
}

#[tauri::command]
async fn download_java(window: Window) -> Result<String, String> {
    use futures_util::StreamExt;

    let target_url = "https://api.adoptium.net/v3/installer/latest/21/ga/windows/x64/jdk/hotspot/normal/eclipse?project=jdk";
    let client = reqwest::Client::builder()
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36")
        .connect_timeout(std::time::Duration::from_secs(15))
        .timeout(std::time::Duration::from_secs(600))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            let url = attempt.url();
            let host = url.host_str().unwrap_or("");
            let trusted = url.scheme() == "https" && matches!(
                host,
                "api.adoptium.net"
                    | "github.com"
                    | "objects.githubusercontent.com"
                    | "release-assets.githubusercontent.com"
            );
            if trusted { attempt.follow() } else { attempt.stop() }
        }))
        .build()
        .map_err(|e| format!("Failed to create HTTP client: {e}"))?;

    let response = client
        .get(target_url)
        .send()
        .await
        .map_err(|e| format!("Network request failed: {e}"))?;

    if !response.status().is_success() {
        return Err(format!(
            "Download failed with status: {}",
            response.status()
        ));
    }

    if response
        .content_length()
        .is_some_and(|size| size > MAX_JAVA_MSI_SIZE)
    {
        return Err("Java installer is larger than the allowed limit".to_string());
    }
    let total_size = response.content_length().unwrap_or(180_000_000);
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let msi_path = std::env::temp_dir().join(format!(
        "adoptium_jdk21_installer_{}_{}.msi",
        std::process::id(),
        unique
    ));
    let mut cleanup = TemporaryFile {
        path: msi_path.clone(),
        armed: true,
    };
    let file = File::options()
        .write(true)
        .create_new(true)
        .open(&msi_path)
        .map_err(|e| format!("Failed to create temp MSI file: {e}"))?;
    let mut writer = BufWriter::new(file);

    let mut stream = response.bytes_stream();
    let mut downloaded: u64 = 0;
    let start_time = Instant::now();
    let mut last_emit = Instant::now();

    while let Some(chunk_result) = stream.next().await {
        let chunk = chunk_result.map_err(|e| format!("Download stream error: {e}"))?;
        std::io::Write::write_all(&mut writer, &chunk).map_err(|e| format!("Write error: {e}"))?;
        downloaded = downloaded
            .checked_add(chunk.len() as u64)
            .ok_or_else(|| "Java installer size overflow".to_string())?;
        if downloaded > MAX_JAVA_MSI_SIZE {
            drop(writer);
            let _ = fs::remove_file(&msi_path);
            return Err("Java installer is larger than the allowed limit".to_string());
        }

        if last_emit.elapsed().as_millis() > 100 || downloaded == total_size {
            last_emit = Instant::now();
            let elapsed_sec = start_time.elapsed().as_secs_f64().max(0.001);
            let speed_mb_s = (downloaded as f64 / (1024.0 * 1024.0)) / elapsed_sec;
            let percent = if total_size > 0 {
                ((downloaded as f64 / total_size as f64) * 100.0).min(100.0) as u32
            } else {
                0
            };

            let _ = window.emit(
                "java-dl-progress",
                DownloadProgress {
                    downloaded,
                    total: total_size,
                    percent,
                    speed_mb_s,
                },
            );
        }
    }

    std::io::Write::flush(&mut writer).map_err(|e| format!("Flush error: {e}"))?;
    writer
        .get_ref()
        .sync_all()
        .map_err(|e| format!("Sync error: {e}"))?;
    drop(writer);
    verify_msi_signature(&msi_path)?;

    let mut downloaded_path = DOWNLOADED_JAVA_MSI
        .lock()
        .map_err(|_| "Java installer state is unavailable".to_string())?;
    if let Some(old_path) = downloaded_path.as_ref() {
        match fs::remove_file(old_path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(format!("Failed to remove previous Java installer: {error}"));
            }
        }
    }
    *downloaded_path = Some(msi_path.clone());
    cleanup.armed = false;

    Ok(msi_path.to_string_lossy().to_string())
}

#[tauri::command]
async fn install_java() -> Result<JavaCheckResult, String> {
    let msi_path = DOWNLOADED_JAVA_MSI
        .lock()
        .map_err(|_| "Java installer state is unavailable".to_string())?
        .take()
        .ok_or_else(|| "No verified Java installer is ready".to_string())?;
    if let Err(error) = verify_msi_signature(&msi_path) {
        let _ = fs::remove_file(&msi_path);
        return Err(error);
    }
    tokio::task::spawn_blocking(move || {
        let _cleanup = TemporaryFile {
            path: msi_path.clone(),
            armed: true,
        };
        #[cfg(target_os = "windows")]
        let msiexec = std::env::var_os("WINDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
            .join("System32")
            .join("msiexec.exe");
        #[cfg(not(target_os = "windows"))]
        let msiexec = PathBuf::from("msiexec");
        let mut cmd = Command::new(msiexec);
        cmd.args([
            "/i",
            &msi_path.to_string_lossy(),
            "/passive",
            "ADDLOCAL=FeatureMain,FeatureJavaHome,FeatureJarFileRunWith",
        ]);
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
        }

        let status = cmd
            .status()
            .map_err(|e| format!("Failed to run msiexec: {e}"))?;

        if !status.success() {
            let code = status.code().unwrap_or(-1);
            if code != 3010 {
                return Err(format!("Java installation exited with code {code}"));
            }
        }

        // Allow system to settle and verify
        std::thread::sleep(std::time::Duration::from_millis(1500));
        let res = check_system_java();
        if !res.compatible {
            return Err(
                "Java installer finished, but a compatible Java 21/22 runtime was not detected"
                    .to_string(),
            );
        }
        Ok(res)
    })
    .await
    .map_err(|e| format!("Worker task failed: {e}"))?
}

#[cfg(any())]
#[tauri::command]
async fn download_launcher(window: Window) -> Result<String, String> {
    use futures_util::StreamExt;

    let default_url =
        "https://github.com/ChillPaiper/ChillLauncher/releases/latest/download/ChillLauncher.exe";
    let target_url =
        std::env::var("CHILL_LAUNCHER_URL").unwrap_or_else(|_| default_url.to_string());

    let client = reqwest::Client::builder()
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36")
        .build()
        .map_err(|e| format!("Failed to create HTTP client: {e}"))?;

    let resp_res = client.get(&target_url).send().await;

    let should_fallback = match &resp_res {
        Ok(resp) => !resp.status().is_success(),
        Err(_) => true,
    };

    if should_fallback {
        // Try finding ChillLauncher.exe next to installer or in current dir
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()));
        let local_candidate = exe_dir
            .as_ref()
            .map(|d| d.join("ChillLauncher.exe"))
            .filter(|p| p.exists())
            .or_else(|| {
                let cur = std::env::current_dir().ok()?;
                let p = cur.join("ChillLauncher.exe");
                if p.exists() {
                    Some(p)
                } else {
                    None
                }
            });

        if let Some(local_path) = local_candidate {
            let temp_path = std::env::temp_dir().join("ChillLauncher_latest.tmp");
            fs::copy(&local_path, &temp_path)
                .map_err(|e| format!("Failed to copy local ChillLauncher.exe: {e}"))?;

            let total_size = fs::metadata(&temp_path)
                .map(|m| m.len())
                .unwrap_or(15_800_000);
            let _ = window.emit(
                "launcher-dl-progress",
                DownloadProgress {
                    downloaded: total_size,
                    total: total_size,
                    percent: 100,
                    speed_mb_s: 100.0,
                },
            );

            return Ok(temp_path.to_string_lossy().to_string());
        }

        let status_desc = match resp_res {
            Ok(r) => format!("Download failed with status: {}", r.status()),
            Err(e) => format!("Network error: {e}"),
        };
        return Err(format!(
            "{status_desc}. Релиз ChillLauncher.exe ещё не опубликован на GitHub. Поместите ChillLauncher.exe рядом с установщиком или опубликуйте релиз."
        ));
    }

    let response = resp_res.unwrap();
    let total_size = response.content_length().unwrap_or(16_000_000);
    let temp_path = std::env::temp_dir().join("ChillLauncher_latest.tmp");
    let file =
        File::create(&temp_path).map_err(|e| format!("Failed to create temporary file: {e}"))?;
    let mut writer = BufWriter::new(file);

    let mut stream = response.bytes_stream();
    let mut downloaded: u64 = 0;
    let start_time = Instant::now();
    let mut last_emit = Instant::now();

    while let Some(chunk_result) = stream.next().await {
        let chunk = chunk_result.map_err(|e| format!("Download stream error: {e}"))?;
        std::io::Write::write_all(&mut writer, &chunk).map_err(|e| format!("Write error: {e}"))?;
        downloaded += chunk.len() as u64;

        if last_emit.elapsed().as_millis() > 100 || downloaded == total_size {
            last_emit = Instant::now();
            let elapsed_sec = start_time.elapsed().as_secs_f64().max(0.001);
            let speed_mb_s = (downloaded as f64 / (1024.0 * 1024.0)) / elapsed_sec;
            let percent = if total_size > 0 {
                ((downloaded as f64 / total_size as f64) * 100.0).min(100.0) as u32
            } else {
                0
            };

            let _ = window.emit(
                "launcher-dl-progress",
                DownloadProgress {
                    downloaded,
                    total: total_size,
                    percent,
                    speed_mb_s,
                },
            );
        }
    }

    std::io::Write::flush(&mut writer).map_err(|e| format!("Flush error: {e}"))?;

    Ok(temp_path.to_string_lossy().to_string())
}

static PAYLOAD_GZ: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/payload.gz"));
static UNINSTALLER_BIN: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/Uninstall.exe"));

fn create_shortcut(target: &Path, shortcut_path: &Path) -> Result<(), String> {
    let mut sl = mslnk::ShellLink::new(target).map_err(|e| format!("Shortcut error: {e}"))?;
    if let Some(parent) = target.parent() {
        sl.set_working_dir(Some(parent.to_string_lossy().to_string()));
    }
    sl.set_icon_location(Some(target.to_string_lossy().to_string()));
    sl.create_lnk(shortcut_path)
        .map_err(|e| format!("Failed to create lnk: {e}"))?;
    Ok(())
}

fn register_uninstaller(install_dir: &Path, exe_path: &Path) -> Result<(), String> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let subkey_path = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\ChillLauncher";
    let (key, _) = hkcu
        .create_subkey(subkey_path)
        .map_err(|e| format!("Registry create failed: {e}"))?;

    let exe_str = exe_path.to_string_lossy().to_string();
    let dir_str = install_dir.to_string_lossy().to_string();
    let uninst_path = install_dir.join("Uninstall.exe");
    let uninst_str = uninst_path.to_string_lossy().to_string();

    key.set_value("DisplayName", &"ChillLauncher")
        .map_err(|e| e.to_string())?;
    key.set_value("DisplayIcon", &format!("\"{exe_str}\",0"))
        .map_err(|e| e.to_string())?;
    key.set_value("DisplayVersion", &env!("CARGO_PKG_VERSION"))
        .map_err(|e| e.to_string())?;
    key.set_value("Publisher", &"chill")
        .map_err(|e| e.to_string())?;
    key.set_value("InstallLocation", &dir_str)
        .map_err(|e| e.to_string())?;
    let size_kib = filesystem::directory_size(install_dir)?.div_ceil(1024).min(u32::MAX as u64) as u32;
    key.set_value("EstimatedSize", &size_kib).map_err(|e| e.to_string())?;
    key.set_value("NoModify", &1u32).map_err(|e| e.to_string())?;
    key.set_value("NoRepair", &1u32).map_err(|e| e.to_string())?;
    key.set_value("UninstallString", &format!("\"{uninst_str}\""))
        .map_err(|e| e.to_string())?;
    key.set_value(
        "QuietUninstallString",
        &format!("\"{uninst_str}\" --silent"),
    )
    .map_err(|e| e.to_string())?;

    Ok(())
}

#[tauri::command]
async fn install_launcher(target_dir: String, clean_install: bool) -> Result<String, String> {
    if INSTALL_ACTIVE.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return Err("Установка уже выполняется.".into());
    }
    tokio::task::spawn_blocking(move || {
        let _guard = InstallGuard;
        let inst_path = validate_install_dir(&target_dir)?;
        if clean_install {
            let setup_exe = std::env::current_exe().map_err(|e| e.to_string())?;
            if setup_exe.starts_with(&inst_path) {
                return Err("Перемести установщик за пределы очищаемой папки перед чистой установкой.".into());
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                for name in ["ChillLauncher.exe", "craft-launcher.exe", "Uninstall.exe"] {
                    let executable = inst_path.join(name);
                    if executable.exists() {
                        File::options().read(true).share_mode(0).open(&executable)
                            .map_err(|_| "Закрой лаунчер и деинсталлятор перед чистой установкой.".to_string())?;
                    }
                }
            }
            filesystem::clear_directory(&inst_path, None)?;
        }
        fs::create_dir_all(&inst_path)
            .map_err(|e| format!("Failed to create directory {target_dir}: {e}"))?;
        let install_metadata = fs::symlink_metadata(&inst_path)
            .map_err(|e| format!("Failed to inspect installation directory: {e}"))?;
        if install_metadata.file_type().is_symlink() || !install_metadata.file_type().is_dir() {
            return Err("Installation directory is not a regular directory".to_string());
        }

        let exe_path = inst_path.join("ChillLauncher.exe");
        let uninstaller_path = inst_path.join("Uninstall.exe");
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let exe_temp = inst_path.join(format!(".ChillLauncher.exe.{unique}.installing"));
        let uninstaller_temp = inst_path.join(format!(".Uninstall.exe.{unique}.installing"));
        let exe_backup = inst_path.join(format!(".ChillLauncher.exe.{unique}.backup"));
        let uninstaller_backup = inst_path.join(format!(".Uninstall.exe.{unique}.backup"));

        let stage_result = (|| -> Result<(), String> {
            use flate2::read::GzDecoder;
            let decoder = GzDecoder::new(PAYLOAD_GZ);
            let out_file = File::options()
                .write(true)
                .create_new(true)
                .open(&exe_temp)
                .map_err(|e| format!("Failed to create {}: {e}", exe_temp.display()))?;
            let mut writer = BufWriter::new(out_file);
            let decompressed = std::io::copy(
                &mut decoder.take(MAX_LAUNCHER_PAYLOAD_SIZE + 1),
                &mut writer,
            )
            .map_err(|e| format!("Decompression failed: {e}"))?;
            if decompressed > MAX_LAUNCHER_PAYLOAD_SIZE {
                return Err("Embedded launcher payload is unexpectedly large".to_string());
            }
            std::io::Write::flush(&mut writer).map_err(|e| format!("Flush failed: {e}"))?;
            writer
                .get_ref()
                .sync_all()
                .map_err(|e| format!("Sync failed: {e}"))?;
            drop(writer);
            verify_windows_executable(&exe_temp)?;

            let mut uninstaller = File::options()
                .write(true)
                .create_new(true)
                .open(&uninstaller_temp)
                .map_err(|e| format!("Failed to stage Uninstall.exe: {e}"))?;
            std::io::Write::write_all(&mut uninstaller, UNINSTALLER_BIN)
                .map_err(|e| format!("Failed to stage Uninstall.exe: {e}"))?;
            uninstaller
                .sync_all()
                .map_err(|e| format!("Failed to sync Uninstall.exe: {e}"))?;
            drop(uninstaller);
            verify_windows_executable(&uninstaller_temp)?;
            Ok(())
        })();
        if let Err(error) = stage_result {
            let _ = fs::remove_file(&exe_temp);
            let _ = fs::remove_file(&uninstaller_temp);
            return Err(error);
        }

        let exe_had_backup = commit_staged_file(&exe_temp, &exe_path, &exe_backup)?;
        match commit_staged_file(&uninstaller_temp, &uninstaller_path, &uninstaller_backup) {
            Ok(_) => {}
            Err(error) => {
                let rollback =
                    rollback_committed_file(&exe_path, &exe_backup, exe_had_backup).err();
                let _ = fs::remove_file(&uninstaller_temp);
                return Err(rollback.map_or(error.clone(), |rollback| {
                    format!("{error}; rollback failed: {rollback}")
                }));
            }
        }
        let _ = fs::remove_file(&exe_backup);
        let _ = fs::remove_file(&uninstaller_backup);

        // Create Start Menu shortcut
        if let Some(base_dirs) = directories::BaseDirs::new() {
            let start_menu = base_dirs
                .data_dir() // AppData\Roaming
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs");
            if start_menu.exists() {
                let shortcut = start_menu.join("ChillLauncher.lnk");
                create_shortcut(&exe_path, &shortcut)?;
            }
        }

        // Register in Windows Registry
        register_uninstaller(&inst_path, &exe_path)?;

        let mut installed_path = INSTALLED_LAUNCHER_PATH
            .lock()
            .map_err(|_| "Installer state is unavailable".to_string())?;
        *installed_path = Some(exe_path.clone());
        Ok(exe_path.to_string_lossy().to_string())
    })
    .await
    .map_err(|e| format!("Worker failed: {e}"))?
}

#[tauri::command]
fn launch_app_and_exit(launch_app: bool, create_desktop_shortcut: bool) -> Result<(), String> {
    let exe = INSTALLED_LAUNCHER_PATH
        .lock()
        .ok()
        .and_then(|path| path.clone());
    if create_desktop_shortcut {
        let target = exe
            .as_ref()
            .filter(|path| path.is_file())
            .ok_or_else(|| "Installed launcher was not found".to_string())?;
        let desktop = directories::UserDirs::new()
            .and_then(|dirs| dirs.desktop_dir().map(Path::to_path_buf))
            .ok_or_else(|| "Desktop folder was not found".to_string())?;
        create_shortcut(target, &desktop.join("ChillLauncher.lnk"))?;
    }
    if launch_app {
        if let Some(exe) = exe.filter(|path| path.is_file()) {
            let mut cmd = Command::new(&exe);
            if let Some(parent) = exe.parent() {
                cmd.current_dir(parent);
            }
            let _ = cmd.spawn();
        }
    }
    std::process::exit(0);
}

fn main() {
    // No window can open without WebView2, so check and repair it first.
    if let Some(code) = webview2::handle_repair_flag() {
        std::process::exit(code);
    }
    if !webview2::ensure_runtime() {
        return;
    }
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            win_minimize,
            win_maximize,
            win_close,
            win_drag,
            check_system_java,
            get_default_install_dir,
            select_install_folder,
            download_java,
            install_java,
            install_launcher,
            launch_app_and_exit,
        ])
        .build(tauri::generate_context!())
        .expect("error while running ChillLauncher Setup")
        .run(|_, event| {
            if let tauri::RunEvent::WindowEvent { event: tauri::WindowEvent::CloseRequested { api, .. }, .. } = event {
                if INSTALL_ACTIVE.load(std::sync::atomic::Ordering::SeqCst) { api.prevent_close(); }
            }
        });
}
