/// Java Runtime detection and system RAM query.
use crate::error::LauncherError;
use futures::StreamExt;
use sha1::{Digest, Sha1};
use std::io::Write;
use std::path::{Path, PathBuf};
use tauri::Emitter;

const RUNTIME_INDEX_URL: &str =
    "https://piston-meta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json";
const MAX_RUNTIME_INDEX_SIZE: u64 = 8 * 1024 * 1024;
const MAX_RUNTIME_MANIFEST_SIZE: u64 = 32 * 1024 * 1024;
const MAX_RUNTIME_FILE_SIZE: u64 = 512 * 1024 * 1024;
const MAX_RUNTIME_TOTAL_SIZE: u64 = 2 * 1024 * 1024 * 1024;
const MAX_RUNTIME_FILES: usize = 20_000;

#[derive(Debug, Clone)]
struct JavaInstallation {
    path: String,
    major: u32,
}

struct RuntimeDownloadGuard {
    path: PathBuf,
    armed: bool,
}

impl Drop for RuntimeDownloadGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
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

fn probe_java_binary(path_str: &str) -> Option<JavaInstallation> {
    let p = Path::new(path_str);
    if !p.is_file() {
        return None;
    }

    let mut cmd = std::process::Command::new(path_str);
    cmd.arg("-version");
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let output_res = cmd.output();
    if let Ok(output) = output_res {
        if !output.status.success() {
            return None;
        }
        let text = format!(
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let major = parse_major_from_str(&text)?;
        return Some(JavaInstallation {
            path: path_str.to_string(),
            major,
        });
    }

    None
}

/// Collects all installed Java runtimes on the system.
fn collect_java_installations() -> Vec<JavaInstallation> {
    let mut list = Vec::new();
    let mut seen = std::collections::HashSet::new();

    let candidates_dirs = if cfg!(target_os = "windows") {
        vec![
            r"C:\Program Files\Java",
            r"C:\Program Files\Eclipse Adoptium",
            r"C:\Program Files\Microsoft",
            r"C:\Program Files\BellSoft",
            r"C:\Program Files\Zulu",
            r"C:\Program Files (x86)\Java",
        ]
    } else if cfg!(target_os = "macos") {
        vec![
            "/Library/Java/JavaVirtualMachines",
            "/usr/local/opt/openjdk/bin",
        ]
    } else {
        vec!["/usr/lib/jvm", "/usr/local/lib/jvm"]
    };

    // 1. Scan candidate base dirs
    for base in candidates_dirs {
        if let Ok(entries) = std::fs::read_dir(base) {
            for entry in entries.flatten() {
                let bin = if cfg!(target_os = "windows") {
                    entry.path().join("bin").join("java.exe")
                } else {
                    entry.path().join("bin").join("java")
                };

                let bin_str = bin.to_string_lossy().to_string();
                if bin.is_file() && seen.insert(bin_str.to_lowercase()) {
                    if let Some(inst) = probe_java_binary(&bin_str) {
                        list.push(inst);
                    }
                }
            }
        }
    }

    // 2. JAVA_HOME and JDK_HOME
    for env_key in &["JAVA_HOME", "JDK_HOME"] {
        if let Ok(home) = std::env::var(env_key) {
            let bin = if cfg!(target_os = "windows") {
                Path::new(&home).join("bin").join("java.exe")
            } else {
                Path::new(&home).join("bin").join("java")
            };
            let bin_str = bin.to_string_lossy().to_string();
            if bin.is_file() && seen.insert(bin_str.to_lowercase()) {
                if let Some(inst) = probe_java_binary(&bin_str) {
                    list.push(inst);
                }
            }
        }
    }

    // 3. PATH java
    if let Ok(path_var) = std::env::var("PATH") {
        let sep = if cfg!(target_os = "windows") {
            ';'
        } else {
            ':'
        };
        for part in path_var.split(sep) {
            if part.is_empty() || !Path::new(part).is_absolute() {
                continue;
            }
            let bin = if cfg!(target_os = "windows") {
                Path::new(part).join("bin").join("java.exe")
            } else {
                Path::new(part).join("bin").join("java")
            };
            let bin_str = bin.to_string_lossy().to_string();
            if bin.is_file() && seen.insert(bin_str.to_lowercase()) {
                if let Some(inst) = probe_java_binary(&bin_str) {
                    list.push(inst);
                }
            }
            // Direct binary path in PATH
            let direct = if cfg!(target_os = "windows") {
                Path::new(part).join("java.exe")
            } else {
                Path::new(part).join("java")
            };
            let direct_str = direct.to_string_lossy().to_string();
            if direct.is_file() && seen.insert(direct_str.to_lowercase()) {
                if let Some(inst) = probe_java_binary(&direct_str) {
                    list.push(inst);
                }
            }
        }
    }

    // 4. Fallback "java" command (POSIX only; Windows already checked absolute PATH entries above
    // and avoids running a stray java.exe from the launcher's current directory).
    #[cfg(not(windows))]
    if list.is_empty() {
        let mut cmd = std::process::Command::new("java");
        cmd.arg("-version");
        if let Ok(output) = cmd.output() {
            if !output.status.success() {
                return list;
            }
            let text = format!(
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            if let Some(major) = parse_major_from_str(&text) {
                list.push(JavaInstallation {
                    path: "java".to_string(),
                    major,
                });
            }
        }
    }

    list
}

pub fn mc_version_to_java_major(version_id: &str) -> u32 {
    let clean = version_id.trim();
    if clean.starts_with("26.") {
        return 25;
    }

    // Handle snapshots e.g. "24w14a", "25w01a"
    if clean.len() >= 5
        && clean.chars().take(2).all(|c| c.is_ascii_digit())
        && clean.chars().nth(2) == Some('w')
    {
        if let Ok(year) = clean[..2].parse::<u32>() {
            if year >= 24 {
                return 21;
            } else if year >= 21 {
                return 17;
            } else {
                return 8;
            }
        }
    }

    // Handle semantic versioning "1.X.Y"
    if clean.starts_with("1.") {
        let parts: Vec<&str> = clean[2..].split('.').collect();
        if let Ok(minor) = parts[0].parse::<u32>() {
            if minor >= 21 {
                return 21;
            } else if minor == 20 {
                let patch = parts
                    .get(1)
                    .and_then(|p| p.parse::<u32>().ok())
                    .unwrap_or(0);
                if patch >= 5 {
                    return 21;
                } else {
                    return 17;
                }
            } else if minor >= 17 {
                return 17;
            } else {
                return 8;
            }
        }
    }

    // Fallback based on starts_with
    if clean.starts_with("1.20.5") || clean.starts_with("1.20.6") || clean.starts_with("1.21") {
        21
    } else if clean.starts_with("1.17")
        || clean.starts_with("1.18")
        || clean.starts_with("1.19")
        || clean.starts_with("1.20")
    {
        17
    } else {
        8
    }
}

fn trusted_runtime_url(raw: &str) -> bool {
    reqwest::Url::parse(raw).ok().is_some_and(|url| {
        url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && url.port().is_none_or(|port| port == 443)
            && matches!(
                url.host_str(),
                Some("piston-meta.mojang.com" | "piston-data.mojang.com")
            )
    })
}

fn runtime_platform() -> Result<&'static str, LauncherError> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Ok("windows-x64"),
        ("windows", "x86") => Ok("windows-x86"),
        ("windows", "aarch64") => Ok("windows-arm64"),
        ("linux", "x86_64") => Ok("linux"),
        ("linux", "x86") => Ok("linux-i386"),
        ("linux", "aarch64") => Ok("linux-arm64"),
        ("macos", "x86_64") => Ok("mac-os"),
        ("macos", "aarch64") => Ok("mac-os-arm64"),
        (os, arch) => Err(LauncherError::JavaNotFound(format!(
            "Автоматическая установка Java пока не поддерживает {os}/{arch}"
        ))),
    }
}

