use crate::download::progress::{emit_progress, emit_status, DownloadProgress};
use crate::error::LauncherError;
use crate::version::fabric;
use crate::version::forge;
use crate::version::neoforge;
use futures::stream::{self, StreamExt};
use hex;
use sha1::{Digest, Sha1};
use std::io::{Read, Write};
/// Parallel file downloader with SHA1 verification and progress reporting.
use std::path::{Path, PathBuf};
use tauri::AppHandle;

const ASSETS_BASE: &str = "https://resources.download.minecraft.net";
const PARALLEL_DOWNLOADS: usize = 8;
const DOWNLOAD_ATTEMPTS: u32 = 4;

/// Network failures, server errors and corrupted transfers are worth another
/// try. Refused URLs, missing files and local disk errors are not.
pub(crate) fn is_transient(error: &LauncherError) -> bool {
    match error {
        LauncherError::Network(error) => match error.status() {
            Some(status) => status.is_server_error() || matches!(status.as_u16(), 408 | 425 | 429),
            None => !error.is_builder() && !error.is_redirect(),
        },
        LauncherError::Download(message) => {
            message.starts_with("GUST/WISP:")
                || message.starts_with("SHA1 mismatch")
                || ["HTTP 408", "HTTP 425", "HTTP 429", "HTTP 5"]
                    .iter()
                    .any(|prefix| message.starts_with(prefix))
        }
        _ => false,
    }
}

/// 1 s, 2 s, 4 s between attempts.
pub(crate) fn retry_delay(attempt: u32) -> std::time::Duration {
    std::time::Duration::from_secs(1 << (attempt - 1).min(3))
}
const MAX_METADATA_SIZE: u64 = 16 * 1024 * 1024;
const MAX_DOWNLOAD_SIZE: u64 = 2 * 1024 * 1024 * 1024;
const MAX_LOADER_INSTALLER_SIZE: u64 = 256 * 1024 * 1024;

static ACTIVE_INSTALLS: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> =
    std::sync::OnceLock::new();

pub(crate) struct VersionInstallGuard(String);

impl VersionInstallGuard {
    pub(crate) fn acquire(game_dir: &str, _version_id: &str) -> Result<Self, LauncherError> {
        let key = game_dir.to_string();
        let installs = ACTIVE_INSTALLS.get_or_init(Default::default);
        let mut active = installs.lock().map_err(|_| {
            LauncherError::Download("Version install state is unavailable".to_string())
        })?;
        if !active.insert(key.clone()) {
            return Err(LauncherError::Download(
                "Another Minecraft version is already being installed in this game directory"
                    .to_string(),
            ));
        }
        Ok(Self(key))
    }
}

impl Drop for VersionInstallGuard {
    fn drop(&mut self) {
        if let Some(installs) = ACTIVE_INSTALLS.get() {
            if let Ok(mut active) = installs.lock() {
                active.remove(&self.0);
            }
        }
    }
}

struct TemporaryDownload {
    path: PathBuf,
    armed: bool,
}

const TEMP_LAUNCHER_PROFILES: &str = r#"{
  "profiles": {
    "ChillLauncher": {
      "name": "ChillLauncher",
      "type": "custom",
      "lastVersionId": "latest-release"
    }
  },
  "selectedProfile": "ChillLauncher",
  "clientToken": "00000000-0000-0000-0000-000000000000",
  "authenticationDatabase": {}
}"#;

struct LauncherProfilesGuard {
    path: PathBuf,
    backup: Option<PathBuf>,
    active: bool,
}

impl LauncherProfilesGuard {
    fn prepare(game_dir: &str, unique: u128) -> Result<Self, LauncherError> {
        let path = Path::new(game_dir).join("launcher_profiles.json");
        let backup_path = Path::new(game_dir).join(format!(
            ".launcher_profiles.{}.{}.backup",
            std::process::id(),
            unique
        ));
        let backup = match std::fs::symlink_metadata(&path) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
                    return Err(LauncherError::Download(
                        "launcher_profiles.json is not a regular file".to_string(),
                    ));
                }
                std::fs::rename(&path, &backup_path)?;
                Some(backup_path)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };

        let mut guard = Self {
            path,
            backup,
            active: true,
        };
        let write_result = (|| -> Result<(), LauncherError> {
            let mut file = std::fs::File::options()
                .write(true)
                .create_new(true)
                .open(&guard.path)?;
            file.write_all(TEMP_LAUNCHER_PROFILES.as_bytes())?;
            file.sync_all()?;
            Ok(())
        })();
        if let Err(error) = write_result {
            if let Err(restore_error) = guard.restore() {
                return Err(LauncherError::Download(format!(
                    "{}; failed to restore launcher_profiles.json: {}",
                    error, restore_error
                )));
            }
            return Err(error);
        }
        Ok(guard)
    }

    fn restore(&mut self) -> Result<(), LauncherError> {
        if !self.active {
            return Ok(());
        }
        match std::fs::symlink_metadata(&self.path) {
            Ok(metadata) => {
                if metadata.file_type().is_dir() && !metadata.file_type().is_symlink() {
                    return Err(LauncherError::Download(
                        "Installer replaced launcher_profiles.json with a directory".to_string(),
                    ));
                }
                std::fs::remove_file(&self.path)?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        if let Some(backup) = &self.backup {
            let metadata = std::fs::symlink_metadata(backup)?;
            if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
                return Err(LauncherError::Download(
                    "launcher_profiles.json backup is not a regular file".to_string(),
                ));
            }
            std::fs::rename(backup, &self.path)?;
        }
        self.active = false;
        Ok(())
    }
}

impl Drop for LauncherProfilesGuard {
    fn drop(&mut self) {
        if self.active {
            let _ = self.restore();
        }
    }
}

impl Drop for TemporaryDownload {
    fn drop(&mut self) {
        if self.armed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

pub struct Downloader;

impl Downloader {
    pub(crate) fn is_installing() -> bool {
        ACTIVE_INSTALLS.get().is_some_and(|installs| installs.lock().map_or(true, |active| !active.is_empty()))
    }
    fn read_process_output_tail<R: Read>(
        mut reader: R,
        maximum: usize,
    ) -> std::io::Result<Vec<u8>> {
        let mut tail = std::collections::VecDeque::<u8>::with_capacity(maximum);
        let mut buffer = [0u8; 16 * 1024];
        let mut truncated = false;
        loop {
            let read = reader.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            tail.extend(buffer[..read].iter().copied());
            if tail.len() > maximum {
                let overflow = tail.len() - maximum;
                tail.drain(..overflow);
                truncated = true;
            }
        }
        let mut output = Vec::with_capacity(tail.len() + 32);
        if truncated {
            output.extend_from_slice(b"[earlier output truncated]\n");
        }
        output.extend(tail);
        Ok(output)
    }

    fn run_installer_bounded(
        command: &mut std::process::Command,
        label: &str,
    ) -> Result<(std::process::ExitStatus, Vec<u8>, Vec<u8>), LauncherError> {
        command
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let mut child = command.spawn().map_err(|error| {
            LauncherError::Launch(format!("Failed to run {} installer: {}", label, error))
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            LauncherError::Launch(format!("Failed to capture {} installer output", label))
        })?;
        let stderr = child.stderr.take().ok_or_else(|| {
            LauncherError::Launch(format!("Failed to capture {} installer errors", label))
        })?;
        const MAX_INSTALLER_STREAM_LOG: usize = 8 * 1024 * 1024;
        let stdout_reader = std::thread::spawn(move || {
            Self::read_process_output_tail(stdout, MAX_INSTALLER_STREAM_LOG)
        });
        let stderr_reader = std::thread::spawn(move || {
            Self::read_process_output_tail(stderr, MAX_INSTALLER_STREAM_LOG)
        });
        let status_result = child.wait();
        let stdout = stdout_reader
            .join()
            .map_err(|_| LauncherError::Launch(format!("{} stdout reader panicked", label)))??;
        let stderr = stderr_reader
            .join()
            .map_err(|_| LauncherError::Launch(format!("{} stderr reader panicked", label)))??;
        let status = status_result.map_err(|error| {
            LauncherError::Launch(format!("Failed to wait for {} installer: {}", label, error))
        })?;
        Ok((status, stdout, stderr))
    }

    fn patched_artifact_fingerprint(path: &Path) -> Result<Option<String>, LauncherError> {
        let metadata = match std::fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
            return Err(LauncherError::Download(format!(
                "Patched artifact is not a regular file: {}",
                path.display()
            )));
        }
        if metadata.len() <= 4_096 {
            return Ok(None);
        }
        if metadata.len() > 512 * 1024 * 1024 {
            return Err(LauncherError::Download(format!(
                "Patched artifact is unexpectedly large: {}",
                path.display()
            )));
        }

        let file = std::fs::File::open(path)?;
        let archive = match zip::ZipArchive::new(file) {
            Ok(archive) => archive,
            Err(_) => return Ok(None),
        };
        if archive.is_empty()
            || archive.len() > 100_000
            || !archive.file_names().any(|name| name.ends_with(".class"))
        {
            return Ok(None);
        }
        drop(archive);

        let mut file = std::fs::File::open(path)?;
        let mut digest = sha2::Sha256::new();
        let mut buffer = [0u8; 64 * 1024];
        loop {
            let read = file.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            digest.update(&buffer[..read]);
        }
        Ok(Some(hex::encode(digest.finalize())))
    }

    fn sha1_file(path: &Path) -> Result<(String, u64), LauncherError> {
        let metadata = std::fs::symlink_metadata(path)?;
        if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
            return Err(LauncherError::Download(format!(
                "Refusing to read non-regular download target: {}",
                path.display()
            )));
        }
        let mut file = std::fs::File::open(path)?;
        let mut digest = Sha1::new();
        let mut buffer = [0u8; 64 * 1024];
        loop {
            let read = file.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            digest.update(&buffer[..read]);
        }
        Ok((hex::encode(digest.finalize()), metadata.len()))
    }

    pub(crate) fn write_atomic(path: &Path, contents: &[u8]) -> Result<(), LauncherError> {
        let parent = path
            .parent()
            .ok_or_else(|| LauncherError::Download("Invalid output path".to_string()))?;
        std::fs::create_dir_all(parent)?;
        let parent_metadata = std::fs::symlink_metadata(parent)?;
        if parent_metadata.file_type().is_symlink() || !parent_metadata.is_dir() {
            return Err(LauncherError::Download(format!(
                "Refusing to write through non-regular directory: {}",
                parent.display()
            )));
        }
        let unique = uuid::Uuid::new_v4().simple().to_string();
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| LauncherError::Download("Invalid output filename".to_string()))?;
        let temp_path = parent.join(format!(".{}.{}.tmp", file_name, unique));
        let backup_path = parent.join(format!(".{}.{}.backup", file_name, unique));
        let mut cleanup = TemporaryDownload {
            path: temp_path.clone(),
            armed: true,
        };
        let mut file = std::fs::File::options()
            .write(true)
            .create_new(true)
            .open(&temp_path)?;
        file.write_all(contents)?;
        file.sync_all()?;
        drop(file);

        let had_existing = match std::fs::symlink_metadata(path) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
                    return Err(LauncherError::Download(format!(
                        "Refusing to replace non-regular file: {}",
                        path.display()
                    )));
                }
                std::fs::rename(path, &backup_path)?;
                true
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => return Err(error.into()),
        };
        if let Err(error) = std::fs::rename(&temp_path, path) {
            let restore_error = if had_existing {
                std::fs::rename(&backup_path, path).err()
            } else {
                None
            };
            return Err(LauncherError::Download(format!(
                "Failed to replace {}: {error}; restore failed: {}",
                path.display(),
                restore_error
                    .map(|value| value.to_string())
                    .unwrap_or_default()
            )));
        }
        cleanup.armed = false;
        if had_existing {
            if let Err(error) = std::fs::remove_file(&backup_path) {
                let cleanup_error = std::fs::remove_file(path).err();
                let restore_error = std::fs::rename(&backup_path, path).err();
                return Err(LauncherError::Download(format!(
                    "Failed to remove backup for {}: {error}; cleanup failed: {}; restore failed: {}",
                    path.display(),
                    cleanup_error
                        .map(|value| value.to_string())
                        .unwrap_or_default(),
                    restore_error
                        .map(|value| value.to_string())
                        .unwrap_or_default()
                )));
            }
        }
        Ok(())
    }

    async fn response_bytes_bounded(
        response: reqwest::Response,
        limit: u64,
        description: &str,
    ) -> Result<Vec<u8>, LauncherError> {
        let status = response.status();
        if !status.is_success() {
            return Err(LauncherError::Download(format!(
                "Failed to download {} (HTTP {})",
                description, status
            )));
        }
        if response
            .content_length()
            .is_some_and(|length| length > limit)
        {
            return Err(LauncherError::Download(format!(
                "{} is too large",
                description
            )));
        }
        let mut result = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk?;
            let next_size = (result.len() as u64)
                .checked_add(chunk.len() as u64)
                .ok_or_else(|| LauncherError::Download(format!("{} size overflow", description)))?;
            if next_size > limit {
                return Err(LauncherError::Download(format!(
                    "{} is too large",
                    description
                )));
            }
            result.extend_from_slice(&chunk);
        }
        Ok(result)
    }

    fn read_zip_json<R: std::io::Read + std::io::Seek>(
        archive: &mut zip::ZipArchive<R>,
        name: &str,
        description: &str,
    ) -> Result<serde_json::Value, LauncherError> {
        use std::io::Read;
        let entry = archive.by_name(name).map_err(|e| {
            LauncherError::Download(format!("{} not in {}: {}", name, description, e))
        })?;
        if entry.size() > MAX_METADATA_SIZE {
            return Err(LauncherError::Download(format!(
                "{} in {} is too large",
                name, description
            )));
        }
        let mut content = String::new();
        entry
            .take(MAX_METADATA_SIZE + 1)
            .read_to_string(&mut content)?;
        if content.len() as u64 > MAX_METADATA_SIZE {
            return Err(LauncherError::Download(format!(
                "{} in {} is too large",
                name, description
            )));
        }
        Ok(serde_json::from_str(&content)?)
    }

    /// Downloads all required files for a Minecraft version:
    /// client.jar, libraries, native libraries, and assets.
    pub async fn download_version(
        app: AppHandle,
        version_id: &str,
        version_url: &str,
        game_dir: &str,
        fabric_loader: Option<&str>,
        forge_version: Option<&str>,
        neoforge_version: Option<&str>,
    ) -> Result<(), LauncherError> {
        let canonical_game_dir = crate::path_safety::game_directory(game_dir, true)?;
        let game_dir_storage = canonical_game_dir.to_string_lossy().into_owned();
        let game_dir = game_dir_storage.as_str();
        crate::version::installed::validate_version_id(version_id)
            .map_err(|e| LauncherError::Download(format!("Invalid version ID: {}", e)))?;
        crate::version::validate_version_component(version_id, "Minecraft version", 64)?;
        if [
            fabric_loader.is_some(),
            forge_version.is_some(),
            neoforge_version.is_some(),
        ]
        .into_iter()
        .filter(|enabled| *enabled)
        .count()
            > 1
        {
            return Err(LauncherError::Download(
                "Only one mod loader can be installed at a time".to_string(),
            ));
        }
        if let Some(value) = fabric_loader {
            crate::version::validate_version_component(value, "Fabric loader version", 128)?;
        }
        if let Some(value) = forge_version {
            crate::version::validate_version_component(value, "Forge version", 128)?;
        }
        if let Some(value) = neoforge_version {
            crate::version::validate_version_component(value, "NeoForge version", 128)?;
        }
        let _install_guard = VersionInstallGuard::acquire(game_dir, version_id)?;

        emit_status(&app, "Fetching version metadata...");
        Self::validate_version_metadata_url(version_url)?;
        let client = reqwest::Client::builder()
            .user_agent("ChillLauncher/1.6.8")
            .connect_timeout(std::time::Duration::from_secs(15))
            .timeout(std::time::Duration::from_secs(300))
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                if Self::is_trusted_download_url(attempt.url().as_str()) {
                    attempt.follow()
                } else {
                    attempt.stop()
                }
            }))
            .build()?;

        // 1. Fetch version JSON
        let base_meta = Self::fetch_json_limited(&client, version_url, MAX_METADATA_SIZE).await?;
        if base_meta.get("id").and_then(|id| id.as_str()) != Some(version_id) {
            return Err(LauncherError::Download(
                "Version metadata ID does not match the requested version".to_string(),
            ));
        }

        let version_dir = format!("{}/versions/{}", game_dir, version_id);
        std::fs::create_dir_all(&version_dir)?;

        // 2. Collect all files to download
        let mut files: Vec<(String, String, Option<String>)> = Vec::new(); // (url, local_path, expected_sha1)

        // 2a. Client JAR
        if let Some(client_url) = base_meta["downloads"]["client"]["url"].as_str() {
            let sha1 = base_meta["downloads"]["client"]["sha1"]
                .as_str()
                .map(|s| s.to_string());
            files.push((
                client_url.to_string(),
                format!("{}/{}.jar", version_dir, version_id),
                sha1,
            ));
        }

        // Mojang ships hardened Log4j configurations for legacy versions.
        // They must be downloaded and passed to the JVM or old clients remain
        // vulnerable to malicious chat/server messages.
        if let Some(log_file) = base_meta["logging"]["client"]["file"].as_object() {
            if let (Some(id), Some(url)) = (
                log_file.get("id").and_then(|value| value.as_str()),
                log_file.get("url").and_then(|value| value.as_str()),
            ) {
                if !Self::is_safe_file_name(id) {
                    return Err(LauncherError::Download(
                        "Invalid logging configuration filename".to_string(),
                    ));
                }
                let sha1 = log_file
                    .get("sha1")
                    .and_then(|value| value.as_str())
                    .map(str::to_string);
                files.push((
                    url.to_string(),
                    format!("{}/assets/log_configs/{}", game_dir, id),
                    sha1,
                ));
            }
        }

        // 2b. Libraries
        if let Some(libs) = base_meta["libraries"].as_array() {
            let libs_dir = format!("{}/libraries", game_dir);
            for lib in libs {
                // Check OS rules
                if !Self::check_rules(lib) {
                    continue;
                }

                // Main artifact
                if let Some(artifact) = lib["downloads"]["artifact"].as_object() {
                    if let (Some(url), Some(path)) = (
                        artifact.get("url").and_then(|u| u.as_str()),
                        artifact.get("path").and_then(|p| p.as_str()),
                    ) {
                        if !url.is_empty() {
                            // Path traversal prevention: reject paths with ".." components
                            if !Self::is_safe_library_path(path) {
                                return Err(LauncherError::Download(
                                    "Unsafe library path in version metadata".to_string(),
                                ));
                            }
                            let sha1 = artifact
                                .get("sha1")
                                .and_then(|s| s.as_str())
                                .map(|s| s.to_string());
                            let local = format!("{}/{}", libs_dir, path);
                            files.push((url.to_string(), local, sha1));
                        }
                    }
                }

                if let Some(classifiers) = lib
                    .get("downloads")
                    .and_then(|d| d.get("classifiers"))
                    .and_then(|c| c.as_object())
                {
                    if let Some(key) = Self::native_classifier_key(lib, classifiers) {
                        if let Some(native) = classifiers.get(&key).and_then(|n| n.as_object()) {
                            if let (Some(url), Some(path)) = (
                                native.get("url").and_then(|u| u.as_str()),
                                native.get("path").and_then(|p| p.as_str()),
                            ) {
                                if !url.is_empty() {
                                    // Path traversal prevention: reject paths with ".." components
                                    if !Self::is_safe_library_path(path) {
                                        return Err(LauncherError::Download(
                                            "Unsafe native path in version metadata".to_string(),
                                        ));
                                    }
                                    let sha1 = native
                                        .get("sha1")
                                        .and_then(|s| s.as_str())
                                        .map(|s| s.to_string());
                                    let local = format!("{}/{}", libs_dir, path);
                                    files.push((url.to_string(), local, sha1));
                                }
                            }
                        }
                    }
                }
            }
        }

        // 2c. If Fabric loader requested, fetch Fabric profile and add its libs
        // Loader metadata is merged into its own profile. Keep Mojang's base
        // profile immutable: overwriting <version>.json with a loader profile
        // makes a later Vanilla launch silently start Forge/NeoForge instead.
        let mut meta = base_meta.clone();
        if let Some(loader_ver) = fabric_loader {
            emit_status(&app, "Fetching Fabric metadata...");
            let mc_ver = meta["id"].as_str().unwrap_or(version_id);
            let fabric_profile = fabric::fetch_fabric_profile(mc_ver, loader_ver).await?;
            let libs_dir = format!("{}/libraries", game_dir);

            if let Some(libs) = fabric_profile["libraries"].as_array() {
                // Add to files list for downloading
                for lib in libs {
                    if let (Some(url), Some(name)) = (lib["url"].as_str(), lib["name"].as_str()) {
                        let path = Self::maven_name_to_path(name).ok_or_else(|| {
                            LauncherError::Download("Invalid Fabric Maven coordinate".to_string())
                        })?;
                        let full_url = format!("{}{}", url, path);
                        let local = format!("{}/{}", libs_dir, path);
                        files.push((full_url, local, None));
                    }
                }
                // Merge libraries into meta
                if let Some(meta_libs) = meta["libraries"].as_array_mut() {
                    meta_libs.extend(libs.clone());
                }
            }

            // Merge mainClass
            if let Some(main_class) = fabric_profile["mainClass"].as_str() {
                meta["mainClass"] = serde_json::json!(main_class);
            }

            // Merge arguments
            if let Some(args) = fabric_profile["arguments"].as_object() {
                if let Some(meta_args) = meta["arguments"].as_object_mut() {
                    if let Some(game_args) = args.get("game").and_then(|a| a.as_array()) {
                        if let Some(meta_game) =
                            meta_args.get_mut("game").and_then(|a| a.as_array_mut())
                        {
                            for arg in game_args {
                                meta_game.push(arg.clone());
                            }
                        }
                    }
                    if let Some(jvm_args) = args.get("jvm").and_then(|a| a.as_array()) {
                        if let Some(meta_jvm) =
                            meta_args.get_mut("jvm").and_then(|a| a.as_array_mut())
                        {
                            for arg in jvm_args {
                                meta_jvm.push(arg.clone());
                            }
                        }
                    }
                }
            }
        }

        // 2d. If NeoForge loader requested, fetch profile from installer JAR and merge
        let mut neoforge_installer_info: Option<(Vec<u8>, serde_json::Value)> = None;
        if let Some(nf_ver) = neoforge_version {
            emit_status(&app, "Fetching NeoForge metadata...");
            let (nf_profile, nf_install_profile, installer_bytes) =
                Self::fetch_neoforge_profile(&client, nf_ver).await?;
            let libs_dir = format!("{}/libraries", game_dir);

            // Download version.json libraries (runtime classpath — all have real URLs)
            if let Some(libs) = nf_profile["libraries"].as_array() {
                for lib in libs {
                    if let Some(artifact) = lib["downloads"]["artifact"].as_object() {
                        if let (Some(url), Some(path)) = (
                            artifact.get("url").and_then(|u| u.as_str()),
                            artifact.get("path").and_then(|p| p.as_str()),
                        ) {
                            if !url.is_empty() && Self::is_safe_library_path(path) {
                                let sha1 = artifact
                                    .get("sha1")
                                    .and_then(|s| s.as_str())
                                    .map(|s| s.to_string());
                                files.push((
                                    url.to_string(),
                                    format!("{}/{}", libs_dir, path),
                                    sha1,
                                ));
                            }
                        }
                    } else if let (Some(url_base), Some(name)) =
                        (lib["url"].as_str(), lib["name"].as_str())
                    {
                        let path = Self::maven_name_to_path(name).ok_or_else(|| {
                            LauncherError::Download("Invalid NeoForge Maven coordinate".to_string())
                        })?;
                        let full_url = format!("{}{}", url_base, path);
                        files.push((full_url, format!("{}/{}", libs_dir, path), None));
                    }
                }
                // Merge libraries into meta for classpath builder
                if let Some(meta_libs) = meta["libraries"].as_array_mut() {
                    meta_libs.extend(libs.clone());
                }
            }

            // Download install_profile.json libraries — these include the NeoForge universal jar
            // (net.neoforged:neoforge:{ver}:universal) which FML looks for on disk via
            // --fml.neoForgeVersion. Without it FML throws "The NeoForge jar is missing".
            if let Some(ip_libs) = nf_install_profile["libraries"].as_array() {
                for lib in ip_libs {
                    if let Some(artifact) = lib["downloads"]["artifact"].as_object() {
                        if let (Some(url), Some(path)) = (
                            artifact.get("url").and_then(|u| u.as_str()),
                            artifact.get("path").and_then(|p| p.as_str()),
                        ) {
                            if !url.is_empty() && Self::is_safe_library_path(path) {
                                let sha1 = artifact
                                    .get("sha1")
                                    .and_then(|s| s.as_str())
                                    .map(|s| s.to_string());
                                let local = format!("{}/{}", libs_dir, path);
                                // Skip if already exists and has content (install-only libs don't change)
                                if Path::new(&local).exists() {
                                    continue;
                                }
                                files.push((url.to_string(), local, sha1));
                            }
                        }
                    }
                }
            }

            // Replace mainClass with NeoForge's bootstrapper
            if let Some(main_class) = nf_profile["mainClass"].as_str() {
                meta["mainClass"] = serde_json::json!(main_class);
            }

            // Merge arguments
            if let Some(args) = nf_profile["arguments"].as_object() {
                if let Some(meta_args) = meta["arguments"].as_object_mut() {
                    if let Some(game_args) = args.get("game").and_then(|a| a.as_array()) {
                        if let Some(meta_game) =
                            meta_args.get_mut("game").and_then(|a| a.as_array_mut())
                        {
                            for arg in game_args {
                                meta_game.push(arg.clone());
                            }
                        }
                    }
                    if let Some(jvm_args) = args.get("jvm").and_then(|a| a.as_array()) {
                        if let Some(meta_jvm) =
                            meta_args.get_mut("jvm").and_then(|a| a.as_array_mut())
                        {
                            for arg in jvm_args {
                                meta_jvm.push(arg.clone());
                            }
                        }
                    }
                }
            }

            // Store neoforge version tag in meta so builder.rs can find it
            meta["_neoforge_version"] = serde_json::json!(nf_ver);

            neoforge_installer_info = Some((installer_bytes, nf_install_profile));
        }

        // 2e. If Forge loader requested, fetch profile from installer JAR and merge
        let mut forge_installer_info: Option<(Vec<u8>, serde_json::Value)> = None;
        if let Some(f_ver) = forge_version {
            emit_status(&app, "Fetching Forge metadata...");
            let mc_ver = meta["id"].as_str().unwrap_or(version_id);
            let (f_profile, f_install_profile, installer_bytes) =
                Self::fetch_forge_profile(&client, mc_ver, f_ver).await?;
            Self::extract_legacy_forge_library(&installer_bytes, &f_install_profile, game_dir)?;
            let libs_dir = format!("{}/libraries", game_dir);

            // Download version.json libraries (runtime classpath)
            if let Some(libs) = f_profile["libraries"].as_array() {
                for lib in libs {
                    if let Some(artifact) = lib["downloads"]["artifact"].as_object() {
                        if let (Some(url), Some(path)) = (
                            artifact.get("url").and_then(|u| u.as_str()),
                            artifact.get("path").and_then(|p| p.as_str()),
                        ) {
                            if !url.is_empty() && Self::is_safe_library_path(path) {
                                let sha1 = artifact
                                    .get("sha1")
                                    .and_then(|s| s.as_str())
                                    .map(|s| s.to_string());
                                files.push((
                                    url.to_string(),
                                    format!("{}/{}", libs_dir, path),
                                    sha1,
                                ));
                            }
                        }
                    } else if let Some(name) = lib["name"].as_str() {
                        // Old installers embed this runtime JAR; Maven exposes
                        // it only with a universal classifier, not this name.
                        if f_install_profile["install"]["path"].as_str() == Some(name) {
                            continue;
                        }
                        let url_base = lib["url"]
                            .as_str()
                            .unwrap_or("https://libraries.minecraft.net/");
                        let path = Self::maven_name_to_path(name).ok_or_else(|| {
                            LauncherError::Download("Invalid Forge Maven coordinate".to_string())
                        })?;
                        let full_url = format!("{}{}", url_base, path);
                        files.push((full_url, format!("{}/{}", libs_dir, path), None));
                    }
                }
                // Merge libraries into meta for classpath builder
                if let Some(meta_libs) = meta["libraries"].as_array_mut() {
                    meta_libs.extend(libs.clone());
                }
            }

            // Download install_profile.json libraries
            if let Some(ip_libs) = f_install_profile["libraries"].as_array() {
                for lib in ip_libs {
                    if let Some(artifact) = lib["downloads"]["artifact"].as_object() {
                        if let (Some(url), Some(path)) = (
                            artifact.get("url").and_then(|u| u.as_str()),
                            artifact.get("path").and_then(|p| p.as_str()),
                        ) {
                            if !url.is_empty() && Self::is_safe_library_path(path) {
                                let sha1 = artifact
                                    .get("sha1")
                                    .and_then(|s| s.as_str())
                                    .map(|s| s.to_string());
                                let local = format!("{}/{}", libs_dir, path);
                                if Path::new(&local).exists() {
                                    continue;
                                }
                                files.push((url.to_string(), local, sha1));
                            }
                        }
                    }
                }
            }

            // Replace mainClass with Forge's mainClass
            if let Some(main_class) = f_profile["mainClass"].as_str() {
                meta["mainClass"] = serde_json::json!(main_class);
            }

            // Merge minecraftArguments (legacy Forge 1.12.2)
            if let Some(mc_args) = f_profile["minecraftArguments"].as_str() {
                meta["minecraftArguments"] = serde_json::json!(mc_args);
            }

            // Merge arguments (modern Forge 1.13+)
            if let Some(args) = f_profile["arguments"].as_object() {
                if let Some(meta_args) = meta["arguments"].as_object_mut() {
                    if let Some(game_args) = args.get("game").and_then(|a| a.as_array()) {
                        if let Some(meta_game) =
                            meta_args.get_mut("game").and_then(|a| a.as_array_mut())
                        {
                            for arg in game_args {
                                meta_game.push(arg.clone());
                            }
                        }
                    }
                    if let Some(jvm_args) = args.get("jvm").and_then(|a| a.as_array()) {
                        if let Some(meta_jvm) =
                            meta_args.get_mut("jvm").and_then(|a| a.as_array_mut())
                        {
                            for arg in jvm_args {
                                meta_jvm.push(arg.clone());
                            }
                        }
                    }
                }
            }

            meta["_forge_version"] = serde_json::json!(f_ver);
            forge_installer_info = Some((installer_bytes, f_install_profile));
        }

        // 2d. Asset index
        let assets_dir = format!("{}/assets", game_dir);
        let asset_index_id = meta["assetIndex"]["id"].as_str().unwrap_or("legacy");
        let mut legacy_asset_index = None;
        if !Self::is_safe_file_name(asset_index_id) {
            return Err(LauncherError::Download(
                "Invalid asset index ID".to_string(),
            ));
        }
        let asset_index_url = meta["assetIndex"]["url"].as_str().unwrap_or("");

        if !asset_index_url.is_empty() {
            if !Self::is_trusted_download_url(asset_index_url) {
                return Err(LauncherError::Download(
                    "Untrusted asset index URL".to_string(),
                ));
            }
            let index_path = format!("{}/indexes/{}.json", assets_dir, asset_index_id);
            std::fs::create_dir_all(format!("{}/indexes", assets_dir))?;

            let index =
                Self::fetch_json_limited(&client, asset_index_url, MAX_METADATA_SIZE).await?;
            let index_json = serde_json::to_string_pretty(&index)?;
            Self::write_atomic(Path::new(&index_path), index_json.as_bytes())?;

            // Collect asset objects
            if let Some(objects) = index["objects"].as_object() {
                for (_name, obj) in objects {
                    if let Some(hash) = obj["hash"].as_str() {
                        if hash.len() != 40 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                            return Err(LauncherError::Download(
                                "Invalid asset hash in version metadata".to_string(),
                            ));
                        }
                        let prefix = &hash[..2];
                        let url = format!("{}/{}/{}", ASSETS_BASE, prefix, hash);
                        let local = format!("{}/objects/{}/{}", assets_dir, prefix, hash);
                        files.push((url, local, Some(hash.to_string())));
                    }
                }
            }
            if index["virtual"].as_bool() == Some(true)
                || index["map_to_resources"].as_bool() == Some(true)
                || matches!(asset_index_id, "legacy" | "pre-1.6")
            {
                legacy_asset_index = Some(index);
            }
        }

        // Reject conflicting metadata that maps different artifacts to the same
        // local path, then download each target at most once.
        let mut unique_files: std::collections::HashMap<String, (String, Option<String>)> =
            std::collections::HashMap::new();
        for (url, local_path, expected_sha1) in files {
            if let Some((_, previous_hash)) = unique_files.get_mut(&local_path) {
                if previous_hash.is_some()
                    && expected_sha1.is_some()
                    && previous_hash.as_ref() != expected_sha1.as_ref()
                {
                    return Err(LauncherError::Download(format!(
                        "Conflicting hashes for download target {}",
                        local_path
                    )));
                }
                if previous_hash.is_none() {
                    *previous_hash = expected_sha1;
                }
                continue;
            }
            unique_files.insert(local_path, (url, expected_sha1));
        }
        let files: Vec<_> = unique_files
            .into_iter()
            .map(|(local_path, (url, hash))| (url, local_path, hash))
            .collect();

        // 3. Download all files in parallel, skipping already verified ones
        let total = files.len();
        emit_status(&app, &format!("Downloading {} files...", total));

        let app_clone = app.clone();
        let client_clone = client.clone();
        let files_done = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));

        let results: Vec<Result<(), LauncherError>> = stream::iter(files)
            .map(|(url, local_path, sha1)| {
                let client = client_clone.clone();
                let app = app_clone.clone();
                let done = files_done.clone();
                async move {
                    // Skip if already exists and hash matches
                    if let Some(ref expected_sha1) = sha1 {
                        if Path::new(&local_path).exists() {
                            let (actual, existing_size) = Self::sha1_file(Path::new(&local_path))?;
                            if &actual == expected_sha1 {
                                let files_done_val =
                                    done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                                let file_name = Path::new(&local_path)
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .unwrap_or("file")
                                    .to_string();
                                emit_progress(
                                    &app,
                                    DownloadProgress {
                                        file: file_name,
                                        downloaded: existing_size,
                                        total: existing_size,
                                        speed_kbps: 0.0,
                                        files_done: files_done_val,
                                        files_total: total,
                                        status: "verified".to_string(),
                                    },
                                );
                                return Ok(());
                            }
                        }
                    }

                    Self::download_file(
                        &client,
                        &url,
                        &local_path,
                        &sha1,
                        &app,
                        done.clone(),
                        total,
                    )
                    .await
                }
            })
            .buffer_unordered(PARALLEL_DOWNLOADS)
            .collect()
            .await;

        // Check for errors
        for result in results {
            if let Err(e) = result {
                return Err(e);
            }
        }

        if let Some(index) = legacy_asset_index.as_ref() {
            emit_status(&app, "Preparing legacy assets...");
            Self::materialize_legacy_assets(
                game_dir,
                asset_index_id,
                index,
                meta["assetIndex"]["sha1"].as_str(),
            )?;
        }

        // The main profile is written only after every required download has
        // succeeded. Loader markers are written after post-processing too, so
        // an interrupted installation is never reported as complete.
        let version_dir = format!("{}/versions/{}", game_dir, version_id);
        std::fs::create_dir_all(&version_dir)?;
        let version_json_path = format!("{}/{}.json", version_dir, version_id);
        let vanilla_json_path = format!("{}/vanilla.json", version_dir);
        let pretty_base_meta = serde_json::to_string_pretty(&base_meta)?;
        let pretty_meta = serde_json::to_string_pretty(&meta)?;
        Self::write_atomic(Path::new(&version_json_path), pretty_base_meta.as_bytes())?;
        Self::write_atomic(Path::new(&vanilla_json_path), pretty_base_meta.as_bytes())?;

        let required_java = meta["javaVersion"]["majorVersion"]
            .as_u64()
            .map(|v| v as u32)
            .unwrap_or_else(|| crate::java::runtime::mc_version_to_java_major(version_id));

        // 4. NeoForge post-processing: run installer --installClient (handles all versions)
        if let Some((installer_bytes, install_profile)) = neoforge_installer_info {
            Self::run_neoforge_postprocess(
                &installer_bytes,
                &install_profile,
                game_dir,
                &app,
                required_java,
            )
            .await?;
        }

        // 5. Forge post-processing: run installer --installClient
        if let Some((installer_bytes, install_profile)) = forge_installer_info {
            Self::run_forge_postprocess(
                &installer_bytes,
                &install_profile,
                game_dir,
                &app,
                required_java,
            )
            .await?;
        }

        let marker_path = if fabric_loader.is_some() {
            format!("{}/fabric.json", version_dir)
        } else if forge_version.is_some() {
            format!("{}/forge.json", version_dir)
        } else if neoforge_version.is_some() {
            format!("{}/neoforge.json", version_dir)
        } else {
            vanilla_json_path
        };
        let marker_contents =
            if fabric_loader.is_some() || forge_version.is_some() || neoforge_version.is_some() {
                pretty_meta.as_bytes()
            } else {
                pretty_base_meta.as_bytes()
            };
        Self::write_atomic(Path::new(&marker_path), marker_contents)?;

        emit_status(&app, "Download complete!");

        Ok(())
    }

    fn is_safe_asset_name(name: &str) -> bool {
        !name.is_empty()
            && name.len() <= 512
            && name.split('/').all(|component| {
                !component.is_empty()
                    && component != "."
                    && component != ".."
                    && !component.ends_with([' ', '.'])
                    && !component.chars().any(|ch| {
                        ch.is_control()
                            || matches!(ch, '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*')
                    })
                    && !matches!(
                        component
                            .split('.')
                            .next()
                            .unwrap_or_default()
                            .to_ascii_uppercase()
                            .as_str(),
                        "CON"
                            | "PRN"
                            | "AUX"
                            | "NUL"
                            | "COM1"
                            | "COM2"
                            | "COM3"
                            | "COM4"
                            | "COM5"
                            | "COM6"
                            | "COM7"
                            | "COM8"
                            | "COM9"
                            | "LPT1"
                            | "LPT2"
                            | "LPT3"
                            | "LPT4"
                            | "LPT5"
                            | "LPT6"
                            | "LPT7"
                            | "LPT8"
                            | "LPT9"
                    )
            })
    }

    fn copy_asset_object(
        source: &Path,
        destination: &Path,
        expected_sha1: &str,
    ) -> Result<(), LauncherError> {
        // Every object was verified while downloading. Verify the source once
        // more because the virtual copy can also repair an existing install.
        if !Self::sha1_file(source)?
            .0
            .eq_ignore_ascii_case(expected_sha1)
        {
            return Err(LauncherError::Download(format!(
                "Asset object changed while preparing legacy assets: {}",
                source.display()
            )));
        }
        match std::fs::symlink_metadata(destination) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
                    return Err(LauncherError::Download(format!(
                        "Legacy asset target is not a regular file: {}",
                        destination.display()
                    )));
                }
                if Self::sha1_file(destination)?
                    .0
                    .eq_ignore_ascii_case(expected_sha1)
                {
                    return Ok(());
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }

        let name = destination
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| LauncherError::Download("Invalid legacy asset filename".to_string()))?;
        let unique = uuid::Uuid::new_v4().simple().to_string();
        let temp_path = destination.with_file_name(format!(".{name}.{unique}.tmp"));
        let backup_path = destination.with_file_name(format!(".{name}.{unique}.backup"));
        let mut temporary = TemporaryDownload {
            path: temp_path.clone(),
            armed: true,
        };
        std::fs::copy(source, &temp_path)?;
        if !Self::sha1_file(&temp_path)?
            .0
            .eq_ignore_ascii_case(expected_sha1)
        {
            return Err(LauncherError::Download(format!(
                "Legacy asset copy failed SHA1 verification: {}",
                destination.display()
            )));
        }
        let had_existing = match std::fs::symlink_metadata(destination) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
                    return Err(LauncherError::Download(format!(
                        "Legacy asset target changed to a non-regular file: {}",
                        destination.display()
                    )));
                }
                std::fs::rename(destination, &backup_path)?;
                true
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => return Err(error.into()),
        };
        if let Err(error) = std::fs::rename(&temp_path, destination) {
            if had_existing {
                let _ = std::fs::rename(&backup_path, destination);
            }
            return Err(error.into());
        }
        temporary.armed = false;
        if had_existing {
            std::fs::remove_file(backup_path)?;
        }
        Ok(())
    }

    fn materialize_legacy_assets(
        game_dir: &str,
        asset_index_id: &str,
        index: &serde_json::Value,
        index_sha1: Option<&str>,
    ) -> Result<(), LauncherError> {
        let objects = index["objects"].as_object().ok_or_else(|| {
            LauncherError::Download("Legacy asset index has no objects".to_string())
        })?;
        let game_dir = Path::new(game_dir);
        let object_root =
            crate::path_safety::child_directory(game_dir, &["assets", "objects"], false)?;
        let virtual_root = crate::path_safety::child_directory(
            game_dir,
            &["assets", "virtual", asset_index_id],
            true,
        )?;
        let marker = virtual_root.join(".chilllauncher-assets-complete");
        match std::fs::symlink_metadata(&marker) {
            Ok(metadata)
                if metadata.file_type().is_file() && !metadata.file_type().is_symlink() =>
            {
                std::fs::remove_file(&marker)?;
            }
            Ok(_) => {
                return Err(LauncherError::Download(
                    "Legacy asset completion marker is not a regular file".to_string(),
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let map_to_resources = index["map_to_resources"].as_bool() == Some(true);
        let use_virtual = index["virtual"].as_bool() == Some(true)
            || matches!(asset_index_id, "legacy" | "pre-1.6");
        let resources_root = if map_to_resources {
            Some(crate::path_safety::child_directory(
                game_dir,
                &["resources"],
                true,
            )?)
        } else {
            None
        };

        for (name, object) in objects {
            if !Self::is_safe_asset_name(name) {
                return Err(LauncherError::Download(format!(
                    "Unsafe legacy asset path: {name}"
                )));
            }
            let hash = object["hash"].as_str().ok_or_else(|| {
                LauncherError::Download(format!("Legacy asset is missing its hash: {name}"))
            })?;
            if hash.len() != 40 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Err(LauncherError::Download(format!(
                    "Invalid legacy asset hash: {name}"
                )));
            }
            let source_dir =
                crate::path_safety::child_directory(&object_root, &[&hash[..2]], false)?;
            let source = source_dir.join(hash);
            let components: Vec<&str> = name.split('/').collect();
            let file_name = components[components.len() - 1];
            for root in [
                use_virtual.then_some(&virtual_root),
                resources_root.as_ref(),
            ]
            .into_iter()
            .flatten()
            {
                let parent = crate::path_safety::child_directory(
                    root,
                    &components[..components.len() - 1],
                    true,
                )?;
                Self::copy_asset_object(&source, &parent.join(file_name), hash)?;
            }
        }

        // The marker lets an older partial install trigger reconstruction on
        // the next Play click instead of being reported as complete.
        Self::write_atomic(&marker, index_sha1.unwrap_or_default().as_bytes())?;
        Ok(())
    }

    /// Downloads one file, retrying transient failures. A single dropped
    /// connection must not abort an installation of thousands of files,
    /// which happens easily through a slow GUST/WISP relay.
    async fn download_file(
        client: &reqwest::Client,
        url: &str,
        local_path: &str,
        expected_sha1: &Option<String>,
        app: &AppHandle,
        done: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        total: usize,
    ) -> Result<(), LauncherError> {
        let mut attempt = 1;
        loop {
            match Self::download_file_once(
                client,
                url,
                local_path,
                expected_sha1,
                app,
                done.clone(),
                total,
            )
            .await
            {
                Err(error) if attempt < DOWNLOAD_ATTEMPTS && is_transient(&error) => {
                    tokio::time::sleep(retry_delay(attempt)).await;
                    attempt += 1;
                }
                result => return result,
            }
        }
    }

    async fn download_file_once(
        client: &reqwest::Client,
        url: &str,
        local_path: &str,
        expected_sha1: &Option<String>,
        app: &AppHandle,
        done: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        total: usize,
    ) -> Result<(), LauncherError> {
        if !Self::is_trusted_download_url(url) {
            return Err(LauncherError::Download(format!(
                "Untrusted or insecure download URL: {}",
                url
            )));
        }
        let destination = Path::new(local_path);
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent)?;
            let metadata = std::fs::symlink_metadata(parent)?;
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                return Err(LauncherError::Download(format!(
                    "Refusing to download through non-regular directory: {}",
                    parent.display()
                )));
            }
        }
        let initial_hash = match std::fs::symlink_metadata(destination) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
                    return Err(LauncherError::Download(format!(
                        "Refusing to replace non-regular download target: {}",
                        destination.display()
                    )));
                }
                Some(Self::sha1_file(destination)?.0)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };

        let resp = crate::version::transport::send(client, url).await?;
        let file_name = Path::new(local_path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_string();

        if !resp.status().is_success() {
            return Err(LauncherError::Download(format!(
                "HTTP {} error downloading {}: {}",
                resp.status(),
                file_name,
                url
            )));
        }

        let content_length = resp.content_length().unwrap_or(0);
        if content_length > MAX_DOWNLOAD_SIZE {
            return Err(LauncherError::Download(format!(
                "File is too large: {}",
                file_name
            )));
        }

        // Stream to an atomic temporary file so large client/library downloads
        // do not have to be held entirely in memory.
        let parent = destination
            .parent()
            .ok_or_else(|| LauncherError::Download("Invalid download destination".to_string()))?;
        let unique = uuid::Uuid::new_v4().simple().to_string();
        let tmp_path = parent.join(format!(
            ".{}.{}.{}.tmp",
            file_name,
            std::process::id(),
            unique
        ));
        let backup_path = parent.join(format!(
            ".{}.{}.{}.backup",
            file_name,
            std::process::id(),
            unique
        ));
        let mut temporary = TemporaryDownload {
            path: tmp_path.clone(),
            armed: true,
        };
        let mut file = std::fs::File::options()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        let mut stream = resp.bytes_stream();
        let mut hasher = Sha1::new();
        let mut downloaded = 0u64;
        while let Some(chunk) = stream.next().await {
            let chunk = match chunk {
                Ok(chunk) => chunk,
                Err(error) => return Err(error.into()),
            };
            downloaded = downloaded
                .checked_add(chunk.len() as u64)
                .ok_or_else(|| LauncherError::Download("Download size overflow".to_string()))?;
            if downloaded > MAX_DOWNLOAD_SIZE {
                return Err(LauncherError::Download(format!(
                    "File is too large: {}",
                    file_name
                )));
            }
            hasher.update(&chunk);
            file.write_all(&chunk)?;
        }
        file.sync_all()?;
        drop(file);

        if let Some(expected) = expected_sha1 {
            let actual = hex::encode(hasher.finalize());
            if !actual.eq_ignore_ascii_case(expected) {
                return Err(LauncherError::Download(format!(
                    "SHA1 mismatch for {}: expected {}, got {}",
                    file_name, expected, actual
                )));
            }
        }

        let current_hash = match std::fs::symlink_metadata(destination) {
            Ok(metadata)
                if metadata.file_type().is_file() && !metadata.file_type().is_symlink() =>
            {
                Some(Self::sha1_file(destination)?.0)
            }
            Ok(_) => {
                return Err(LauncherError::Download(format!(
                    "Download target changed to a non-regular file: {}",
                    destination.display()
                )))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        if current_hash != initial_hash {
            return Err(LauncherError::Download(format!(
                "Download target changed while it was being downloaded: {}",
                destination.display()
            )));
        }
        let had_existing = destination.exists();
        if had_existing {
            std::fs::rename(destination, &backup_path)?;
        }
        if let Err(error) = std::fs::rename(&tmp_path, destination) {
            let restore_error = if had_existing {
                std::fs::rename(&backup_path, destination).err()
            } else {
                None
            };
            return Err(LauncherError::Download(format!(
                "Failed to replace {}: {error}; restore failed: {}",
                destination.display(),
                restore_error
                    .map(|value| value.to_string())
                    .unwrap_or_default()
            )));
        }
        temporary.armed = false;
        if had_existing {
            if let Err(error) = std::fs::remove_file(&backup_path) {
                let cleanup_error = std::fs::remove_file(destination).err();
                let restore_error = std::fs::rename(&backup_path, destination).err();
                return Err(LauncherError::Download(format!(
                    "Failed to remove backup for {}: {error}; cleanup failed: {}; restore failed: {}",
                    destination.display(),
                    cleanup_error
                        .map(|value| value.to_string())
                        .unwrap_or_default(),
                    restore_error
                        .map(|value| value.to_string())
                        .unwrap_or_default()
                )));
            }
        }

        let files_done = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        emit_progress(
            app,
            DownloadProgress {
                file: file_name,
                downloaded,
                total: content_length,
                speed_kbps: 0.0,
                files_done,
                files_total: total,
                status: "downloading".to_string(),
            },
        );

        Ok(())
    }

    /// Download NeoForge installer JAR, extract version.json AND install_profile.json.
    ///
    /// Returns (version_profile, install_profile, installer_bytes).
    ///
    /// - `version_profile`  → merged into vanilla meta (mainClass, libraries, args)
    /// - `install_profile`  → contains installer-only libraries (e.g. universal jar) to download
    /// - `installer_bytes`  → raw installer needed for BINPATCH post-processing
    async fn fetch_neoforge_profile(
        client: &reqwest::Client,
        nf_version: &str,
    ) -> Result<(serde_json::Value, serde_json::Value, Vec<u8>), LauncherError> {
        let url = neoforge::installer_url(nf_version);
        if !Self::is_trusted_download_url(&url) {
            return Err(LauncherError::Download(
                "Untrusted NeoForge installer URL".to_string(),
            ));
        }
        let response = crate::version::transport::send(client, &url).await?;
        let bytes_vec =
            Self::response_bytes_bounded(response, MAX_LOADER_INSTALLER_SIZE, "NeoForge installer")
                .await?;

        let cursor = std::io::Cursor::new(bytes_vec.as_slice());
        let mut archive = zip::ZipArchive::new(cursor).map_err(|e| {
            LauncherError::Download(format!("Failed to open NeoForge installer ZIP: {}", e))
        })?;
        let version = Self::read_zip_json(&mut archive, "version.json", "NeoForge installer")?;
        let install =
            Self::read_zip_json(&mut archive, "install_profile.json", "NeoForge installer")?;
        drop(archive);

        Ok((version, install, bytes_vec))
    }

    /// NeoForge post-processing: run the official NeoForge installer with --installClient.
    ///
    /// This approach works for ALL NeoForge versions because the installer knows its own
    /// processor chain (PROCESS_MINECRAFT_JAR for 26.x, 10-step pipeline for 1.21.x, etc.)
    /// without needing version-specific hardcoded logic in our launcher.
    ///
    /// The installer is saved to a temp file, run, then deleted.
    async fn run_neoforge_postprocess(
        installer_bytes: &[u8],
        install_profile: &serde_json::Value,
        game_dir: &str,
        app: &AppHandle,
        required_java: u32,
    ) -> Result<(), LauncherError> {
        // Determine the expected output artifact (PATCHED) to check if already installed.
        let patched_spec = install_profile["data"]["PATCHED"]["client"]
            .as_str()
            .unwrap_or("");
        let patched_path = Self::resolve_install_profile_artifact(patched_spec, game_dir);

        let patched_before = if let Some(ref path) = patched_path {
            let fingerprint = Self::patched_artifact_fingerprint(Path::new(path))?;
            if fingerprint.is_some() {
                return Ok(());
            }
            fingerprint
        } else {
            None
        };

        emit_status(app, "Installing NeoForge (this may take 1-2 minutes)...");

        // Write installer JAR to game_dir (installer expects to be run from its location area)
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let installer_path = Path::new(game_dir).join(format!(
            ".neoforge-installer-{}-{}.jar",
            std::process::id(),
            unique
        ));
        let _installer_cleanup = TemporaryDownload {
            path: installer_path.clone(),
            armed: true,
        };
        let mut installer_file = std::fs::File::options()
            .write(true)
            .create_new(true)
            .open(&installer_path)?;
        installer_file.write_all(installer_bytes)?;
        installer_file.sync_all()?;
        drop(installer_file);

        let java =
            crate::java::runtime::find_or_install_java(app, Path::new(game_dir), required_java)
                .await
                .map_err(|e| {
                    LauncherError::Launch(format!(
                        "Java not found for NeoForge installation: {}",
                        e
                    ))
                })?;

        emit_status(app, "Running NeoForge installer (may take 1-2 minutes)...");

        let mut profiles_guard = LauncherProfilesGuard::prepare(game_dir, unique)?;

        let mut cmd = std::process::Command::new(&java);
        cmd.arg("-jar")
            .arg(&installer_path)
            .args(["--installClient", game_dir])
            .current_dir(game_dir);

        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x08000000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let installer_result = Self::run_installer_bounded(&mut cmd, "NeoForge");
        let profiles_restore_result = profiles_guard.restore();
        let (status, stdout, stderr) = match (installer_result, profiles_restore_result) {
            (Ok(output), Ok(())) => output,
            (Err(installer), Ok(())) => return Err(installer),
            (Ok(_), Err(restore)) => {
                return Err(LauncherError::Download(format!(
                    "NeoForge installer completed, but launcher_profiles.json could not be restored: {restore}"
                )));
            }
            (Err(installer), Err(restore)) => {
                return Err(LauncherError::Download(format!(
                    "{}; launcher_profiles.json restoration also failed: {}",
                    installer, restore
                )));
            }
        };

        // Save installer log for debugging
        let log_path = format!("{}/neoforge_install.log", game_dir);
        let mut log = String::new();
        log.push_str("=== STDOUT ===\n");
        log.push_str(&String::from_utf8_lossy(&stdout));
        log.push_str("\n=== STDERR ===\n");
        log.push_str(&String::from_utf8_lossy(&stderr));
        let log_result = Self::write_atomic(Path::new(&log_path), log.as_bytes());

        let success = status.success();

        if success {
            emit_status(app, "NeoForge installation complete!");
            return Ok(());
        }

        // The installer may fail on launcher_profiles.json write but still succeed at patching.
        // Accept as success if PATCHED artifact now exists.
        if let Some(ref path) = patched_path {
            let patched_after = Self::patched_artifact_fingerprint(Path::new(path))?;
            if patched_after.is_some() && patched_after != patched_before {
                emit_status(
                    app,
                    "NeoForge installation complete (profile registration skipped).",
                );
                return Ok(());
            }
        }

        // Include last lines of installer stderr in the error message for diagnosis
        let stderr_tail = String::from_utf8_lossy(&stderr);
        let last_err = stderr_tail
            .lines()
            .rev()
            .take(3)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join(" | ");

        Err(LauncherError::Download(format!(
            "NeoForge installer failed (exit code: {:?}). {} | {}",
            status.code(),
            if log_result.is_ok() {
                format!("Log: {}/neoforge_install.log", game_dir)
            } else {
                format!("Log could not be written: {}", log_result.unwrap_err())
            },
            last_err
        )))
    }

    /// Download Forge installer JAR, extract version.json AND install_profile.json.
    ///
    /// Returns (version_profile, install_profile, installer_bytes).
    async fn fetch_forge_profile(
        client: &reqwest::Client,
        mc_version: &str,
        forge_version: &str,
    ) -> Result<(serde_json::Value, serde_json::Value, Vec<u8>), LauncherError> {
        let mut found = None;
        for url in forge::installer_candidates(mc_version, forge_version) {
            if !Self::is_trusted_download_url(&url) {
                return Err(LauncherError::Download(
                    "Untrusted Forge installer URL".into(),
                ));
            }
            let response = crate::version::transport::send(client, &url).await?;
            if response.status() == reqwest::StatusCode::NOT_FOUND {
                continue;
            }
            found = Some(response);
            break;
        }
        let resp = found.ok_or_else(|| {
            LauncherError::Download(format!(
                "Не найден официальный установщик Forge {forge_version} для Minecraft {mc_version}"
            ))
        })?;
        let bytes_vec =
            Self::response_bytes_bounded(resp, MAX_LOADER_INSTALLER_SIZE, "Forge installer")
                .await?;

        let cursor = std::io::Cursor::new(bytes_vec.as_slice());
        let mut archive = zip::ZipArchive::new(cursor).map_err(|e| {
            LauncherError::Download(format!("Failed to open Forge installer ZIP: {}", e))
        })?;

        let install_profile_val =
            Self::read_zip_json(&mut archive, "install_profile.json", "Forge installer")?;
        let has_version_json = archive.file_names().any(|name| name == "version.json");
        let version_val = if has_version_json {
            Self::read_zip_json(&mut archive, "version.json", "Forge installer")?
        } else if let Some(version_info) = install_profile_val.get("versionInfo") {
            version_info.clone()
        } else {
            return Err(LauncherError::Download(
                "Neither version.json nor versionInfo found in Forge installer".to_string(),
            ));
        };
        drop(archive);

        Ok((version_val, install_profile_val, bytes_vec))
    }

    /// Pre-1.13 installers have no --installClient CLI. Their client install is
    /// the bundled universal JAR plus versionInfo and ordinary Maven libraries.
    fn extract_legacy_forge_library(
        bytes: &[u8],
        profile: &serde_json::Value,
        game_dir: &str,
    ) -> Result<(), LauncherError> {
        let Some(install) = profile["install"].as_object() else {
            return Ok(());
        };
        if profile["processors"].is_array() {
            return Ok(());
        }
        let source = install
            .get("filePath")
            .and_then(|v| v.as_str())
            .ok_or_else(|| LauncherError::Download("Legacy Forge has no bundled JAR".into()))?;
        if !Self::is_safe_file_name(source) {
            return Err(LauncherError::Download(
                "Invalid bundled Forge filename".into(),
            ));
        }
        let coordinate = install
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                LauncherError::Download("Legacy Forge has no Maven coordinate".into())
            })?;
        let relative = Self::maven_name_to_path(coordinate)
            .filter(|p| Self::is_safe_library_path(p))
            .ok_or_else(|| LauncherError::Download("Invalid Forge Maven coordinate".into()))?;
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))
            .map_err(|e| LauncherError::Download(e.to_string()))?;
        let entry = archive
            .by_name(source)
            .map_err(|e| LauncherError::Download(e.to_string()))?;
        if entry.size() == 0 || entry.size() > MAX_LOADER_INSTALLER_SIZE {
            return Err(LauncherError::Download(
                "Bundled Forge JAR has invalid size".into(),
            ));
        }
        use std::io::Read;
        let mut data = Vec::new();
        entry
            .take(MAX_LOADER_INSTALLER_SIZE + 1)
            .read_to_end(&mut data)?;
        if data.len() as u64 > MAX_LOADER_INSTALLER_SIZE || !data.starts_with(b"PK") {
            return Err(LauncherError::Download(
                "Bundled Forge JAR is invalid".into(),
            ));
        }
        let mut parts = vec!["libraries"];
        let components: Vec<_> = relative.split('/').collect();
        parts.extend_from_slice(&components[..components.len() - 1]);
        let folder = crate::path_safety::child_directory(Path::new(game_dir), &parts, true)?;
        Self::write_atomic(&folder.join(components[components.len() - 1]), &data)
    }

    /// Forge post-processing: run the official Forge installer with --installClient.
    async fn run_forge_postprocess(
        installer_bytes: &[u8],
        install_profile: &serde_json::Value,
        game_dir: &str,
        app: &AppHandle,
        required_java: u32,
    ) -> Result<(), LauncherError> {
        if install_profile["install"].is_object() && !install_profile["processors"].is_array() {
            return Ok(()); // Universal JAR and dependencies were prepared above.
        }
        let patched_spec = install_profile["data"]["PATCHED"]["client"]
            .as_str()
            .unwrap_or("");
        let patched_path = if !patched_spec.is_empty() {
            Self::resolve_install_profile_artifact(patched_spec, game_dir)
        } else {
            None
        };

        let patched_before = if let Some(ref path) = patched_path {
            let fingerprint = Self::patched_artifact_fingerprint(Path::new(path))?;
            if fingerprint.is_some() {
                return Ok(());
            }
            fingerprint
        } else {
            None
        };

        emit_status(app, "Installing Forge (this may take 1-2 minutes)...");

        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let installer_path = Path::new(game_dir).join(format!(
            ".forge-installer-{}-{}.jar",
            std::process::id(),
            unique
        ));
        let _installer_cleanup = TemporaryDownload {
            path: installer_path.clone(),
            armed: true,
        };
        let mut installer_file = std::fs::File::options()
            .write(true)
            .create_new(true)
            .open(&installer_path)?;
        installer_file.write_all(installer_bytes)?;
        installer_file.sync_all()?;
        drop(installer_file);

        let java =
            crate::java::runtime::find_or_install_java(app, Path::new(game_dir), required_java)
                .await
                .map_err(|e| {
                    LauncherError::Launch(format!("Java not found for Forge installation: {}", e))
                })?;

        emit_status(app, "Running Forge installer (may take 1-2 minutes)...");

        let mut profiles_guard = LauncherProfilesGuard::prepare(game_dir, unique)?;

        let mut cmd = std::process::Command::new(&java);
        cmd.arg("-jar")
            .arg(&installer_path)
            .args(["--installClient", game_dir])
            .current_dir(game_dir);

        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x08000000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let installer_result = Self::run_installer_bounded(&mut cmd, "Forge");
        let profiles_restore_result = profiles_guard.restore();
        let (status, stdout, stderr) = match (installer_result, profiles_restore_result) {
            (Ok(output), Ok(())) => output,
            (Err(installer), Ok(())) => return Err(installer),
            (Ok(_), Err(restore)) => {
                return Err(LauncherError::Download(format!(
                    "Forge installer completed, but launcher_profiles.json could not be restored: {restore}"
                )));
            }
            (Err(installer), Err(restore)) => {
                return Err(LauncherError::Download(format!(
                    "{}; launcher_profiles.json restoration also failed: {}",
                    installer, restore
                )));
            }
        };

        let log_path = format!("{}/forge_install.log", game_dir);
        let mut log = String::new();
        log.push_str("=== STDOUT ===\n");
        log.push_str(&String::from_utf8_lossy(&stdout));
        log.push_str("\n=== STDERR ===\n");
        log.push_str(&String::from_utf8_lossy(&stderr));
        let log_result = Self::write_atomic(Path::new(&log_path), log.as_bytes());

        let success = status.success();

        if success {
            emit_status(app, "Forge installation complete!");
            return Ok(());
        }

        if let Some(ref path) = patched_path {
            let patched_after = Self::patched_artifact_fingerprint(Path::new(path))?;
            if patched_after.is_some() && patched_after != patched_before {
                emit_status(
                    app,
                    "Forge installation complete (profile registration skipped).",
                );
                return Ok(());
            }
        }

        let stderr_tail = String::from_utf8_lossy(&stderr);
        let last_err = stderr_tail
            .lines()
            .rev()
            .take(3)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join(" | ");

        Err(LauncherError::Download(format!(
            "Forge installer failed (exit code: {:?}). {} | {}",
            status.code(),
            if log_result.is_ok() {
                format!("Log: {}/forge_install.log", game_dir)
            } else {
                format!("Log could not be written: {}", log_result.unwrap_err())
            },
            last_err
        )))
    }

    /// Resolve an install_profile.json data artifact coordinate to an absolute file path.
    ///
    /// Input: "[group:artifact:version]" or "[group:artifact:version:classifier]"
    ///        or "[group:artifact:version:classifier@ext]"
    fn resolve_install_profile_artifact(spec: &str, game_dir: &str) -> Option<String> {
        let inner = spec.trim().strip_prefix('[')?.strip_suffix(']')?;
        let relative = Self::maven_name_to_path(inner)?;
        Some(
            Path::new(game_dir)
                .join("libraries")
                .join(relative)
                .to_string_lossy()
                .to_string(),
        )
    }

    fn is_safe_file_name(name: &str) -> bool {
        !name.is_empty()
            && name.len() <= 255
            && !name.contains(':')
            && Path::new(name).components().count() == 1
            && Path::new(name)
                .components()
                .all(|component| matches!(component, std::path::Component::Normal(_)))
    }

    pub fn is_safe_library_path_pub(path: &str) -> bool {
        Self::is_safe_library_path(path)
    }

    fn is_safe_library_path(path: &str) -> bool {
        !path.is_empty()
            && !path.contains(':')
            && !path.contains('\\')
            && Path::new(path)
                .components()
                .all(|component| matches!(component, std::path::Component::Normal(_)))
    }

    fn parse_trusted_url(raw: &str) -> Option<reqwest::Url> {
        let url = reqwest::Url::parse(raw).ok()?;
        if url.scheme() != "https" {
            return None;
        }
        let host = url.host_str()?;
        let trusted = matches!(
            host,
            "piston-meta.mojang.com"
                | "launchermeta.mojang.com"
                | "piston-data.mojang.com"
                | "launcher.mojang.com"
                | "libraries.minecraft.net"
                | "resources.download.minecraft.net"
                | "maven.fabricmc.net"
                | "maven.neoforged.net"
                | "maven.minecraftforge.net"
                | "files.minecraftforge.net"
        );
        trusted.then_some(url)
    }

    fn is_trusted_download_url(raw: &str) -> bool {
        Self::parse_trusted_url(raw).is_some()
    }

    fn validate_version_metadata_url(raw: &str) -> Result<(), LauncherError> {
        let url = Self::parse_trusted_url(raw).ok_or_else(|| {
            LauncherError::Download("Untrusted or insecure version metadata URL".to_string())
        })?;
        if !matches!(
            url.host_str(),
            Some("piston-meta.mojang.com" | "launchermeta.mojang.com")
        ) {
            return Err(LauncherError::Download(
                "Version metadata must come from Mojang".to_string(),
            ));
        }
        Ok(())
    }

    async fn fetch_json_limited(
        client: &reqwest::Client,
        url: &str,
        limit: u64,
    ) -> Result<serde_json::Value, LauncherError> {
        if !Self::is_trusted_download_url(url) {
            return Err(LauncherError::Download(format!(
                "Untrusted or insecure metadata URL: {}",
                url
            )));
        }
        crate::version::transport::fetch_json(client, url, limit).await
    }

    /// Check OS rules for a library entry — public alias for use in launch::builder
    pub fn check_rules_pub(lib: &serde_json::Value) -> bool {
        Self::check_rules(lib)
    }

    pub fn native_classifier_key_pub(
        lib: &serde_json::Value,
        classifiers: &serde_json::Map<String, serde_json::Value>,
    ) -> Option<String> {
        Self::native_classifier_key(lib, classifiers)
    }

    fn native_classifier_key(
        lib: &serde_json::Value,
        classifiers: &serde_json::Map<String, serde_json::Value>,
    ) -> Option<String> {
        let os_key = if cfg!(target_os = "windows") {
            "windows"
        } else if cfg!(target_os = "macos") {
            "osx"
        } else {
            "linux"
        };
        let arch_bits = if cfg!(target_pointer_width = "64") {
            "64"
        } else {
            "32"
        };

        if let Some(template) = lib["natives"][os_key].as_str() {
            let key = template.replace("${arch}", arch_bits);
            if classifiers.contains_key(&key) {
                return Some(key);
            }
        }

        let candidates: &[&str] = if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
            &[
                "natives-windows-arm64",
                "natives-windows-aarch64",
                "natives-windows",
            ]
        } else if cfg!(all(target_os = "windows", target_pointer_width = "64")) {
            &["natives-windows-64", "natives-windows"]
        } else if cfg!(target_os = "windows") {
            &["natives-windows-32", "natives-windows"]
        } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            &[
                "natives-macos-arm64",
                "natives-osx-arm64",
                "natives-macos",
                "natives-osx",
            ]
        } else if cfg!(target_os = "macos") {
            &["natives-macos", "natives-osx"]
        } else if cfg!(target_arch = "aarch64") {
            &[
                "natives-linux-arm64",
                "natives-linux-aarch64",
                "natives-linux",
            ]
        } else if cfg!(target_pointer_width = "64") {
            &["natives-linux-64", "natives-linux"]
        } else {
            &["natives-linux-32", "natives-linux"]
        };
        candidates
            .iter()
            .find(|key| classifiers.contains_key(**key))
            .map(|key| (*key).to_string())
    }

    fn rule_arch_matches(value: Option<&str>) -> bool {
        let Some(value) = value else {
            return true;
        };
        let normalized = value
            .trim_matches('^')
            .trim_matches('$')
            .to_ascii_lowercase();
        match std::env::consts::ARCH {
            "x86_64" => matches!(normalized.as_str(), "x86_64" | "amd64" | "x64"),
            "x86" => matches!(normalized.as_str(), "x86" | "i386" | "i686" | "32"),
            "aarch64" => matches!(normalized.as_str(), "aarch64" | "arm64"),
            arch => normalized == arch,
        }
    }

    /// Check OS rules for a library entry
    fn check_rules(lib: &serde_json::Value) -> bool {
        let rules = match lib["rules"].as_array() {
            Some(r) => r,
            None => return true, // No rules = always include
        };

        let mut allowed = false;
        for rule in rules {
            let action = rule["action"].as_str().unwrap_or("allow");
            let os_name = rule["os"]["name"].as_str();
            let os_arch = rule["os"]["arch"].as_str();
            let has_unsupported_version_rule = rule["os"].get("version").is_some();

            let matches_os = match os_name {
                Some("windows") => cfg!(target_os = "windows"),
                Some("osx") => cfg!(target_os = "macos"),
                Some("linux") => cfg!(target_os = "linux"),
                None => true, // No OS filter = matches all
                _ => false,
            };

            if matches_os && Self::rule_arch_matches(os_arch) && !has_unsupported_version_rule {
                allowed = action == "allow";
            }
        }

        allowed
    }

    /// Convert Maven artifact name to a file path.
    ///
    /// Formats handled:
    ///   "group:artifact:version"             → group/artifact/version/artifact-version.jar
    ///   "group:artifact:version:classifier"  → group/artifact/version/artifact-version-classifier.jar
    pub fn maven_name_to_path(name: &str) -> Option<String> {
        let (coordinates, extension) = name
            .split_once('@')
            .map_or((name, "jar"), |(coordinates, extension)| {
                (coordinates, extension)
            });
        let parts: Vec<&str> = coordinates.split(':').collect();
        if !(parts.len() == 3 || parts.len() == 4) {
            return None;
        }
        let safe_component = |value: &str| {
            !value.is_empty()
                && value.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_' | b'+')
                })
        };
        if !parts.iter().all(|part| safe_component(part))
            || extension.is_empty()
            || !extension.bytes().all(|byte| byte.is_ascii_alphanumeric())
        {
            return None;
        }

        let group = parts[0].replace('.', "/");
        let artifact = parts[1];
        let version = parts[2];
        let filename = if parts.len() == 4 {
            format!("{}-{}-{}.{}", artifact, version, parts[3], extension)
        } else {
            format!("{}-{}.{}", artifact, version, extension)
        };
        Some(format!("{}/{}/{}/{}", group, artifact, version, filename))
    }
}