fn safe_runtime_path(root: &Path, relative: &str) -> Result<PathBuf, LauncherError> {
    if relative.is_empty()
        || relative.len() > 4096
        || relative.contains('\\')
        || relative.chars().any(char::is_control)
    {
        return Err(LauncherError::Download(
            "Java runtime manifest contains an invalid path".to_string(),
        ));
    }
    let relative_path = Path::new(relative);
    if relative_path.is_absolute()
        || !relative_path
            .components()
            .all(|component| matches!(component, std::path::Component::Normal(_)))
    {
        return Err(LauncherError::Download(
            "Java runtime manifest contains an unsafe path".to_string(),
        ));
    }
    Ok(root.join(relative_path))
}

fn set_runtime_permissions(path: &Path, executable: bool) -> Result<(), LauncherError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(if executable {
            0o755
        } else {
            0o644
        }))?;
    }
    #[cfg(not(unix))]
    let _ = (path, executable);
    Ok(())
}

#[cfg(unix)]
fn runtime_link_target(root: &Path, relative: &str, target: &str) -> Result<PathBuf, LauncherError> {
    use std::path::Component;
    let link = safe_runtime_path(root, relative)?;
    if target.is_empty() || target.len() > 4096 || target.contains('\\')
        || target.chars().any(char::is_control) || Path::new(target).is_absolute()
    {
        return Err(LauncherError::Download("Unsafe Java runtime link target".into()));
    }
    let mut normalized = link.parent().unwrap().strip_prefix(root).unwrap().to_path_buf();
    for component in Path::new(target).components() {
        match component {
            Component::Normal(name) => normalized.push(name),
            Component::CurDir => {},
            Component::ParentDir if normalized.pop() => {},
            _ => return Err(LauncherError::Download("Java runtime link escapes its directory".into())),
        }
    }
    Ok(root.join(normalized))
}