#[cfg(test)]
mod legacy_asset_tests {
    use super::Downloader;
    use sha1::{Digest, Sha1};

    #[test]
    fn maps_pre_1_6_assets_to_virtual_and_resources() {
        let root = std::env::temp_dir().join(format!(
            "chilllauncher-legacy-assets-test-{}",
            uuid::Uuid::new_v4()
        ));
        let bytes = b"legacy sound";
        let hash = hex::encode(Sha1::digest(bytes));
        let object = root
            .join("assets")
            .join("objects")
            .join(&hash[..2])
            .join(&hash);
        std::fs::create_dir_all(object.parent().unwrap()).unwrap();
        std::fs::write(&object, bytes).unwrap();
        let index = serde_json::json!({
            "map_to_resources": true,
            "objects": { "sound/random/click.ogg": { "hash": hash } }
        });

        Downloader::materialize_legacy_assets(
            root.to_str().unwrap(),
            "pre-1.6",
            &index,
            Some("index-hash"),
        )
        .unwrap();
        assert_eq!(
            std::fs::read(root.join("resources/sound/random/click.ogg")).unwrap(),
            bytes
        );
        assert_eq!(
            std::fs::read(root.join("assets/virtual/pre-1.6/sound/random/click.ogg")).unwrap(),
            bytes
        );
        assert_eq!(
            std::fs::read_to_string(
                root.join("assets/virtual/pre-1.6/.chilllauncher-assets-complete")
            )
            .unwrap(),
            "index-hash"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_unsafe_legacy_asset_names() {
        for path in [
            "../escape",
            "dir/../escape",
            "C:/escape",
            "dir\\escape",
            "CON",
            "foo?.ogg",
        ] {
            assert!(!Downloader::is_safe_asset_name(path), "{path}");
        }
    }

    #[test]
    fn rejects_corrupt_legacy_asset_without_completion_marker() {
        let root = std::env::temp_dir().join(format!(
            "chilllauncher-corrupt-assets-test-{}",
            uuid::Uuid::new_v4()
        ));
        let expected = hex::encode(Sha1::digest(b"expected"));
        let object = root
            .join("assets")
            .join("objects")
            .join(&expected[..2])
            .join(&expected);
        std::fs::create_dir_all(object.parent().unwrap()).unwrap();
        std::fs::write(object, b"corrupt").unwrap();
        let index = serde_json::json!({
            "map_to_resources": true,
            "objects": { "sound/example.ogg": { "hash": expected } }
        });

        assert!(Downloader::materialize_legacy_assets(
            root.to_str().unwrap(),
            "pre-1.6",
            &index,
            Some("index-hash"),
        )
        .is_err());
        assert!(!root
            .join("assets/virtual/pre-1.6/.chilllauncher-assets-complete")
            .exists());
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod retry_tests {
    use super::*;

    #[test]
    fn only_transient_failures_are_retried() {
        let download = |message: &str| LauncherError::Download(message.to_string());
        assert!(is_transient(&download("GUST/WISP: не удалось скачать файл через прокси")));
        assert!(is_transient(&download("HTTP 503 Service Unavailable error downloading a.jar: x")));
        assert!(is_transient(&download("HTTP 429 Too Many Requests error downloading a.jar: x")));
        assert!(is_transient(&download("SHA1 mismatch for a.jar: expected 1, got 2")));
        assert!(!is_transient(&download("HTTP 404 Not Found error downloading a.jar: x")));
        assert!(!is_transient(&download("Untrusted or insecure download URL: http://x")));
        assert!(!is_transient(&download("File is too large: a.jar")));
        assert!(!is_transient(&LauncherError::Io(std::io::Error::other("disk full"))));
    }

    #[test]
    fn retry_delay_grows_and_stays_bounded() {
        assert_eq!(retry_delay(1).as_secs(), 1);
        assert_eq!(retry_delay(2).as_secs(), 2);
        assert_eq!(retry_delay(3).as_secs(), 4);
        assert_eq!(retry_delay(9).as_secs(), 8);
    }
}