fn create_runtime_links(root: &Path, links: &[(String, String)]) -> Result<(), LauncherError> {
    #[cfg(unix)]
    {
        let canonical_root = root.canonicalize()?;
        let mut remaining: Vec<_> = links.iter().map(|(path, target)| (path, target)).collect();
        // Files and directories are complete before any links are created.
        // Resolve link chains in order; dangling links and cycles fail the staging download.
        while !remaining.is_empty() {
            let before = remaining.len();
            let mut next = Vec::new();
            for (relative, target) in remaining {
                let link = safe_runtime_path(root, relative)?;
                let destination = runtime_link_target(root, relative, target)?;
                let canonical_target = match destination.canonicalize() {
                    Ok(path) => path,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        next.push((relative, target));
                        continue;
                    },
                    Err(error) => return Err(error.into()),
                };
                let canonical_parent = link.parent().unwrap().canonicalize()?;
                if !canonical_target.starts_with(&canonical_root)
                    || !canonical_parent.starts_with(&canonical_root)
                {
                    return Err(LauncherError::Download("Java runtime link escapes its directory".into()));
                }
                std::os::unix::fs::symlink(target, link)?;
            }
            if next.len() == before {
                return Err(LauncherError::Download("Java runtime contains dangling or cyclic links".into()));
            }
            remaining = next;
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = root;
        if links.is_empty() { Ok(()) } else {
            Err(LauncherError::Download("Java runtime contains an unsupported symbolic link".into()))
        }
    }
}

async fn fetch_runtime_bytes(
    client: &reqwest::Client,
    url: &str,
    limit: u64,
) -> Result<Vec<u8>, LauncherError> {
    if !trusted_runtime_url(url) {
        return Err(LauncherError::Download(
            "Java runtime URL is not trusted".to_string(),
        ));
    }
    let response = crate::version::transport::send(client, url).await?
        .error_for_status()?;
    if response
        .content_length()
        .is_some_and(|length| length > limit)
    {
        return Err(LauncherError::Download(
            "Java runtime metadata is too large".to_string(),
        ));
    }
    let mut bytes = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        if (bytes.len() as u64).saturating_add(chunk.len() as u64) > limit {
            return Err(LauncherError::Download(
                "Java runtime metadata exceeded its size limit".to_string(),
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn select_runtime_manifest(
    index: &serde_json::Value,
    platform: &str,
    required_major: u32,
) -> Option<(String, String)> {
    let mut candidates = Vec::new();
    for entries in index.get(platform)?.as_object()?.values() {
        for entry in entries.as_array()? {
            let version_name = entry.pointer("/version/name")?.as_str()?;
            if parse_major_from_str(version_name) != Some(required_major) {
                continue;
            }
            let url = entry.pointer("/manifest/url")?.as_str()?;
            let sha1 = entry.pointer("/manifest/sha1")?.as_str()?;
            if sha1.len() != 40 || !sha1.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                continue;
            }
            let released = entry
                .pointer("/version/released")
                .and_then(|value| value.as_str())
                .unwrap_or_default();
            candidates.push((
                released.to_string(),
                url.to_string(),
                sha1.to_ascii_lowercase(),
            ));
        }
    }
    candidates.sort_by(|left, right| left.0.cmp(&right.0));
    candidates.pop().map(|(_, url, sha1)| (url, sha1))
}

fn emit_runtime_progress(app: &tauri::AppHandle, downloaded: u64, total: u64, file: &str) {
    let percent = if total == 0 {
        0
    } else {
        ((downloaded.saturating_mul(100) / total).min(100)) as u32
    };
    let _ = app.emit(
        "java-runtime-progress",
        serde_json::json!({
            "downloaded": downloaded,
            "total": total,
            "percent": percent,
            "file": file
        }),
    );
}

async fn download_runtime_file(
    client: &reqwest::Client,
    app: &tauri::AppHandle,
    destination: &Path,
    url: &str,
    expected_sha1: &str,
    expected_size: u64,
    downloaded_total: &mut u64,
    runtime_total: u64,
    display_name: &str,
) -> Result<(), LauncherError> {
    if expected_size > MAX_RUNTIME_FILE_SIZE || !trusted_runtime_url(url) {
        return Err(LauncherError::Download(
            "Java runtime file failed validation".to_string(),
        ));
    }
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut output = std::fs::File::options()
        .write(true)
        .create_new(true)
        .open(destination)?;
    let response = crate::version::transport::send(client, url).await?
        .error_for_status()?;
    if response
        .content_length()
        .is_some_and(|length| length != expected_size || length > MAX_RUNTIME_FILE_SIZE)
    {
        return Err(LauncherError::Download(format!(
            "Java runtime file has an unexpected size: {display_name}"
        )));
    }

    let mut stream = response.bytes_stream();
    let mut file_size = 0u64;
    let mut hasher = Sha1::new();
    let mut next_progress = downloaded_total.saturating_add(512 * 1024);
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        file_size = file_size.saturating_add(chunk.len() as u64);
        if file_size > expected_size || file_size > MAX_RUNTIME_FILE_SIZE {
            return Err(LauncherError::Download(format!(
                "Java runtime file exceeded its size limit: {display_name}"
            )));
        }
        output.write_all(&chunk)?;
        hasher.update(&chunk);
        *downloaded_total = downloaded_total.saturating_add(chunk.len() as u64);
        if *downloaded_total >= next_progress {
            emit_runtime_progress(app, *downloaded_total, runtime_total, display_name);
            next_progress = downloaded_total.saturating_add(512 * 1024);
        }
    }
    output.sync_all()?;
    if file_size != expected_size || hex::encode(hasher.finalize()) != expected_sha1 {
        return Err(LauncherError::Download(format!(
            "Java runtime file failed integrity verification: {display_name}"
        )));
    }
    emit_runtime_progress(app, *downloaded_total, runtime_total, display_name);
    Ok(())
}

async fn install_portable_java(
    app: &tauri::AppHandle,
    game_dir: &Path,
    required_major: u32,
) -> Result<String, LauncherError> {
    let java_root =
        crate::path_safety::child_directory(game_dir, &[".chilllauncher", "java"], true)?;
    let runtime_name = format!("java-{required_major}");
    let final_runtime = java_root.join(&runtime_name);
    let java_relative = if cfg!(target_os = "windows") {
        Path::new("bin").join("java.exe")
    } else {
        Path::new("bin").join("java")
    };
    let final_java = final_runtime.join(&java_relative);
    if probe_java_binary(&final_java.to_string_lossy())
        .is_some_and(|installation| installation.major == required_major)
    {
        return Ok(final_java.to_string_lossy().into_owned());
    }

    let client = reqwest::Client::builder()
        .user_agent("ChillLauncher/1.6.8")
        .connect_timeout(std::time::Duration::from_secs(20))
        .timeout(std::time::Duration::from_secs(300))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if trusted_runtime_url(attempt.url().as_str()) {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .build()?;

    emit_runtime_progress(app, 0, 0, "Получение списка файлов Java");
    let index_bytes =
        fetch_runtime_bytes(&client, RUNTIME_INDEX_URL, MAX_RUNTIME_INDEX_SIZE).await?;
    let index: serde_json::Value = serde_json::from_slice(&index_bytes)?;
    let (manifest_url, manifest_sha1) =
        select_runtime_manifest(&index, runtime_platform()?, required_major).ok_or_else(|| {
            LauncherError::JavaNotFound(format!(
                "Mojang не предоставляет Java {required_major} для этого компьютера"
            ))
        })?;
    let manifest_bytes =
        fetch_runtime_bytes(&client, &manifest_url, MAX_RUNTIME_MANIFEST_SIZE).await?;
    if hex::encode(Sha1::digest(&manifest_bytes)) != manifest_sha1 {
        return Err(LauncherError::Download(
            "Java runtime manifest failed integrity verification".to_string(),
        ));
    }
    let manifest: serde_json::Value = serde_json::from_slice(&manifest_bytes)?;
    let files = manifest
        .get("files")
        .and_then(|value| value.as_object())
        .ok_or_else(|| LauncherError::Download("Java runtime manifest has no files".to_string()))?;
    if files.len() > MAX_RUNTIME_FILES {
        return Err(LauncherError::Download(
            "Java runtime contains too many files".to_string(),
        ));
    }

    let mut runtime_total = 0u64;
    for entry in files.values().filter(|entry| entry["type"] == "file") {
        let size = entry
            .pointer("/downloads/raw/size")
            .and_then(|value| value.as_u64())
            .ok_or_else(|| LauncherError::Download("Java runtime file has no size".to_string()))?;
        if size > MAX_RUNTIME_FILE_SIZE {
            return Err(LauncherError::Download(
                "Java runtime contains an oversized file".to_string(),
            ));
        }
        runtime_total = runtime_total
            .checked_add(size)
            .ok_or_else(|| LauncherError::Download("Java runtime size overflow".to_string()))?;
        if runtime_total > MAX_RUNTIME_TOTAL_SIZE {
            return Err(LauncherError::Download(
                "Java runtime exceeds the allowed size".to_string(),
            ));
        }
    }

    let staging_name = format!(".{runtime_name}-{}", uuid::Uuid::new_v4().simple());
    let staging = java_root.join(staging_name);
    std::fs::create_dir(&staging)?;
    let mut staging_guard = RuntimeDownloadGuard {
        path: staging.clone(),
        armed: true,
    };
    let mut downloaded_total = 0u64;
    let mut runtime_links = Vec::new();
    for (relative, entry) in files {
        let destination = safe_runtime_path(&staging, relative)?;
        match entry.get("type").and_then(|value| value.as_str()) {
            Some("directory") => std::fs::create_dir_all(&destination)?,
            Some("file") => {
                let raw = entry.pointer("/downloads/raw").ok_or_else(|| {
                    LauncherError::Download("Java runtime file has no download".to_string())
                })?;
                let url = raw
                    .get("url")
                    .and_then(|value| value.as_str())
                    .ok_or_else(|| {
                        LauncherError::Download("Java runtime file has no URL".to_string())
                    })?;
                let sha1 = raw
                    .get("sha1")
                    .and_then(|value| value.as_str())
                    .ok_or_else(|| {
                        LauncherError::Download("Java runtime file has no checksum".to_string())
                    })?;
                if sha1.len() != 40 || !sha1.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                    return Err(LauncherError::Download(
                        "Java runtime file has an invalid checksum".to_string(),
                    ));
                }
                let size = raw
                    .get("size")
                    .and_then(|value| value.as_u64())
                    .ok_or_else(|| {
                        LauncherError::Download("Java runtime file has no size".to_string())
                    })?;
                download_runtime_file(
                    &client,
                    app,
                    &destination,
                    url,
                    &sha1.to_ascii_lowercase(),
                    size,
                    &mut downloaded_total,
                    runtime_total,
                    relative,
                )
                .await?;
                set_runtime_permissions(&destination, entry["executable"].as_bool().unwrap_or(false))?;
            }
            Some("link") => {
                let target = entry["target"].as_str().ok_or_else(|| {
                    LauncherError::Download("Java runtime link has no target".into())
                })?;
                runtime_links.push((relative.clone(), target.to_string()));
            }
            _ => {
                return Err(LauncherError::Download(
                    "Java runtime contains an unknown entry type".to_string(),
                ));
            }
        }
    }

    create_runtime_links(&staging, &runtime_links)?;
    let staged_java = staging.join(&java_relative);
    if probe_java_binary(&staged_java.to_string_lossy())
        .is_none_or(|installation| installation.major != required_major)
    {
        return Err(LauncherError::JavaNotFound(
            "Скачанная Java не прошла проверку запуска".to_string(),
        ));
    }
    match std::fs::symlink_metadata(&final_runtime) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || !metadata.file_type().is_dir() {
                return Err(LauncherError::Storage(
                    "Portable Java directory is not a regular directory".to_string(),
                ));
            }
            std::fs::remove_dir_all(&final_runtime)?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    std::fs::rename(&staging, &final_runtime)?;
    staging_guard.armed = false;
    emit_runtime_progress(app, runtime_total, runtime_total, "Java готова");
    Ok(final_java.to_string_lossy().into_owned())
}

pub async fn find_or_install_java(
    app: &tauri::AppHandle,
    game_dir: &Path,
    required_major: u32,
) -> Result<String, LauncherError> {
    let portable_java = game_dir
        .join(".chilllauncher")
        .join("java")
        .join(format!("java-{required_major}"))
        .join("bin")
        .join(if cfg!(target_os = "windows") {
            "java.exe"
        } else {
            "java"
        });
    if probe_java_binary(&portable_java.to_string_lossy())
        .is_some_and(|installation| installation.major == required_major)
    {
        return Ok(portable_java.to_string_lossy().into_owned());
    }
    if let Ok(system_java) = find_java_for_version(Some(required_major)) {
        return Ok(system_java);
    }
    install_portable_java(app, game_dir, required_major).await
}

/// An installer only needs a JVM capable of running its own class files. It
/// does not need the exact runtime required by the Minecraft version being
/// installed. Reuse a portable or system JVM before downloading another one.
pub fn find_existing_java_for_tool(
    game_dir: &Path,
    minimum_major: u32,
    preferred_major: u32,
) -> Option<String> {
    let mut installations = Vec::new();
    let java_root = game_dir.join(".chilllauncher").join("java");
    if let Ok(entries) = std::fs::read_dir(java_root) {
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if !file_type.is_dir() || file_type.is_symlink() {
                continue;
            }
            let name = entry.file_name();
            if !name.to_string_lossy().starts_with("java-") {
                continue;
            }
            let java = entry
                .path()
                .join("bin")
                .join(if cfg!(target_os = "windows") {
                    "java.exe"
                } else {
                    "java"
                });
            if let Some(installation) = probe_java_binary(&java.to_string_lossy()) {
                installations.push(installation);
            }
        }
    }
    installations.extend(collect_java_installations());
    select_java_for_tool(&installations, minimum_major, preferred_major)
        .map(|installation| installation.path.clone())
}

fn select_java_for_tool(
    installations: &[JavaInstallation],
    minimum_major: u32,
    preferred_major: u32,
) -> Option<&JavaInstallation> {
    installations
        .iter()
        .filter(|installation| installation.major >= minimum_major)
        .min_by_key(|installation| {
            if installation.major == preferred_major {
                (0, 0)
            } else if installation.major < preferred_major {
                (1, preferred_major - installation.major)
            } else {
                (2, installation.major - preferred_major)
            }
        })
}

pub fn find_or_detect_java() -> Result<String, LauncherError> {
    find_java_for_version(None)
}

fn select_java_installation(
    installations: &[JavaInstallation],
    required_major: u32,
) -> Option<&JavaInstallation> {
    if let Some(exact) = installations
        .iter()
        .find(|installation| installation.major == required_major)
    {
        return Some(exact);
    }

    // Legacy Minecraft and LaunchWrapper depend on Java 8 behavior. A newer
    // JVM can start the bootstrap but fail before the game opens, so let
    // find_or_install_java obtain the official Java 8 runtime instead.
    if required_major <= 8 {
        return None;
    }

    // Mojang targets Java 21 for current releases. Java 22 can execute the same
    // bytecode, while Java 23+ regularly breaks Forge/NeoForge bootstrap code.
    if required_major == 21 {
        return installations
            .iter()
            .filter(|installation| (21..=22).contains(&installation.major))
            .min_by_key(|installation| installation.major);
    }

    // Java 17 and future runtime generations must match exactly. In particular,
    // choosing Java 8 for a Java 17 profile fails before Minecraft opens a window.
    None
}

pub fn find_java_for_version(required_major: Option<u32>) -> Result<String, LauncherError> {
    let installations = collect_java_installations();
    if installations.is_empty() {
        return Err(LauncherError::JavaNotFound(
            "Java не найдена. Установите Java 21 LTS или дождитесь автоматической подготовки среды запуска.".to_string(),
        ));
    }

    let req = required_major.unwrap_or(21);
    if let Some(selected) = select_java_installation(&installations, req) {
        return Ok(selected.path.clone());
    }

    let mut installed_versions: Vec<u32> = installations
        .iter()
        .map(|installation| installation.major)
        .collect();
    installed_versions.sort_unstable();
    installed_versions.dedup();
    let installed_versions = installed_versions
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(", ");

    Err(LauncherError::JavaNotFound(format!(
        "Для этой версии Minecraft нужна Java {req}. Найдены несовместимые версии: {installed_versions}."
    )))
}

/// Prefer the GUI Java launcher for the actual game on Windows. Runtime probes
/// and Forge installers continue to use java.exe so their diagnostics remain
/// available.
pub fn game_java_binary(java: &str) -> String {
    #[cfg(target_os = "windows")]
    {
        let path = Path::new(java);
        if path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("java.exe"))
        {
            let javaw = path.with_file_name("javaw.exe");
            if std::fs::symlink_metadata(&javaw).is_ok_and(|metadata| {
                metadata.file_type().is_file() && !metadata.file_type().is_symlink()
            }) {
                return javaw.to_string_lossy().into_owned();
            }
        }
    }

    java.to_string()
}

/// Ask Windows to use the high-performance GPU for the selected JVM. This is a
/// best-effort per-user preference and never blocks a launch if the registry is
/// unavailable.
pub fn prefer_high_performance_gpu(java: &str) {
    #[cfg(target_os = "windows")]
    {
        use winreg::enums::HKEY_CURRENT_USER;
        use winreg::RegKey;

        let java_path = Path::new(java);
        if !java_path.is_absolute() || !java_path.is_file() {
            return;
        }
        let resolved = std::fs::canonicalize(java_path).unwrap_or_else(|_| java_path.to_path_buf());
        let raw = resolved.to_string_lossy();
        let registry_path = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
        if let Ok((key, _)) = RegKey::predef(HKEY_CURRENT_USER)
            .create_subkey(r"Software\Microsoft\DirectX\UserGpuPreferences")
        {
            let _ = key.set_value(registry_path, &"GpuPreference=2;");
        }
    }

    #[cfg(not(target_os = "windows"))]
    let _ = java;
}

/// Get total system RAM in MB using platform-specific methods.
pub fn get_system_ram_mb() -> u64 {
    #[cfg(target_os = "linux")]
    if let Ok(meminfo) = std::fs::read_to_string("/proc/meminfo") {
        if let Some(total) = linux_memory_mb(&meminfo) {
            return total;
        }
    }
    #[cfg(target_os = "windows")]
    {
        use std::mem;

        #[allow(non_camel_case_types)]
        #[repr(C)]
        struct MEMORYSTATUSEX {
            dw_length: u32,
            dw_memory_load: u32,
            ull_total_phys: u64,
            ull_avail_phys: u64,
            ull_total_page_file: u64,
            ull_avail_page_file: u64,
            ull_total_virtual: u64,
            ull_avail_virtual: u64,
            ull_avail_extended_virtual: u64,
        }

        extern "system" {
            fn GlobalMemoryStatusEx(lp_buffer: *mut MEMORYSTATUSEX) -> i32;
        }

        let mut status: MEMORYSTATUSEX = unsafe { mem::zeroed() };
        status.dw_length = mem::size_of::<MEMORYSTATUSEX>() as u32;
        let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
        if ok != 0 {
            return status.ull_total_phys / 1024 / 1024;
        }
    }

    // Fallback: 8 GB
    8192
}

#[cfg(any(target_os = "linux", test))]
fn linux_memory_mb(meminfo: &str) -> Option<u64> {
    let line = meminfo.lines().find(|line| line.starts_with("MemTotal:"))?;
    let mut fields = line.split_whitespace();
    fields.next()?;
    let kb = fields.next()?.parse::<u64>().ok()?;
    if fields.next()? != "kB" || kb < 1024 { return None; }
    Some(kb / 1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_major_from_str() {
        assert_eq!(
            parse_major_from_str("openjdk version \"21.0.2\" 2024-01-16"),
            Some(21)
        );
        assert_eq!(parse_major_from_str("java version \"1.8.0_381\""), Some(8));
        assert_eq!(parse_major_from_str("jdk-17.0.9"), Some(17));
        assert_eq!(parse_major_from_str("jre-8u391"), Some(8));
        assert_eq!(parse_major_from_str("invalid"), None);
    }

    #[test]
    fn test_mc_version_to_java_major() {
        assert_eq!(mc_version_to_java_major("1.7.10"), 8);
        assert_eq!(mc_version_to_java_major("1.12.2"), 8);
        assert_eq!(mc_version_to_java_major("1.16.5"), 8);
        assert_eq!(mc_version_to_java_major("1.17.1"), 17);
        assert_eq!(mc_version_to_java_major("1.20.1"), 17);
        assert_eq!(mc_version_to_java_major("1.20.4"), 17);
        assert_eq!(mc_version_to_java_major("1.20.5"), 21);
        assert_eq!(mc_version_to_java_major("1.21.1"), 21);
        assert_eq!(mc_version_to_java_major("1.22.0"), 21);
        assert_eq!(mc_version_to_java_major("24w14a"), 21);
        assert_eq!(mc_version_to_java_major("23w40a"), 17);
        assert_eq!(mc_version_to_java_major("20w45a"), 8);
    }

    fn java(path: &str, major: u32) -> JavaInstallation {
        JavaInstallation {
            path: path.to_string(),
            major,
        }
    }

    #[test]
    fn java_17_never_falls_back_to_java_8() {
        let installations = vec![java("java8", 8), java("java21", 21)];
        assert!(select_java_installation(&installations, 17).is_none());
    }

    #[test]
    fn legacy_minecraft_requires_java_8() {
        let installations = vec![java("java17", 17), java("java21", 21)];
        assert!(select_java_installation(&installations, 8).is_none());
        let installations = vec![java("java17", 17), java("java8", 8)];
        assert_eq!(
            select_java_installation(&installations, 8).map(|item| item.path.as_str()),
            Some("java8")
        );
    }

    #[test]
    fn java_21_accepts_only_21_or_22() {
        let installations = vec![java("java8", 8), java("java17", 17), java("java22", 22)];
        assert_eq!(
            select_java_installation(&installations, 21).map(|item| item.path.as_str()),
            Some("java22")
        );
    }

    #[test]
    fn exact_java_version_has_priority() {
        let installations = vec![java("java22", 22), java("java21", 21)];
        assert_eq!(
            select_java_installation(&installations, 21).map(|item| item.path.as_str()),
            Some("java21")
        );
    }

    #[test]
    fn installer_reuses_a_compatible_java_instead_of_requiring_game_major() {
        let installations = vec![java("java17", 17), java("java21", 21), java("java26", 26)];
        assert_eq!(
            select_java_for_tool(&installations, 8, 25).map(|item| item.path.as_str()),
            Some("java21")
        );
        assert_eq!(
            select_java_for_tool(&installations, 25, 25).map(|item| item.path.as_str()),
            Some("java26")
        );
        assert!(select_java_for_tool(&installations, 27, 25).is_none());
    }

    #[test]
    fn selects_latest_official_runtime_for_exact_major() {
        let index = serde_json::json!({
            "windows-x64": {
                "legacy": [{
                    "manifest": { "url": "https://piston-meta.mojang.com/8.json", "sha1": "1111111111111111111111111111111111111111" },
                    "version": { "name": "8u51", "released": "2020-01-01T00:00:00Z" }
                }],
                "current": [
                    {
                        "manifest": { "url": "https://piston-meta.mojang.com/old.json", "sha1": "2222222222222222222222222222222222222222" },
                        "version": { "name": "21.0.1", "released": "2024-01-01T00:00:00Z" }
                    },
                    {
                        "manifest": { "url": "https://piston-meta.mojang.com/new.json", "sha1": "3333333333333333333333333333333333333333" },
                        "version": { "name": "21.0.7", "released": "2025-01-01T00:00:00Z" }
                    }
                ]
            }
        });
        assert_eq!(
            select_runtime_manifest(&index, "windows-x64", 21),
            Some((
                "https://piston-meta.mojang.com/new.json".to_string(),
                "3333333333333333333333333333333333333333".to_string()
            ))
        );
    }

    #[test]
    fn runtime_paths_cannot_escape_staging_directory() {
        let root = Path::new(r"C:\\runtime");
        assert!(safe_runtime_path(root, "bin/java.exe").is_ok());
        assert!(safe_runtime_path(root, "../outside.exe").is_err());
        assert!(safe_runtime_path(root, r"bin\\java.exe").is_err());
    }

    #[test]
    fn linux_memory_uses_total_ram_in_kibibytes() {
        assert_eq!(linux_memory_mb("MemTotal:       4194304 kB\nMemFree: 1024 kB"), Some(4096));
        assert_eq!(linux_memory_mb("MemTotal: nonsense kB"), None);
        assert_eq!(linux_memory_mb("MemTotal: 4194304 bytes"), None);
    }

    #[cfg(unix)]
    #[test]
    fn unix_runtime_permissions_and_safe_link_chains() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("chill-java-unix-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::create_dir(root.join("lib")).unwrap();
        let java = root.join("bin/java");
        std::fs::write(&java, "#!/bin/sh\nexit 0\n").unwrap();
        set_runtime_permissions(&java, true).unwrap();
        assert_eq!(std::fs::metadata(&java).unwrap().permissions().mode() & 0o777, 0o755);
        std::fs::write(root.join("lib/real.so"), "library").unwrap();
        create_runtime_links(&root, &[
            ("bin/library.so".into(), "../lib/alias.so".into()),
            ("lib/alias.so".into(), "real.so".into()),
        ]).unwrap();
        assert_eq!(std::fs::read(root.join("bin/library.so")).unwrap(), b"library");
        assert!(runtime_link_target(&root, "bin/escape", "../../outside").is_err());
        assert!(runtime_link_target(&root, "bin/escape", "/etc/passwd").is_err());
        assert!(create_runtime_links(&root, &[("bin/dangling".into(), "missing".into())]).is_err());
        assert!(create_runtime_links(&root, &[("bin/a".into(), "b".into()), ("bin/b".into(), "a".into())]).is_err());
        std::os::unix::fs::symlink("/etc/passwd", root.join("lib/outside")).unwrap();
        assert!(create_runtime_links(&root, &[("bin/outside".into(), "../lib/outside".into())]).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
}
