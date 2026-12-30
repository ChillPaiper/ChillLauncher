use futures::StreamExt;
use serde::{Deserialize, Serialize};
use sha1::Sha1;
use sha2::{Digest, Sha512};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Emitter};
pub mod curseforge;

const MAX_CONTENT_SIZE: u64 = 800 * 1024 * 1024;
const MAX_ARCHIVE_ENTRY_SIZE: u64 = 1024 * 1024 * 1024;
const MAX_EXTRACTED_SIZE: u64 = 4 * 1024 * 1024 * 1024;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ContentInstallProgress {
    operation_id: String,
    category: String,
    phase: String,
    message: String,
    downloaded_bytes: u64,
    total_bytes: Option<u64>,
    files_done: Option<usize>,
    files_total: Option<usize>,
    current_file: Option<String>,
}

#[derive(Clone)]
struct ContentProgressReporter {
    app: AppHandle,
    operation_id: String,
    category: String,
}

impl ContentProgressReporter {
    fn emit(
        &self,
        phase: &str,
        message: impl Into<String>,
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
        files_done: Option<usize>,
        files_total: Option<usize>,
        current_file: Option<String>,
    ) {
        let _ = self.app.emit(
            "content-install-progress",
            ContentInstallProgress {
                operation_id: self.operation_id.clone(),
                category: self.category.clone(),
                phase: phase.to_string(),
                message: message.into(),
                downloaded_bytes,
                total_bytes,
                files_done,
                files_total,
                current_file,
            },
        );
    }

    fn stage(&self, phase: &str, message: impl Into<String>) {
        self.emit(phase, message, 0, None, None, None, None);
    }
}

struct StreamProgress<'a> {
    reporter: &'a ContentProgressReporter,
    phase: &'a str,
    message: &'a str,
    current_file: &'a str,
    files_done: usize,
    files_total: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentMetaEntry {
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub downloads: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub website: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentMetaSaveItem {
    pub filename: String,
    pub meta: ContentMetaEntry,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModFile {
    pub filename: String,
    pub name: String,
    pub enabled: bool,
    pub size: u64,
    pub modified: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub loader: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<ContentMetaEntry>,
}

const CONTENT_META_FILE: &str = ".chilllauncher_content_meta.json";

fn meta_key_for_filename(filename: &str) -> String {
    let lower = filename.trim().to_lowercase();
    lower
        .strip_suffix(".disabled")
        .unwrap_or(&lower)
        .to_string()
}

fn sanitize_meta_url(raw: Option<String>, allowed_hosts: &[&str]) -> Option<String> {
    let raw = raw?.trim().to_string();
    if raw.is_empty() || raw.len() > 1024 {
        return None;
    }
    let parsed = reqwest::Url::parse(&raw).ok()?;
    if parsed.scheme() != "https" || !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    let host = parsed.host_str()?;
    if allowed_hosts
        .iter()
        .any(|allowed| host == *allowed || host.ends_with(&format!(".{allowed}")))
    {
        Some(parsed.to_string())
    } else {
        None
    }
}

fn sanitize_meta_entry(mut entry: ContentMetaEntry) -> Option<ContentMetaEntry> {
    let source = match entry.source.trim().to_lowercase().as_str() {
        "modrinth" => "modrinth",
        "curseforge" => "curseforge",
        _ => return None,
    };
    entry.source = source.to_string();
    let trim_opt = |v: Option<String>, limit: usize| {
        v.map(|s| s.trim().chars().take(limit).collect::<String>())
            .filter(|s| !s.is_empty())
    };
    entry.project_id = trim_opt(entry.project_id, 128);
    entry.slug = trim_opt(entry.slug, 128);
    entry.title = trim_opt(entry.title, 200);
    entry.author = trim_opt(entry.author, 200);
    entry.description = trim_opt(entry.description, 1000);
    entry.category = trim_opt(entry.category, 64);
    entry.icon_url = sanitize_meta_url(entry.icon_url, &["cdn.modrinth.com", "forgecdn.net"]);
    entry.website = sanitize_meta_url(entry.website, &["curseforge.com", "modrinth.com"]);
    Some(entry)
}

fn load_content_meta(target_dir: &Path) -> HashMap<String, ContentMetaEntry> {
    let path = target_dir.join(CONTENT_META_FILE);
    let Ok(metadata) = fs::symlink_metadata(&path) else {
        return HashMap::new();
    };
    if metadata.file_type().is_symlink() || !metadata.file_type().is_file() || metadata.len() > 4 * 1024 * 1024 {
        return HashMap::new();
    }
    let Ok(bytes) = fs::read(&path) else {
        return HashMap::new();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

fn save_content_meta_map(
    target_dir: &Path,
    map: &HashMap<String, ContentMetaEntry>,
) -> Result<(), String> {
    let path = target_dir.join(CONTENT_META_FILE);
    if let Ok(metadata) = fs::symlink_metadata(&path) {
        if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
            return Err("Refusing to overwrite non-regular metadata file".to_string());
        }
    }
    let bytes = serde_json::to_vec(map).map_err(|e| e.to_string())?;
    let tmp = target_dir.join(format!(".chilllauncher_content_meta.{}.tmp", uuid::Uuid::new_v4().simple()));
    fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    if let Err(err) = fs::rename(&tmp, &path) {
        let _ = fs::remove_file(&tmp);
        return Err(err.to_string());
    }
    Ok(())
}

fn file_sha1(path: &Path) -> Result<String, String> {
    let mut file = fs::File::open(path)
        .map_err(|e| format!("Failed to open {} for hashing: {}", path.display(), e))?;
    let mut digest = Sha1::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|e| format!("Failed to read {}: {}", path.display(), e))?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    Ok(hex::encode(digest.finalize()))
}

#[tauri::command]
pub async fn save_content_metadata(
    game_dir: String,
    content_type: Option<String>,
    subfolder: Option<String>,
    entries: Vec<ContentMetaSaveItem>,
) -> Result<(), String> {
    if entries.is_empty() {
        return Ok(());
    }
    let target_dir = resolve_content_dir(&game_dir, content_type.as_deref(), subfolder.as_deref())?;
    let mut map = load_content_meta(&target_dir);
    let mut changed = false;
    for item in entries.into_iter().take(200) {
        let trimmed = item.filename.trim();
        if trimmed.is_empty() || trimmed.contains("..") || trimmed.contains('/') || trimmed.contains('\\') {
            continue;
        }
        if let Some(clean) = sanitize_meta_entry(item.meta) {
            map.insert(meta_key_for_filename(trimmed), clean);
            changed = true;
        }
    }
    if changed {
        save_content_meta_map(&target_dir, &map)?;
    }
    Ok(())
}

#[tauri::command]
pub async fn compute_content_hashes(
    game_dir: String,
    content_type: Option<String>,
    subfolder: Option<String>,
    filenames: Vec<String>,
) -> Result<HashMap<String, String>, String> {
    let category = normalize_content_type(content_type.as_deref());
    if category == "maps" || category == "modpacks" {
        return Ok(HashMap::new());
    }
    let target_dir = resolve_content_dir(&game_dir, content_type.as_deref(), subfolder.as_deref())?;
    let mut out = HashMap::new();
    for raw in filenames.into_iter().take(100) {
        let Ok(valid) = validate_filename(&raw, content_type.as_deref()) else {
            continue;
        };
        let path = target_dir.join(valid);
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if metadata.file_type().is_symlink() || !metadata.file_type().is_file() || metadata.len() > 200 * 1024 * 1024 {
            continue;
        }
        if let Ok(hash) = file_sha1(&path) {
            out.insert(valid.to_string(), hash);
        }
    }
    Ok(out)
}

/// Detects mod loader (neoforge, fabric, forge) by filename conventions or jar zip contents.
pub fn detect_mod_loader(path: &Path, filename: &str) -> Option<String> {
    let lower = filename.to_lowercase();
    if lower.contains("neoforge") || lower.contains("neo-forge") {
        return Some("neoforge".to_string());
    }
    if lower.contains("fabric") || lower.contains("quilt") {
        return Some("fabric".to_string());
    }
    if lower.contains("forge") {
        return Some("forge".to_string());
    }

    // If filename is ambiguous, inspect jar archive's central directory
    if let Ok(file) = fs::File::open(path) {
        if let Ok(archive) = zip::ZipArchive::new(file) {
            let mut has_fabric = false;
            let mut has_neoforge = false;
            let mut has_forge = false;

            for name in archive.file_names() {
                if name == "fabric.mod.json" || name == "quilt.mod.json" {
                    has_fabric = true;
                    break;
                } else if name == "META-INF/neoforge.mods.toml" {
                    has_neoforge = true;
                    break;
                } else if name == "META-INF/mods.toml" || name == "mcmod.info" {
                    has_forge = true;
                    break;
                }
            }

            if has_neoforge {
                return Some("neoforge".to_string());
            }
            if has_fabric {
                return Some("fabric".to_string());
            }
            if has_forge {
                return Some("forge".to_string());
            }
        }
    }

    None
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModpackRecord {
    pub id: String,
    pub name: String,
    pub version: String,
    pub summary: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub files: Vec<String>,
    #[serde(default)]
    pub file_hashes: HashMap<String, String>,
    pub installed_at: u64,
    pub total_size: u64,
    #[serde(default)]
    pub loader: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ModrinthIndexFileEnv {
    client: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ModrinthIndexFile {
    path: String,
    downloads: Vec<String>,
    hashes: ModrinthIndexHashes,
    #[serde(rename = "fileSize")]
    file_size: Option<u64>,
    env: Option<ModrinthIndexFileEnv>,
}

fn file_sha512(path: &Path) -> Result<String, String> {
    let mut file = fs::File::open(path)
        .map_err(|e| format!("Failed to open {} for verification: {}", path.display(), e))?;
    let mut digest = Sha512::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|e| format!("Failed to verify {}: {}", path.display(), e))?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    Ok(hex::encode(digest.finalize()))
}

/// Returns `true` when an existing file must be kept as-is.
///
/// Modpack overrides often contain shared configuration files. A launcher must
/// not destroy a user's config (or a config left by another pack) merely to
/// finish installing the rest of a pack. Files that are absent, or unchanged
/// files owned by the previous version of this pack, may be installed. Every
/// other regular file is preserved and omitted from the new ownership record.
fn should_preserve_existing_modpack_file(
    previous: Option<&ModpackRecord>,
    relative: &str,
    path: &Path,
) -> Result<bool, String> {
    if !path.exists() {
        return Ok(false);
    }
    if !path.is_file() {
        return Err(format!(
            "Modpack path conflicts with an existing directory: {}",
            relative
        ));
    }
    let Some(expected) = previous.and_then(|record| record.file_hashes.get(relative)) else {
        return Ok(true);
    };
    let actual = file_sha512(path)?;
    Ok(!actual.eq_ignore_ascii_case(expected))
}

struct TemporaryTree(PathBuf);

impl Drop for TemporaryTree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct CommittedModpackFile {
    destination: PathBuf,
    backup: Option<PathBuf>,
}

fn rollback_modpack_files(committed: &[CommittedModpackFile]) -> Result<(), String> {
    let mut errors = Vec::new();
    for file in committed.iter().rev() {
        if file.destination.exists() {
            if let Err(error) = fs::remove_file(&file.destination) {
                errors.push(format!(
                    "failed to remove {}: {}",
                    file.destination.display(),
                    error
                ));
                continue;
            }
        }
        if let Some(backup) = &file.backup {
            if let Err(error) = fs::rename(backup, &file.destination) {
                errors.push(format!(
                    "failed to restore {} from {}: {}",
                    file.destination.display(),
                    backup.display(),
                    error
                ));
            }
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

fn modpack_commit_error(message: String, committed: &[CommittedModpackFile]) -> String {
    rollback_modpack_files(committed)
        .err()
        .map_or(message.clone(), |rollback| {
            format!("{}; rollback failed: {}", message, rollback)
        })
}

fn commit_modpack_files(
    game_path: &Path,
    staged_root: &Path,
    relative_paths: &[String],
    unique: u128,
) -> Result<Vec<CommittedModpackFile>, String> {
    let mut committed = Vec::new();
    for (index, relative) in relative_paths.iter().enumerate() {
        let staged = safe_join(staged_root, Path::new(relative))
            .map_err(|error| modpack_commit_error(error, &committed))?;
        if !staged.is_file() {
            let error = format!("Staged modpack file is missing: {}", relative);
            let rollback = rollback_modpack_files(&committed).err();
            return Err(rollback.map_or(error.clone(), |r| {
                format!("{}; rollback failed: {}", error, r)
            }));
        }
        let destination = safe_join(game_path, Path::new(relative))
            .map_err(|error| modpack_commit_error(error, &committed))?;
        let parent = destination.parent().ok_or_else(|| {
            modpack_commit_error(
                format!("Invalid modpack destination: {}", relative),
                &committed,
            )
        })?;
        fs::create_dir_all(parent).map_err(|e| modpack_commit_error(e.to_string(), &committed))?;
        let backup = if destination.exists() {
            let metadata = fs::symlink_metadata(&destination)
                .map_err(|e| modpack_commit_error(e.to_string(), &committed))?;
            if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
                let error = format!("Refusing to replace non-regular file: {}", relative);
                let rollback = rollback_modpack_files(&committed).err();
                return Err(rollback.map_or(error.clone(), |r| {
                    format!("{}; rollback failed: {}", error, r)
                }));
            }
            let file_name = destination
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(|| {
                    modpack_commit_error(
                        format!("Invalid modpack filename: {}", relative),
                        &committed,
                    )
                })?;
            let backup = parent.join(format!(".{}.{}.{}.chillbackup", file_name, unique, index));
            if backup.exists() {
                let error = format!("Backup path already exists: {}", backup.display());
                let rollback = rollback_modpack_files(&committed).err();
                return Err(rollback.map_or(error.clone(), |r| {
                    format!("{}; rollback failed: {}", error, r)
                }));
            }
            fs::rename(&destination, &backup).map_err(|e| {
                modpack_commit_error(
                    format!("Failed to preserve {}: {}", relative, e),
                    &committed,
                )
            })?;
            Some(backup)
        } else {
            None
        };

        if let Err(error) = fs::rename(&staged, &destination) {
            if let Some(backup) = &backup {
                let _ = fs::rename(backup, &destination);
            }
            let message = format!("Failed to commit {}: {}", relative, error);
            let rollback = rollback_modpack_files(&committed).err();
            return Err(rollback.map_or(message.clone(), |r| {
                format!("{}; rollback failed: {}", message, r)
            }));
        }
        committed.push(CommittedModpackFile {
            destination,
            backup,
        });
    }
    Ok(committed)
}

fn finish_modpack_commit(committed: &[CommittedModpackFile]) -> Result<(), String> {
    let mut errors = Vec::new();
    for file in committed {
        if let Some(backup) = &file.backup {
            if let Err(error) = fs::remove_file(backup) {
                errors.push(format!("failed to remove {}: {}", backup.display(), error));
            }
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "Commit completed, but backup cleanup failed: {}",
            errors.join("; ")
        ))
    }
}

fn set_modpack_enabled(
    game_path: &Path,
    record: &mut ModpackRecord,
    enabled: bool,
) -> Result<bool, String> {
    if record.enabled == enabled {
        return Ok(false);
    }

    let mut moves: Vec<(usize, String, String, PathBuf, PathBuf)> = Vec::new();
    for (index, relative) in record.files.iter().enumerate() {
        let new_relative = if enabled && relative.ends_with(".jar.disabled") {
            relative.trim_end_matches(".disabled").to_string()
        } else if !enabled && relative.ends_with(".jar") {
            format!("{}.disabled", relative)
        } else {
            continue;
        };
        let source = safe_join(game_path, Path::new(relative))?;
        if !source.is_file() {
            continue;
        }
        let target = safe_join(game_path, Path::new(&new_relative))?;
        if target.exists() {
            return Err(format!(
                "Cannot toggle modpack because the target already exists: {}",
                new_relative
            ));
        }
        moves.push((index, relative.clone(), new_relative, source, target));
    }

    let mut completed: Vec<(PathBuf, PathBuf)> = Vec::new();
    for (_, _, _, source, target) in &moves {
        if let Err(error) = fs::rename(source, target) {
            for (old, new) in completed.iter().rev() {
                let _ = fs::rename(new, old);
            }
            return Err(format!(
                "Failed to toggle modpack file {}: {}",
                source.display(),
                error
            ));
        }
        completed.push((source.clone(), target.clone()));
    }

    for (index, old_relative, new_relative, _, _) in moves {
        record.files[index] = new_relative.clone();
        if let Some(hash) = record.file_hashes.remove(&old_relative) {
            record.file_hashes.insert(new_relative, hash);
        }
    }
    record.enabled = enabled;
    Ok(true)
}

#[derive(Debug, Deserialize)]
struct ModrinthIndexHashes {
    sha1: String,
    sha512: String,
}

#[derive(Debug, Deserialize)]
struct ModrinthIndex {
    #[serde(default)]
    name: String,
    #[serde(rename = "versionId", default)]
    version_id: String,
    summary: Option<String>,
    #[serde(default)]
    files: Vec<ModrinthIndexFile>,
    #[serde(default)]
    dependencies: std::collections::HashMap<String, serde_json::Value>,
}

fn safe_relative_path(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path
            .components()
            .all(|component| matches!(component, std::path::Component::Normal(_)))
        && !path.to_string_lossy().contains(':')
}

fn safe_join(base: &Path, relative: &Path) -> Result<PathBuf, String> {
    if !safe_relative_path(relative) {
        return Err(format!("Unsafe relative path: {}", relative.display()));
    }
    let mut joined = base.to_path_buf();
    for component in relative.components() {
        let std::path::Component::Normal(part) = component else {
            return Err(format!("Unsafe relative path: {}", relative.display()));
        };
        joined.push(part);
        if let Ok(metadata) = fs::symlink_metadata(&joined) {
            if metadata.file_type().is_symlink() {
                return Err(format!(
                    "Refusing to follow a symbolic link: {}",
                    joined.display()
                ));
            }
        }
    }
    Ok(joined)
}

fn validated_game_path(game_dir: &str, create: bool) -> Result<PathBuf, String> {
    crate::path_safety::game_directory(game_dir, create).map_err(|error| error.to_string())
}

fn ensure_child_directory(base: &Path, components: &[&str]) -> Result<PathBuf, String> {
    let mut current = base.to_path_buf();
    for component in components {
        current.push(component);
        match fs::symlink_metadata(&current) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() || !metadata.file_type().is_dir() {
                    return Err(format!(
                        "Refusing to use a non-regular content directory: {}",
                        current.display()
                    ));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir(&current).map_err(|error| {
                    format!("Failed to create {}: {}", current.display(), error)
                })?;
            }
            Err(error) => {
                return Err(format!(
                    "Failed to inspect {}: {}",
                    current.display(),
                    error
                ));
            }
        }
    }
    Ok(current)
}

fn trusted_content_url(raw: &str) -> Option<reqwest::Url> {
    let parsed = reqwest::Url::parse(raw).ok()?;
    if parsed.scheme() != "https" {
        return None;
    }
    let host = parsed.host_str()?;
    let trusted = curseforge_url(&parsed)
        || host == "cdn.modrinth.com"
        || host.ends_with(".modrinth.com")
        || host == "edge.forgecdn.net"
        || host.ends_with(".forgecdn.net")
        || host == "mediafilez.forgecdn.net";
    trusted.then_some(parsed)
}

fn curseforge_url(url: &reqwest::Url) -> bool {
    let Some(ids) = url.path().strip_prefix("/mirror/v1/curseforge/download/") else {
        return false;
    };
    let parts: Vec<_> = ids.split('/').collect();
    url.scheme() == "https"
        && url.host_str() == Some("download.chillpaiper.ru")
        && url.username().is_empty()
        && url.password().is_none()
        && url.port_or_known_default() == Some(443)
        && url.query().is_none()
        && parts.len() == 2
        && parts
            .iter()
            .all(|id| id.parse::<u32>().is_ok_and(|n| n > 0))
}

struct TemporaryFile(PathBuf);

impl Drop for TemporaryFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

struct StreamedFile {
    size: u64,
    sha1: String,
    sha512: String,
}

async fn response_to_hashed_file(
    response: reqwest::Response,
    destination: &Path,
    limit: u64,
    progress: Option<StreamProgress<'_>>,
) -> Result<StreamedFile, String> {
    let total_hint = response.content_length();
    if total_hint.is_some_and(|length| length > limit) {
        return Err(format!("Response exceeds {} byte limit", limit));
    }
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let file = fs::File::options()
        .write(true)
        .create_new(true)
        .open(destination)
        .map_err(|e| format!("Failed to create {}: {}", destination.display(), e))?;
    let mut writer = std::io::BufWriter::new(file);
    let mut sha1 = Sha1::new();
    let mut sha512 = Sha512::new();
    let mut total = 0u64;
    let mut stream = response.bytes_stream();
    let mut last_progress_emit = std::time::Instant::now();
    if let Some(info) = progress.as_ref() {
        info.reporter.emit(
            info.phase,
            info.message,
            0,
            total_hint,
            Some(info.files_done),
            Some(info.files_total),
            Some(info.current_file.to_string()),
        );
    }
    let result = async {
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| format!("Download stream error: {}", e))?;
            total = total
                .checked_add(chunk.len() as u64)
                .ok_or_else(|| "Download size overflow".to_string())?;
            if total > limit {
                return Err(format!("Response exceeds {} byte limit", limit));
            }
            writer.write_all(&chunk).map_err(|e| e.to_string())?;
            sha1.update(&chunk);
            sha512.update(&chunk);
            if let Some(info) = progress.as_ref() {
                let finished = total_hint.is_some_and(|expected| total >= expected);
                if finished || last_progress_emit.elapsed() >= std::time::Duration::from_millis(80)
                {
                    info.reporter.emit(
                        info.phase,
                        info.message,
                        total,
                        total_hint,
                        Some(info.files_done),
                        Some(info.files_total),
                        Some(info.current_file.to_string()),
                    );
                    last_progress_emit = std::time::Instant::now();
                }
            }
        }
        writer.flush().map_err(|e| e.to_string())?;
        writer.get_ref().sync_all().map_err(|e| e.to_string())?;
        if let Some(info) = progress.as_ref() {
            info.reporter.emit(
                info.phase,
                info.message,
                total,
                total_hint.or(Some(total)),
                Some(info.files_done),
                Some(info.files_total),
                Some(info.current_file.to_string()),
            );
        }
        Ok(StreamedFile {
            size: total,
            sha1: hex::encode(sha1.finalize()),
            sha512: hex::encode(sha512.finalize()),
        })
    }
    .await;
    drop(writer);
    if result.is_err() {
        let _ = fs::remove_file(destination);
    }
    result
}

fn copy_archive_entry_limited<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    extracted_total: &mut u64,
) -> Result<u64, String> {
    let mut file_total = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = reader.read(&mut buffer).map_err(|e| e.to_string())?;
        if read == 0 {
            break;
        }
        file_total = file_total
            .checked_add(read as u64)
            .ok_or_else(|| "Archive entry size overflow".to_string())?;
        *extracted_total = extracted_total
            .checked_add(read as u64)
            .ok_or_else(|| "Archive size overflow".to_string())?;
        if file_total > MAX_ARCHIVE_ENTRY_SIZE || *extracted_total > MAX_EXTRACTED_SIZE {
            return Err("Archive exceeds safe extraction limits".to_string());
        }
        writer
            .write_all(&buffer[..read])
            .map_err(|e| e.to_string())?;
    }
    Ok(file_total)
}

pub fn extract_loader_from_dependencies(
    deps: &std::collections::HashMap<String, serde_json::Value>,
) -> Option<String> {
    for k in deps.keys() {
        let l = k.to_lowercase();
        if l.contains("neoforge") || l.contains("neo-forge") {
            return Some("neoforge".to_string());
        }
        if l.contains("fabric") || l.contains("quilt") {
            return Some("fabric".to_string());
        }
        if l.contains("forge") {
            return Some("forge".to_string());
        }
    }
    None
}

pub fn detect_mrpack_loader(path: &Path) -> Option<String> {
    if let Ok(file) = fs::File::open(path) {
        if let Ok(mut archive) = zip::ZipArchive::new(file) {
            if let Ok(mut index_file) = archive.by_name("modrinth.index.json") {
                let mut content = String::new();
                if index_file.read_to_string(&mut content).is_ok() {
                    if let Ok(index) = serde_json::from_str::<ModrinthIndex>(&content) {
                        return extract_loader_from_dependencies(&index.dependencies);
                    }
                }
            }
        }
    }
    None
}

/// Normalizes content type to a canonical category: "mods", "shaders", "resourcepacks", "maps", or "modpacks".
pub fn normalize_content_type(content_type: Option<&str>) -> &'static str {
    match content_type.map(|s| s.trim().to_lowercase()).as_deref() {
        Some("shader") | Some("shaders") | Some("shaderpack") | Some("shaderpacks") => "shaders",
        Some("resourcepack")
        | Some("resourcepacks")
        | Some("textures")
        | Some("texturepack")
        | Some("texturepacks") => "resourcepacks",
        Some("map") | Some("maps") | Some("world") | Some("worlds") | Some("saves") => "maps",
        Some("modpack") | Some("modpacks") => "modpacks",
        Some("plugin") | Some("plugins") => "plugins",
        _ => "mods",
    }
}

/// Validates game_dir and resolves folder path safely against path traversal.
pub fn resolve_content_dir(
    game_dir: &str,
    content_type: Option<&str>,
    subfolder: Option<&str>,
) -> Result<PathBuf, String> {
    let p = validated_game_path(game_dir, true)?;

    let category = normalize_content_type(content_type);
    match category {
        "shaders" => ensure_child_directory(&p, &["shaderpacks"]),
        "resourcepacks" => ensure_child_directory(&p, &["resourcepacks"]),
        "maps" => ensure_child_directory(&p, &["saves"]),
        "modpacks" => ensure_child_directory(&p, &["modpacks"]),
        "plugins" => {
            let id = subfolder.ok_or("Choose a server before managing plugins")?;
            let (engine, _) = crate::server::validate_server_id(id)?;
            if engine == "vanilla" {
                return Err("Vanilla does not load Bukkit plugins".into());
            }
            ensure_child_directory(&p, &["servers", id, "plugins"])
        }
        _ => {
            if let Some(sub) = subfolder {
                let sub_trimmed = sub.trim();
                if !sub_trimmed.is_empty() {
                    if sub_trimmed.contains("..")
                        || sub_trimmed.contains('/')
                        || sub_trimmed.contains('\\')
                        || sub_trimmed.contains(':')
                    {
                        return Err("Invalid subfolder name".to_string());
                    }
                    // Isolated folder per version
                    return ensure_child_directory(&p, &["version_mods", sub_trimmed]);
                }
            }
            // Default global mods folder
            ensure_child_directory(&p, &["mods"])
        }
    }
}

/// Backward compatibility wrapper for resolving mods directory.
#[allow(dead_code)]
pub fn resolve_mods_dir(game_dir: &str, subfolder: Option<&str>) -> Result<PathBuf, String> {
    resolve_content_dir(game_dir, Some("mods"), subfolder)
}

/// Validates a filename against path traversal and ensures acceptable characters.
pub fn validate_filename<'a>(
    filename: &'a str,
    content_type: Option<&str>,
) -> Result<&'a str, String> {
    let trimmed = filename.trim();
    if trimmed.is_empty() {
        return Err("Filename cannot be empty".to_string());
    }
    if trimmed.contains("..") || trimmed.contains('/') || trimmed.contains('\\') {
        return Err("Path traversal characters not allowed in filename".to_string());
    }

    let category = normalize_content_type(content_type);
    match category {
        "mods" | "plugins" => {
            if !trimmed.ends_with(".jar") && !trimmed.ends_with(".jar.disabled") {
                return Err("Mod file must have .jar or .jar.disabled extension".to_string());
            }
        }
        "shaders" | "resourcepacks" => {
            if !trimmed.ends_with(".zip") && !trimmed.ends_with(".zip.disabled") {
                return Err("File must have .zip or .zip.disabled extension".to_string());
            }
        }
        "maps" => {
            if trimmed.contains(':')
                || trimmed.contains('*')
                || trimmed.contains('?')
                || trimmed.contains('"')
                || trimmed.contains('<')
                || trimmed.contains('>')
                || trimmed.contains('|')
            {
                return Err("Filename contains illegal characters".to_string());
            }
        }
        "modpacks" => {
            if trimmed.contains(':')
                || trimmed.contains('*')
                || trimmed.contains('?')
                || trimmed.contains('"')
                || trimmed.contains('<')
                || trimmed.contains('>')
                || trimmed.contains('|')
            {
                return Err("Modpack name contains illegal characters".to_string());
            }
        }
        _ => {}
    }
    Ok(trimmed)
}

/// Recursively calculates directory size with a depth and file limit to avoid blocking.
fn calculate_dir_size(path: &Path, current_depth: usize) -> u64 {
    if current_depth > 12 {
        return 0;
    }
    let mut total: u64 = 0;
    if let Ok(entries) = fs::read_dir(path) {
        for entry in entries.flatten() {
            if let Ok(ft) = entry.file_type() {
                if ft.is_file() {
                    if let Ok(meta) = entry.metadata() {
                        total += meta.len();
                    }
                } else if ft.is_dir() {
                    total += calculate_dir_size(&entry.path(), current_depth + 1);
                }
            }
        }
    }
    total
}

const MAX_MODPACK_MANIFEST_SIZE: u64 = 4 * 1024 * 1024;
const MAX_INSTALLED_MODPACKS: usize = 1_000;
const MAX_TRACKED_MODPACK_FILES: usize = 100_000;

fn validate_modpack_records(records: &[ModpackRecord]) -> Result<(), String> {
    if records.len() > MAX_INSTALLED_MODPACKS {
        return Err("Installed modpack manifest contains too many records".to_string());
    }

    let mut total_files = 0usize;
    let mut ids = HashSet::new();
    for record in records {
        for (label, value, maximum) in [
            ("id", record.id.as_str(), 512usize),
            ("name", record.name.as_str(), 1_024usize),
            ("version", record.version.as_str(), 512usize),
        ] {
            if value.is_empty() || value.len() > maximum || value.chars().any(char::is_control) {
                return Err(format!("Installed modpack has an invalid {}", label));
            }
        }
        if !ids.insert(record.id.as_str()) {
            return Err(format!("Duplicate installed modpack id: {}", record.id));
        }
        if let Some(loader) = record.loader.as_deref() {
            if !matches!(loader, "fabric" | "forge" | "neoforge" | "quilt") {
                return Err(format!(
                    "Installed modpack has an invalid loader: {}",
                    loader
                ));
            }
        }

        total_files = total_files
            .checked_add(record.files.len())
            .ok_or_else(|| "Installed modpack file count overflow".to_string())?;
        if total_files > MAX_TRACKED_MODPACK_FILES {
            return Err("Installed modpack manifest tracks too many files".to_string());
        }

        let mut files = HashSet::new();
        for relative in &record.files {
            if relative.len() > 1_024 || !safe_relative_path(Path::new(relative)) {
                return Err(format!(
                    "Installed modpack contains an unsafe path: {}",
                    relative
                ));
            }
            if !files.insert(relative.as_str()) {
                return Err(format!(
                    "Installed modpack contains a duplicate path: {}",
                    relative
                ));
            }
        }
        for (relative, hash) in &record.file_hashes {
            if !files.contains(relative.as_str())
                || hash.len() != 128
                || !hash.bytes().all(|byte| byte.is_ascii_hexdigit())
            {
                return Err(format!(
                    "Installed modpack contains invalid ownership data: {}",
                    relative
                ));
            }
        }
    }
    Ok(())
}

/// Reads installed modpacks database from `<game_dir>/installed_modpacks.json`.
fn load_installed_modpacks(game_dir: &Path) -> Result<Vec<ModpackRecord>, String> {
    let manifest_path = game_dir.join("installed_modpacks.json");
    let metadata = match fs::symlink_metadata(&manifest_path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(format!("Failed to inspect installed modpacks: {}", error));
        }
    };
    if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
        return Err("Installed modpack manifest is not a regular file".to_string());
    }
    if metadata.len() > MAX_MODPACK_MANIFEST_SIZE {
        return Err("Installed modpack manifest is too large".to_string());
    }

    let file = fs::File::open(&manifest_path)
        .map_err(|error| format!("Failed to open installed modpacks: {}", error))?;
    let mut data = Vec::with_capacity(metadata.len() as usize);
    file.take(MAX_MODPACK_MANIFEST_SIZE + 1)
        .read_to_end(&mut data)
        .map_err(|error| format!("Failed to read installed modpacks: {}", error))?;
    if data.len() as u64 > MAX_MODPACK_MANIFEST_SIZE {
        return Err("Installed modpack manifest is too large".to_string());
    }
    let records: Vec<ModpackRecord> = serde_json::from_slice(&data)
        .map_err(|error| format!("Installed modpack manifest is invalid: {}", error))?;
    validate_modpack_records(&records)?;
    Ok(records)
}

/// Saves installed modpacks database to `<game_dir>/installed_modpacks.json`.
fn save_installed_modpacks(game_dir: &Path, records: &[ModpackRecord]) -> Result<(), String> {
    validate_modpack_records(records)?;
    let manifest_path = game_dir.join("installed_modpacks.json");
    let parent_metadata = fs::symlink_metadata(game_dir)
        .map_err(|error| format!("Failed to inspect game directory: {}", error))?;
    if parent_metadata.file_type().is_symlink() || !parent_metadata.file_type().is_dir() {
        return Err("Game directory is not a regular directory".to_string());
    }
    let existing = match fs::symlink_metadata(&manifest_path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
                return Err("Refusing to replace a non-regular modpack manifest".to_string());
            }
            true
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => return Err(format!("Failed to inspect installed modpacks: {}", error)),
    };

    let json = serde_json::to_vec_pretty(records).map_err(|error| error.to_string())?;
    if json.len() as u64 > MAX_MODPACK_MANIFEST_SIZE {
        return Err("Installed modpack manifest is too large".to_string());
    }
    let unique = uuid::Uuid::new_v4().simple().to_string();
    let temporary = game_dir.join(format!(".installed_modpacks.{}.tmp", unique));
    let backup = game_dir.join(format!(".installed_modpacks.{}.bak", unique));
    let _temporary_guard = TemporaryFile(temporary.clone());
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(|error| format!("Failed to stage installed modpacks: {}", error))?;
    file.write_all(&json)
        .and_then(|_| file.flush())
        .and_then(|_| file.sync_all())
        .map_err(|error| format!("Failed to stage installed modpacks: {}", error))?;
    drop(file);

    if existing {
        fs::rename(&manifest_path, &backup)
            .map_err(|error| format!("Failed to preserve installed modpacks: {}", error))?;
    }
    if let Err(error) = fs::rename(&temporary, &manifest_path) {
        let restore_error = if existing {
            fs::rename(&backup, &manifest_path).err()
        } else {
            None
        };
        return Err(restore_error.map_or_else(
            || format!("Failed to save installed modpacks: {}", error),
            |restore| {
                format!(
                "Failed to save installed modpacks: {}; failed to restore previous manifest: {}",
                error, restore
            )
            },
        ));
    }
    if existing {
        if let Err(error) = fs::remove_file(&backup) {
            eprintln!(
                "Failed to remove obsolete modpack manifest backup {}: {}",
                backup.display(),
                error
            );
        }
    }
    Ok(())
}

/// Lists all items in the specified directory (mods, shaders, resourcepacks, maps, or modpacks).
/// For mods: excludes any mod files that belong to installed modpacks, keeping the personal mods list clean!
#[tauri::command]
pub async fn list_mods(
    game_dir: String,
    subfolder: Option<String>,
    content_type: Option<String>,
) -> Result<Vec<ModFile>, String> {
    let game_path = validated_game_path(&game_dir, true)?;
    let target_dir = resolve_content_dir(&game_dir, content_type.as_deref(), subfolder.as_deref())?;
    let category = normalize_content_type(content_type.as_deref());

    let content_meta = load_content_meta(&target_dir);

    if category == "modpacks" {
        let records = load_installed_modpacks(&game_path)?;
        let mut list = Vec::new();
        for r in &records {
            let display_name = if r.version.is_empty() || r.name.contains(&r.version) {
                r.name.clone()
            } else {
                format!("{} ({})", r.name, r.version)
            };

            let loader = r.loader.clone().or_else(|| {
                for f in &r.files {
                    let l = f.to_lowercase();
                    if l.contains("neoforge") || l.contains("neo-forge") {
                        return Some("neoforge".to_string());
                    }
                    if l.contains("fabric") || l.contains("quilt") {
                        return Some("fabric".to_string());
                    }
                    if l.contains("forge") {
                        return Some("forge".to_string());
                    }
                }
                None
            });

            let filename = format!("{}.modpack", r.id);
            let meta = content_meta
                .get(&meta_key_for_filename(&filename))
                .cloned()
                .or_else(|| {
                    if r.id.starts_with("curseforge-") {
                        Some(ContentMetaEntry {
                            source: "curseforge".to_string(),
                            project_id: Some(format!("cf:{}", r.id.trim_start_matches("curseforge-"))),
                            slug: None,
                            title: Some(r.name.clone()),
                            author: None,
                            description: r.summary.clone(),
                            icon_url: None,
                            downloads: None,
                            category: None,
                            website: None,
                        })
                    } else {
                        None
                    }
                });

            list.push(ModFile {
                filename,
                name: display_name,
                enabled: r.enabled,
                size: r.total_size,
                modified: r.installed_at,
                loader,
                meta,
            });
        }

        // Also check modpacks/ directory for standalone .mrpack files
        if target_dir.is_dir() {
            if let Ok(entries) = fs::read_dir(&target_dir) {
                for entry in entries.flatten() {
                    if let Ok(ft) = entry.file_type() {
                        if ft.is_file() {
                            let fn_str = entry.file_name().to_string_lossy().to_string();
                            if fn_str.ends_with(".mrpack") || fn_str.ends_with(".mrpack.disabled") {
                                let is_disabled = fn_str.ends_with(".disabled");
                                let base_name = if is_disabled {
                                    fn_str
                                        .trim_end_matches(".disabled")
                                        .trim_end_matches(".mrpack")
                                        .to_string()
                                } else {
                                    fn_str.trim_end_matches(".mrpack").to_string()
                                };
                                if !records
                                    .iter()
                                    .any(|r| r.id == base_name || r.name == base_name)
                                {
                                    let meta = entry.metadata().ok();
                                    let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
                                    let modified = meta
                                        .and_then(|m| m.modified().ok())
                                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                                        .map(|d| d.as_secs())
                                        .unwrap_or(0);

                                    let loader = detect_mrpack_loader(&entry.path());
                                    let saved_meta = content_meta.get(&meta_key_for_filename(&fn_str)).cloned();

                                    list.push(ModFile {
                                        filename: fn_str,
                                        name: base_name.replace(['_', '-'], " "),
                                        enabled: !is_disabled,
                                        size,
                                        modified,
                                        loader,
                                        meta: saved_meta,
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }

        list.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        return Ok(list);
    }

    if !target_dir.exists() {
        return Ok(Vec::new());
    }

    // Build set of modpack-managed files to exclude from the personal mods tab
    let mut modpack_mod_files = HashSet::new();
    if category == "mods" {
        let modpacks = load_installed_modpacks(&game_path)?;
        for mp in modpacks {
            for rel in mp.files {
                if let Some(fn_os) = Path::new(&rel).file_name() {
                    let fn_str = fn_os.to_string_lossy().to_string();
                    modpack_mod_files.insert(fn_str.clone());
                    if fn_str.ends_with(".jar") {
                        modpack_mod_files.insert(format!("{}.disabled", fn_str));
                    } else if fn_str.ends_with(".jar.disabled") {
                        modpack_mod_files.insert(fn_str.trim_end_matches(".disabled").to_string());
                    }
                }
            }
        }
    }

    let read_dir =
        fs::read_dir(&target_dir).map_err(|e| format!("Failed to read directory: {}", e))?;

    if category == "maps" {
        let mut map: std::collections::HashMap<String, ModFile> = std::collections::HashMap::new();
        for entry_res in read_dir {
            let entry = match entry_res {
                Ok(e) => e,
                Err(_) => continue,
            };
            let ft = match entry.file_type() {
                Ok(ft) => ft,
                Err(_) => continue,
            };

            let filename = entry.file_name().to_string_lossy().to_string();
            if filename.starts_with('.') {
                continue;
            }

            let (clean_name, is_enabled) = if ft.is_dir() {
                let is_disabled = filename.ends_with(".disabled");
                let clean = if is_disabled {
                    filename.trim_end_matches(".disabled").to_string()
                } else {
                    filename.clone()
                };
                (clean, !is_disabled)
            } else if ft.is_file()
                && (filename.ends_with(".zip") || filename.ends_with(".zip.disabled"))
            {
                let is_disabled = filename.ends_with(".zip.disabled");
                let clean = if is_disabled {
                    filename
                        .trim_end_matches(".disabled")
                        .trim_end_matches(".zip")
                        .to_string()
                } else {
                    filename.trim_end_matches(".zip").to_string()
                };
                (clean, !is_disabled)
            } else {
                continue;
            };

            let (size, modified) = if ft.is_dir() {
                let dir_size = calculate_dir_size(&entry.path(), 0);
                let mod_time = entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .and_then(|t| {
                        t.duration_since(std::time::UNIX_EPOCH)
                            .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))
                    })
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                (dir_size, mod_time)
            } else {
                let meta = entry.metadata().ok();
                let fsize = meta.as_ref().map(|m| m.len()).unwrap_or(0);
                let mod_time = meta
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                (fsize, mod_time)
            };

            let saved_meta = content_meta.get(&meta_key_for_filename(&filename)).cloned();
            let item = ModFile {
                filename,
                name: clean_name.clone(),
                enabled: is_enabled,
                size,
                modified,
                loader: None,
                meta: saved_meta,
            };

            let key = clean_name.to_lowercase();
            match map.entry(key) {
                std::collections::hash_map::Entry::Vacant(v) => {
                    v.insert(item);
                }
                std::collections::hash_map::Entry::Occupied(mut o) => {
                    if is_enabled && !o.get().enabled {
                        o.insert(item);
                    }
                }
            }
        }
        let mut list: Vec<ModFile> = map.into_values().collect();
        list.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        return Ok(list);
    }

    let mut map: std::collections::HashMap<String, ModFile> = std::collections::HashMap::new();

    for entry_res in read_dir {
        let entry = match entry_res {
            Ok(e) => e,
            Err(_) => continue,
        };

        let file_type = match entry.file_type() {
            Ok(ft) => ft,
            Err(_) => continue,
        };

        if !file_type.is_file() {
            continue;
        }

        let filename = entry.file_name().to_string_lossy().to_string();

        // Exclude modpack files from the personal mods tab
        if category == "mods" && modpack_mod_files.contains(&filename) {
            continue;
        }

        let (is_enabled, is_disabled) = if matches!(category, "mods" | "plugins") {
            (
                filename.ends_with(".jar"),
                filename.ends_with(".jar.disabled"),
            )
        } else {
            (
                filename.ends_with(".zip"),
                filename.ends_with(".zip.disabled"),
            )
        };

        if !is_enabled && !is_disabled {
            continue;
        }

        let clean_name = if matches!(category, "mods" | "plugins") {
            if is_disabled {
                filename
                    .trim_end_matches(".disabled")
                    .trim_end_matches(".jar")
                    .to_string()
            } else {
                filename.trim_end_matches(".jar").to_string()
            }
        } else {
            if is_disabled {
                filename
                    .trim_end_matches(".disabled")
                    .trim_end_matches(".zip")
                    .to_string()
            } else {
                filename.trim_end_matches(".zip").to_string()
            }
        };

        let metadata = entry.metadata().ok();
        let size = metadata.as_ref().map(|m| m.len()).unwrap_or(0);
        let modified = metadata
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);

        let loader = if category == "mods" {
            detect_mod_loader(&entry.path(), &filename)
        } else {
            None
        };

        let saved_meta = content_meta.get(&meta_key_for_filename(&filename)).cloned();
        let mod_item = ModFile {
            filename,
            name: clean_name.clone(),
            enabled: is_enabled,
            size,
            modified,
            loader,
            meta: saved_meta,
        };

        let key = clean_name.to_lowercase();
        match map.entry(key) {
            std::collections::hash_map::Entry::Vacant(v) => {
                v.insert(mod_item);
            }
            std::collections::hash_map::Entry::Occupied(mut o) => {
                // If the new item is enabled (.jar/.zip) while the existing one is disabled, prioritize enabled!
                if is_enabled && !o.get().enabled {
                    o.insert(mod_item);
                }
            }
        }
    }

    let mut list: Vec<ModFile> = map.into_values().collect();
    list.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok(list)
}

/// Toggles a file, map directory, or modpack between enabled and disabled state.
#[tauri::command]
pub async fn toggle_mod(
    game_dir: String,
    filename: String,
    subfolder: Option<String>,
    content_type: Option<String>,
) -> Result<bool, String> {
    let category = normalize_content_type(content_type.as_deref());
    let game_path = validated_game_path(&game_dir, true)?;

    // ── Modpack toggle (disables or enables all mods belonging to this modpack) ────
    if category == "modpacks" {
        let valid_name = validate_filename(&filename, Some("modpacks"))?;
        let id = valid_name.trim_end_matches(".modpack");
        let mut records = load_installed_modpacks(&game_path)?;
        if let Some(pos) = records.iter().position(|r| r.id == id || r.name == id) {
            let now_enabled = !records[pos].enabled;
            let previous = records[pos].clone();
            set_modpack_enabled(&game_path, &mut records[pos], now_enabled)?;

            if let Err(error) = save_installed_modpacks(&game_path, &records) {
                let rollback =
                    set_modpack_enabled(&game_path, &mut records[pos], previous.enabled).err();
                return Err(rollback.map_or(error.clone(), |rollback| {
                    format!("{}; rollback failed: {}", error, rollback)
                }));
            }
            return Ok(now_enabled);
        }

        // Check if standalone .mrpack or .mrpack.disabled in modpacks/
        let modpacks_dir = resolve_content_dir(&game_dir, Some("modpacks"), None)?;
        let item_path = modpacks_dir.join(valid_name);
        if item_path.is_file() {
            let (new_name, now_enabled) = if valid_name.ends_with(".disabled") {
                (valid_name.trim_end_matches(".disabled").to_string(), true)
            } else {
                (format!("{}.disabled", valid_name), false)
            };
            let target_path = modpacks_dir.join(&new_name);
            if target_path.exists() {
                return Err(format!(
                    "Cannot toggle modpack because {} already exists",
                    new_name
                ));
            }
            fs::rename(&item_path, &target_path)
                .map_err(|e| format!("Failed to rename modpack file: {}", e))?;
            return Ok(now_enabled);
        }

        return Err(format!("Modpack not found: {}", valid_name));
    }

    let valid_name = validate_filename(&filename, content_type.as_deref())?;
    let target_dir = resolve_content_dir(&game_dir, content_type.as_deref(), subfolder.as_deref())?;

    let current_path = target_dir.join(valid_name);
    if !current_path.exists() {
        return Err(format!("Item does not exist: {}", valid_name));
    }

    let (new_name, now_enabled) = if category == "maps" {
        if valid_name.ends_with(".disabled") {
            (valid_name.trim_end_matches(".disabled").to_string(), true)
        } else {
            (format!("{}.disabled", valid_name), false)
        }
    } else if category == "mods" {
        if valid_name.ends_with(".jar") {
            (format!("{}.disabled", valid_name), false)
        } else if valid_name.ends_with(".jar.disabled") {
            (valid_name.trim_end_matches(".disabled").to_string(), true)
        } else {
            return Err("Unsupported file format for toggling".to_string());
        }
    } else {
        if valid_name.ends_with(".zip") {
            (format!("{}.disabled", valid_name), false)
        } else if valid_name.ends_with(".zip.disabled") {
            (valid_name.trim_end_matches(".disabled").to_string(), true)
        } else {
            return Err("Unsupported file format for toggling".to_string());
        }
    };

    let target_path = target_dir.join(&new_name);
    if target_path.exists() {
        return Err(format!(
            "Cannot toggle item because {} already exists",
            new_name
        ));
    }

    fs::rename(&current_path, &target_path).map_err(|e| format!("Failed to rename: {}", e))?;

    Ok(now_enabled)
}

/// Toggles all files/mods in a category (or globally across mods, shaders, resourcepacks, maps, modpacks)
/// to enabled (true) or disabled (false). Returns the number of files toggled.
#[tauri::command]
pub async fn toggle_all_mods(
    game_dir: String,
    content_type: Option<String>,
    subfolder: Option<String>,
    enable: bool,
) -> Result<u32, String> {
    let mut count = 0;
    let categories: Vec<&str> = match content_type.as_deref() {
        Some("all") => vec!["mods", "shaders", "resourcepacks", "maps", "modpacks"],
        Some(ct) => vec![normalize_content_type(Some(ct))],
        None => vec!["mods", "shaders", "resourcepacks", "maps", "modpacks"],
    };

    let game_path = validated_game_path(&game_dir, true)?;

    for cat in categories {
        if cat == "modpacks" {
            let mut records = load_installed_modpacks(&game_path)?;
            let previous_records = records.clone();
            let mut changed = false;

            for index in 0..records.len() {
                match set_modpack_enabled(&game_path, &mut records[index], enable) {
                    Ok(true) => {
                        changed = true;
                        count += 1;
                    }
                    Ok(false) => {}
                    Err(error) => {
                        let mut rollback_errors = Vec::new();
                        for rollback_index in (0..index).rev() {
                            let previous = previous_records[rollback_index].enabled;
                            if records[rollback_index].enabled != previous {
                                if let Err(rollback) = set_modpack_enabled(
                                    &game_path,
                                    &mut records[rollback_index],
                                    previous,
                                ) {
                                    rollback_errors.push(rollback);
                                }
                            }
                        }
                        return Err(if rollback_errors.is_empty() {
                            error
                        } else {
                            format!("{}; rollback failed: {}", error, rollback_errors.join("; "))
                        });
                    }
                }
            }

            if changed {
                if let Err(error) = save_installed_modpacks(&game_path, &records) {
                    let mut rollback_errors = Vec::new();
                    for (record, previous) in records.iter_mut().zip(&previous_records).rev() {
                        if record.enabled != previous.enabled {
                            if let Err(rollback) =
                                set_modpack_enabled(&game_path, record, previous.enabled)
                            {
                                rollback_errors.push(rollback);
                            }
                        }
                    }
                    return Err(if rollback_errors.is_empty() {
                        error
                    } else {
                        format!("{}; rollback failed: {}", error, rollback_errors.join("; "))
                    });
                }
            }

            // Also check modpacks/ directory for standalone .mrpack files
            let modpacks_dir = ensure_child_directory(&game_path, &["modpacks"])?;
            if modpacks_dir.is_dir() {
                if let Ok(entries) = fs::read_dir(&modpacks_dir) {
                    for entry in entries.flatten() {
                        if let Ok(ft) = entry.file_type() {
                            if ft.is_file() {
                                let fn_str = entry.file_name().to_string_lossy().to_string();
                                let (target_name, should_rename) =
                                    if enable && fn_str.ends_with(".mrpack.disabled") {
                                        (fn_str.trim_end_matches(".disabled").to_string(), true)
                                    } else if !enable && fn_str.ends_with(".mrpack") {
                                        (format!("{}.disabled", fn_str), true)
                                    } else {
                                        (String::new(), false)
                                    };

                                if should_rename && !target_name.is_empty() {
                                    let target_path = modpacks_dir.join(&target_name);
                                    if target_path.exists() {
                                        continue;
                                    }
                                    if fs::rename(entry.path(), &target_path).is_ok() {
                                        count += 1;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            continue;
        }

        let subfolders_to_check = if cat == "mods" {
            vec![subfolder.as_deref(), None]
        } else if cat == "plugins" {
            vec![subfolder.as_deref()]
        } else {
            vec![None]
        };

        for sub in subfolders_to_check {
            let target_dir = match resolve_content_dir(&game_dir, Some(cat), sub) {
                Ok(d) => d,
                Err(_) => continue,
            };

            if !target_dir.is_dir() {
                continue;
            }

            let entries = match fs::read_dir(&target_dir) {
                Ok(e) => e,
                Err(_) => continue,
            };

            for entry in entries.flatten() {
                let path = entry.path();
                let is_dir = path.is_dir();
                let is_file = path.is_file();

                if !is_dir && !is_file {
                    continue;
                }

                let fn_str = entry.file_name().to_string_lossy().to_string();
                if fn_str.starts_with('.') {
                    continue;
                }

                let (target_name, should_rename) = if matches!(cat, "mods" | "plugins") {
                    if !is_file {
                        (String::new(), false)
                    } else if enable && fn_str.ends_with(".jar.disabled") {
                        (fn_str.trim_end_matches(".disabled").to_string(), true)
                    } else if !enable && fn_str.ends_with(".jar") {
                        (format!("{}.disabled", fn_str), true)
                    } else {
                        (String::new(), false)
                    }
                } else if cat == "maps" {
                    if is_dir {
                        if enable && fn_str.ends_with(".disabled") {
                            (fn_str.trim_end_matches(".disabled").to_string(), true)
                        } else if !enable && !fn_str.ends_with(".disabled") {
                            (format!("{}.disabled", fn_str), true)
                        } else {
                            (String::new(), false)
                        }
                    } else if is_file {
                        if enable && fn_str.ends_with(".zip.disabled") {
                            (fn_str.trim_end_matches(".disabled").to_string(), true)
                        } else if !enable && fn_str.ends_with(".zip") {
                            (format!("{}.disabled", fn_str), true)
                        } else {
                            (String::new(), false)
                        }
                    } else {
                        (String::new(), false)
                    }
                } else {
                    if !is_file {
                        (String::new(), false)
                    } else if enable && fn_str.ends_with(".zip.disabled") {
                        (fn_str.trim_end_matches(".disabled").to_string(), true)
                    } else if !enable && fn_str.ends_with(".zip") {
                        (format!("{}.disabled", fn_str), true)
                    } else {
                        (String::new(), false)
                    }
                };

                if should_rename && !target_name.is_empty() {
                    let target_path = target_dir.join(&target_name);
                    if target_path.exists() {
                        continue;
                    }
                    if fs::rename(&path, &target_path).is_ok() {
                        count += 1;
                    }
                }
            }
        }
    }

    Ok(count)
}

/// Deletes a file, map folder, or modpack safely.
#[tauri::command]
pub async fn delete_mod(
    game_dir: String,
    filename: String,
    subfolder: Option<String>,
    content_type: Option<String>,
) -> Result<(), String> {
    let category = normalize_content_type(content_type.as_deref());

    if category == "modpacks" {
        let valid_name = validate_filename(&filename, Some("modpacks"))?;
        let modpacks_dir = resolve_content_dir(&game_dir, Some("modpacks"), None)?;
        let p = modpacks_dir
            .parent()
            .ok_or_else(|| "Invalid game directory".to_string())?;
        let id = valid_name.trim_end_matches(".modpack");
        let mut records = load_installed_modpacks(p)?;

        if let Some(pos) = records.iter().position(|r| r.id == id || r.name == id) {
            let record = records.remove(pos);
            let owned_by_other: HashSet<String> = records
                .iter()
                .flat_map(|other| other.files.iter().cloned())
                .collect();
            let mut files_to_remove = Vec::new();
            for rel_file in &record.files {
                let Some(expected_hash) = record.file_hashes.get(rel_file) else {
                    continue;
                };
                let alternate = if rel_file.ends_with(".disabled") {
                    rel_file.strip_suffix(".disabled").map(str::to_string)
                } else {
                    Some(format!("{}.disabled", rel_file))
                };
                for candidate in std::iter::once(rel_file.clone()).chain(alternate) {
                    if owned_by_other.contains(&candidate) {
                        continue;
                    }
                    let file_path = safe_join(p, Path::new(&candidate))?;
                    if file_path.is_file()
                        && file_sha512(&file_path)?.eq_ignore_ascii_case(expected_hash)
                    {
                        files_to_remove.push(file_path);
                    }
                }
            }
            let deletion_id = uuid::Uuid::new_v4().simple().to_string();
            let mut staged_deletions = Vec::new();
            for (index, file_path) in files_to_remove.into_iter().enumerate() {
                let parent = file_path
                    .parent()
                    .ok_or_else(|| format!("Invalid modpack file path: {}", file_path.display()))?;
                let file_name = file_path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .ok_or_else(|| format!("Invalid modpack filename: {}", file_path.display()))?;
                let backup = parent.join(format!(
                    ".{}.{}.{}.chilldelete",
                    file_name, deletion_id, index
                ));
                if backup.exists() {
                    let error =
                        format!("Deletion staging path already exists: {}", backup.display());
                    let rollback = rollback_modpack_files(&staged_deletions).err();
                    return Err(rollback.map_or(error.clone(), |rollback| {
                        format!("{}; rollback failed: {}", error, rollback)
                    }));
                }
                if let Err(error) = fs::rename(&file_path, &backup) {
                    let message = format!(
                        "Failed to stage owned modpack file {} for deletion: {}",
                        file_path.display(),
                        error
                    );
                    let rollback = rollback_modpack_files(&staged_deletions).err();
                    return Err(rollback.map_or(message.clone(), |rollback| {
                        format!("{}; rollback failed: {}", message, rollback)
                    }));
                }
                staged_deletions.push(CommittedModpackFile {
                    destination: file_path,
                    backup: Some(backup),
                });
            }
            if let Err(error) = save_installed_modpacks(p, &records) {
                let rollback = rollback_modpack_files(&staged_deletions).err();
                return Err(rollback.map_or(error.clone(), |rollback| {
                    format!("{}; rollback failed: {}", error, rollback)
                }));
            }
            finish_modpack_commit(&staged_deletions)?;
            let mut meta_map = load_content_meta(&modpacks_dir);
            if meta_map.remove(&meta_key_for_filename(valid_name)).is_some() {
                let _ = save_content_meta_map(&modpacks_dir, &meta_map);
            }
            return Ok(());
        }

        // Standalone file in modpacks/
        let file_path = modpacks_dir.join(valid_name);
        match fs::symlink_metadata(&file_path) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err("Refusing to delete a symbolic link".to_string());
            }
            Ok(metadata) if metadata.file_type().is_dir() => {
                fs::remove_dir_all(&file_path).map_err(|e| e.to_string())?;
            }
            Ok(metadata) if metadata.file_type().is_file() => {
                fs::remove_file(&file_path).map_err(|e| e.to_string())?;
            }
            Ok(_) => return Err("Refusing to delete a non-regular item".to_string()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("Failed to inspect item: {}", error)),
        }
        let mut meta_map = load_content_meta(&modpacks_dir);
        if meta_map.remove(&meta_key_for_filename(valid_name)).is_some() {
            let _ = save_content_meta_map(&modpacks_dir, &meta_map);
        }
        return Ok(());
    }

    let valid_name = validate_filename(&filename, content_type.as_deref())?;
    let target_dir = resolve_content_dir(&game_dir, content_type.as_deref(), subfolder.as_deref())?;
    let path = target_dir.join(&valid_name);

    let metadata = fs::symlink_metadata(&path)
        .map_err(|error| format!("Failed to inspect item {}: {}", valid_name, error))?;
    if metadata.file_type().is_symlink() {
        return Err("Refusing to delete a symbolic link".to_string());
    }
    if metadata.file_type().is_dir() {
        fs::remove_dir_all(&path).map_err(|e| format!("Failed to delete folder: {}", e))?;
    } else if metadata.file_type().is_file() {
        fs::remove_file(&path).map_err(|e| format!("Failed to delete file: {}", e))?;
    } else {
        return Err("Refusing to delete a non-regular item".to_string());
    }

    let mut meta_map = load_content_meta(&target_dir);
    if meta_map.remove(&meta_key_for_filename(valid_name)).is_some() {
        let _ = save_content_meta_map(&target_dir, &meta_map);
    }

    Ok(())
}

fn plugin_server(id: &str, version: Option<&str>, loader: Option<&str>) -> Result<(), String> {
    let (platform, release) = crate::server::validate_server_id(id)?;
    if platform == "vanilla" {
        return Err("Vanilla не поддерживает серверные плагины".into());
    }
    if loader != Some(platform) || version != Some(release) {
        return Err("Плагин предназначен для другого ядра или версии сервера".into());
    }
    Ok(())
}

fn check_plugin_jar(path: &Path, loader: Option<&str>) -> Result<(), String> {
    let jar = fs::File::open(path).map_err(|e| e.to_string())?;
    let archive = zip::ZipArchive::new(jar).map_err(|_| "Повреждённый JAR плагина")?;
    let supports_paper = matches!(loader, Some("paper" | "purpur"));
    if !archive
        .file_names()
        .any(|name| name == "plugin.yml" || (supports_paper && name == "paper-plugin.yml"))
    {
        return Err("В JAR нет описания плагина для этого ядра".into());
    }
    Ok(())
}

/// Downloads and installs content from verified URLs.
#[tauri::command]
pub async fn download_mod_file(
    app: AppHandle,
    operation_id: Option<String>,
    game_dir: String,
    url: String,
    filename: String,
    subfolder: Option<String>,
    content_type: Option<String>,
    minecraft_version: Option<String>,
    loader: Option<String>,
    plugin_hash: Option<String>,
) -> Result<(), String> {
    let category = normalize_content_type(content_type.as_deref());
    if category == "plugins" {
        let id = subfolder.as_deref().unwrap_or_default();
        plugin_server(id, minecraft_version.as_deref(), loader.as_deref())?;
        if crate::server::server_status(game_dir.clone(), id.to_string())?["installed"] != true {
            return Err("Сначала установи сервер выбранной версии".into());
        }
    }
    let operation_id = operation_id
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| uuid::Uuid::new_v4().simple().to_string());
    let reporter = ContentProgressReporter {
        app,
        operation_id,
        category: category.to_string(),
    };
    reporter.stage("prepare", "Подготовка загрузки");

    // Validate domain whitelist
    let parsed_url = reqwest::Url::parse(&url).map_err(|e| format!("Invalid URL: {}", e))?;
    if parsed_url.scheme() != "https" {
        return Err("Only secure HTTPS URLs are allowed".to_string());
    }
    let host = parsed_url.host_str().unwrap_or("");
    let is_curseforge = curseforge_url(&parsed_url);
    let is_trusted = is_curseforge
        || host == "cdn.modrinth.com"
        || host.ends_with(".modrinth.com")
        || host == "edge.forgecdn.net"
        || host.ends_with(".forgecdn.net")
        || host == "mediafilez.forgecdn.net";
    if !is_trusted {
        return Err(format!("Downloading from host '{}' is not permitted", host));
    }

    let valid_name = validate_filename(&filename, content_type.as_deref())?;
    if category == "plugins"
        && (!valid_name.ends_with(".jar")
            || valid_name.contains([':', '*', '?', '"', '<', '>', '|'])
            || !plugin_hash.as_deref().is_some_and(|s| {
                s.len() == if is_curseforge { 40 } else { 128 }
                    && s.bytes().all(|c| c.is_ascii_hexdigit())
            }))
    {
        return Err("Нет подходящего файла или контрольной суммы плагина".into());
    }
    let game_path_buf = validated_game_path(&game_dir, true)?;
    let game_path = game_path_buf.as_path();

    let builder = if is_curseforge {
        curseforge::gateway()
    } else {
        reqwest::Client::builder()
    };
    let client = builder
        .user_agent("ChillLauncher/1.5.0 (https://chillpaiper.ru)")
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if trusted_content_url(attempt.url().as_str()).is_some() {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .build()
        .map_err(|e| format!("Failed to create HTTP client: {}", e))?;

    let response = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("Network request failed: {}", e))?;

    if !response.status().is_success() {
        return Err(format!(
            "Download failed with status code: {}",
            response.status()
        ));
    }

    if let Some(cl) = response.content_length() {
        if cl > MAX_CONTENT_SIZE {
            return Err(format!(
                "File too large ({} MB > 800 MB limit)",
                cl / (1024 * 1024)
            ));
        }
    }

    // ── Handle Map installation ──────────────────────────────────────────
    if category == "maps" {
        let archive_unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let archive_path = game_path.join(format!(
            ".chilllauncher-map-download-{}-{}.zip",
            std::process::id(),
            archive_unique
        ));
        response_to_hashed_file(
            response,
            &archive_path,
            MAX_CONTENT_SIZE,
            Some(StreamProgress {
                reporter: &reporter,
                phase: "download",
                message: "Скачивание карты",
                current_file: &valid_name,
                files_done: 0,
                files_total: 1,
            }),
        )
        .await?;
        reporter.stage("extract", "Проверка и распаковка карты");
        let _archive_cleanup = TemporaryFile(archive_path.clone());
        let archive_file = fs::File::open(&archive_path).map_err(|e| e.to_string())?;
        let mut archive = zip::ZipArchive::new(archive_file)
            .map_err(|e| format!("Failed to open map archive: {}", e))?;
        let mut extracted_total = 0u64;

        let saves_dir = safe_join(game_path, Path::new("saves"))?;
        fs::create_dir_all(&saves_dir)
            .map_err(|e| format!("Failed to create saves directory: {}", e))?;

        // 1. Check if archive is a .mrpack with overrides/saves/
        let mut has_mrpack_saves = false;
        for i in 0..archive.len() {
            if let Ok(entry) = archive.by_index(i) {
                let name = entry.name();
                if name.starts_with("overrides/saves/") && !name.ends_with('/') {
                    has_mrpack_saves = true;
                    break;
                }
            }
        }

        if has_mrpack_saves {
            let install_unique = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0);
            let staging_root = game_path.join(format!(
                ".chilllauncher-map-install-{}-{}",
                std::process::id(),
                install_unique
            ));
            fs::create_dir(&staging_root)
                .map_err(|e| format!("Failed to create map staging folder: {}", e))?;
            let _staging_cleanup = TemporaryTree(staging_root.clone());
            let staged_files = staging_root.join("files");
            fs::create_dir(&staged_files).map_err(|e| e.to_string())?;
            let mut tracked_files = Vec::new();
            let mut planned = HashSet::new();
            let mut has_level_dat = false;

            // A map package may install worlds only. Require a dedicated
            // top-level world folder and refuse to merge into an existing save.
            for i in 0..archive.len() {
                let entry = archive.by_index(i).map_err(|e| e.to_string())?;
                if entry.is_dir() {
                    continue;
                }
                let Some(safe_path) = entry.enclosed_name() else {
                    continue;
                };
                let Ok(relative_save) = safe_path.strip_prefix("overrides/saves") else {
                    continue;
                };
                if relative_save.components().count() < 2 {
                    return Err("Map package files must be inside a world folder".to_string());
                }
                if relative_save
                    .file_name()
                    .is_some_and(|name| name == "level.dat")
                {
                    has_level_dat = true;
                }
                let world_name = relative_save
                    .components()
                    .next()
                    .and_then(|component| match component {
                        std::path::Component::Normal(name) => Some(name),
                        _ => None,
                    })
                    .ok_or_else(|| "Invalid world folder in map package".to_string())?;
                let world_path = safe_join(&saves_dir, Path::new(world_name))?;
                if world_path.exists() {
                    return Err(format!(
                        "Refusing to merge map into existing world: {}",
                        world_name.to_string_lossy()
                    ));
                }
                let relative_game = Path::new("saves").join(relative_save);
                let relative_string = relative_game.to_string_lossy().replace('\\', "/");
                if !planned.insert(relative_string.clone()) {
                    return Err(format!(
                        "Map package contains a duplicate file: {}",
                        relative_string
                    ));
                }
                tracked_files.push(relative_string);
            }
            if tracked_files.is_empty() {
                return Err("Map package contains no world files".to_string());
            }
            if !has_level_dat {
                return Err("Map package does not contain a level.dat file".to_string());
            }

            for i in 0..archive.len() {
                let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
                let Some(safe_path) = entry.enclosed_name() else {
                    continue;
                };
                if entry.is_dir() {
                    continue;
                }
                if let Ok(rel) = safe_path.strip_prefix("overrides/saves") {
                    let relative_game = Path::new("saves").join(rel);
                    let dest = safe_join(&staged_files, &relative_game)?;
                    if let Some(parent) = dest.parent() {
                        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                    }
                    let mut out = fs::File::create(&dest).map_err(|e| e.to_string())?;
                    copy_archive_entry_limited(&mut entry, &mut out, &mut extracted_total)?;
                }
            }
            let committed =
                commit_modpack_files(game_path, &staged_files, &tracked_files, install_unique)?;
            finish_modpack_commit(&committed)?;
            reporter.stage("done", "Карта установлена");
            return Ok(());
        }

        // 2. Standard map zip extraction: check for level.dat location
        let mut level_dat_prefix: Option<String> = None;
        for i in 0..archive.len() {
            if let Ok(entry) = archive.by_index(i) {
                let n = entry.name().replace('\\', "/");
                if n.ends_with("level.dat") {
                    let prefix = n.trim_end_matches("level.dat");
                    level_dat_prefix = Some(prefix.to_string());
                    break;
                }
            }
        }

        let clean_target_name = valid_name
            .trim_end_matches(".zip")
            .trim_end_matches(".mrpack")
            .replace([' ', '(', ')', '[', ']', '+'], "_");

        let prefix_filter =
            level_dat_prefix.ok_or_else(|| "Map archive does not contain level.dat".to_string())?;
        let prefix_clean = prefix_filter.trim_matches('/');
        let folder_name = if prefix_clean.is_empty() {
            clean_target_name.as_str()
        } else {
            prefix_clean.split('/').last().unwrap_or(&clean_target_name)
        };
        let base_save_folder = safe_join(&saves_dir, Path::new(folder_name))?;
        if base_save_folder.exists() {
            return Err(format!("A world named '{}' already exists", folder_name));
        }

        let install_unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let staging_root = game_path.join(format!(
            ".chilllauncher-map-install-{}-{}",
            std::process::id(),
            install_unique
        ));
        fs::create_dir(&staging_root)
            .map_err(|e| format!("Failed to create map staging folder: {}", e))?;
        let _staging_cleanup = TemporaryTree(staging_root.clone());
        let staged_world = staging_root.join("world");
        fs::create_dir(&staged_world).map_err(|e| e.to_string())?;
        let mut planned = HashSet::new();

        for i in 0..archive.len() {
            let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
            let safe_name = match entry.enclosed_name() {
                Some(p) => p.to_owned(),
                None => continue, // Reject path traversal attempt
            };
            if entry.is_dir() {
                continue;
            }

            let raw_name = safe_name.to_string_lossy().replace('\\', "/");
            let rel_path = if !prefix_filter.is_empty() && raw_name.starts_with(&prefix_filter) {
                raw_name
                    .strip_prefix(&prefix_filter)
                    .unwrap_or(&raw_name)
                    .to_string()
            } else if !prefix_filter.is_empty() {
                continue;
            } else if raw_name.starts_with("saves/") {
                raw_name
                    .strip_prefix("saves/")
                    .unwrap_or(&raw_name)
                    .to_string()
            } else {
                raw_name
            };

            let safe_rel = Path::new(&rel_path);
            if !safe_relative_path(safe_rel) {
                continue;
            }
            let normalized = safe_rel.to_string_lossy().replace('\\', "/");
            if !planned.insert(normalized.clone()) {
                return Err(format!(
                    "Map archive contains a duplicate file: {}",
                    normalized
                ));
            }

            let dest_file = safe_join(&staged_world, safe_rel)?;
            if let Some(parent) = dest_file.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let mut out = fs::File::create(&dest_file).map_err(|e| e.to_string())?;
            copy_archive_entry_limited(&mut entry, &mut out, &mut extracted_total)?;
        }

        if !staged_world.join("level.dat").is_file() {
            return Err("Map archive did not produce a root level.dat".to_string());
        }
        fs::rename(&staged_world, &base_save_folder)
            .map_err(|e| format!("Failed to finalize world '{}': {}", folder_name, e))?;

        reporter.stage("done", "Карта установлена");
        return Ok(());
    }

    // ── Handle Modpack installation ──────────────────────────────────────
    if category == "modpacks" {
        let archive_unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let archive_path = game_path.join(format!(
            ".chilllauncher-modpack-download-{}-{}.mrpack",
            std::process::id(),
            archive_unique
        ));
        response_to_hashed_file(
            response,
            &archive_path,
            MAX_CONTENT_SIZE,
            Some(StreamProgress {
                reporter: &reporter,
                phase: "download",
                message: "Скачивание модпака",
                current_file: &valid_name,
                files_done: 0,
                files_total: 1,
            }),
        )
        .await?;
        reporter.stage("extract", "Проверка состава модпака");
        let _archive_cleanup = TemporaryFile(archive_path.clone());
        let archive_file = fs::File::open(&archive_path).map_err(|e| e.to_string())?;
        let mut archive = zip::ZipArchive::new(archive_file)
            .map_err(|e| format!("Failed to open modpack archive: {}", e))?;
        let mut extracted_total = 0u64;

        let mut index_opt: Option<ModrinthIndex> = None;
        if let Ok(mut file) = archive.by_name("modrinth.index.json") {
            let mut content = String::new();
            if file.read_to_string(&mut content).is_ok() {
                index_opt = serde_json::from_str::<ModrinthIndex>(&content).ok();
            }
        }

        let mut overrides = "overrides".to_string();
        let cf_project_id = parsed_url
            .path()
            .strip_prefix("/mirror/v1/curseforge/download/")
            .and_then(|ids| ids.split('/').next())
            .unwrap_or("");
        if index_opt.is_none() && is_curseforge {
            let manifest = {
                let mut entry = archive
                    .by_name("manifest.json")
                    .map_err(|_| "В модпаке нет manifest.json CurseForge")?;
                if entry.size() > 2 * 1024 * 1024 {
                    return Err("Слишком большой manifest.json".into());
                }
                let mut bytes = Vec::new();
                entry
                    .by_ref()
                    .take(2 * 1024 * 1024 + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|e| e.to_string())?;
                if bytes.len() > 2 * 1024 * 1024 {
                    return Err("Слишком большой manifest.json".into());
                }
                bytes
            };
            reporter.stage("prepare", "Чтение состава модпака CurseForge");
            let (index, prefix) =
                curseforge::pack_index(&manifest, minecraft_version.as_deref(), loader.as_deref())
                    .await?;
            index_opt = Some(index);
            overrides = prefix;
        }
        let index = index_opt
            .ok_or_else(|| "В архиве нет поддерживаемого манифеста модпака".to_string())?;

        let mut tracked_files: Vec<String> = Vec::new();
        let mut file_hashes: HashMap<String, String> = HashMap::new();
        let mut total_installed_size: u64 = 0;

        // Determine proper display name for the modpack
        let pack_title = subfolder
            .as_deref()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or(&index.name);

        let resolved_name = if pack_title == index.version_id
            && !index.name.is_empty()
            && index.name != index.version_id
        {
            index.name.clone()
        } else {
            pack_title.to_string()
        };

        let modpack_id = if is_curseforge {
            format!("curseforge-{cf_project_id}")
        } else if !index.version_id.is_empty() {
            index.version_id.clone()
        } else {
            valid_name.trim_end_matches(".mrpack").to_string()
        };
        let mut records = load_installed_modpacks(game_path)?;
        let previous_record = records.iter().find(|r| r.id == modpack_id).cloned();
        let mut planned_paths = HashSet::new();
        let mut preserved_paths = HashSet::new();

        // Validate every destination before writing the first file. Existing
        // user-owned or modified files are preserved instead of aborting the
        // complete installation.
        for i in 0..archive.len() {
            let entry = archive.by_index(i).map_err(|e| e.to_string())?;
            if entry.is_dir() {
                continue;
            }
            let Some(enclosed) = entry.enclosed_name() else {
                continue;
            };
            let relative = enclosed
                .strip_prefix("client-overrides")
                .or_else(|_| enclosed.strip_prefix(&overrides));
            if let Ok(rel) = relative {
                if rel.as_os_str().is_empty() {
                    continue;
                }
                let relative_string = rel.to_string_lossy().replace('\\', "/");
                if relative_string == "installed_modpacks.json" {
                    return Err("Modpack overrides may not replace launcher metadata".to_string());
                }
                if !planned_paths.insert(relative_string.clone()) {
                    return Err(format!(
                        "Modpack contains a duplicate destination: {}",
                        relative_string
                    ));
                }
                let destination = safe_join(game_path, rel)?;
                if should_preserve_existing_modpack_file(
                    previous_record.as_ref(),
                    &relative_string,
                    &destination,
                )? {
                    preserved_paths.insert(relative_string);
                }
            }
        }
        for file_info in &index.files {
            if file_info.env.as_ref().and_then(|env| env.client.as_deref()) == Some("unsupported") {
                continue;
            }
            let relative_string = file_info.path.replace('\\', "/");
            let destination = safe_join(game_path, Path::new(&relative_string))?;
            if !planned_paths.insert(relative_string.clone()) {
                return Err(format!(
                    "Modpack contains a duplicate destination: {}",
                    relative_string
                ));
            }
            if should_preserve_existing_modpack_file(
                previous_record.as_ref(),
                &relative_string,
                &destination,
            )? {
                preserved_paths.insert(relative_string);
            }
        }

        let install_unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let staging_root = game_path.join(format!(
            ".chilllauncher-modpack-install-{}-{}",
            std::process::id(),
            install_unique
        ));
        fs::create_dir(&staging_root)
            .map_err(|e| format!("Failed to create modpack staging folder: {}", e))?;
        let _staging_cleanup = TemporaryTree(staging_root.clone());
        let staged_files = staging_root.join("files");
        fs::create_dir(&staged_files).map_err(|e| e.to_string())?;

        // 1. Extract client-side overrides. Paths are checked again after
        // stripping the archive prefix because enclosed_name() alone does not
        // make that derived path safe.
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
            if entry.is_dir() {
                continue;
            }
            let Some(enclosed) = entry.enclosed_name() else {
                continue;
            };
            let relative = enclosed
                .strip_prefix("client-overrides")
                .or_else(|_| enclosed.strip_prefix(&overrides));
            if let Ok(rel) = relative {
                if rel.as_os_str().is_empty() {
                    continue;
                }
                let safe_rel_str = rel.to_string_lossy().replace('\\', "/");
                if rel == Path::new("installed_modpacks.json") {
                    return Err("Modpack overrides may not replace launcher metadata".to_string());
                }
                if preserved_paths.contains(&safe_rel_str) {
                    continue;
                }
                let dest = safe_join(&staged_files, rel)?;
                if let Some(parent) = dest.parent() {
                    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                let mut out = fs::File::create(&dest).map_err(|e| e.to_string())?;
                let written =
                    copy_archive_entry_limited(&mut entry, &mut out, &mut extracted_total)?;
                file_hashes.insert(safe_rel_str.clone(), file_sha512(&dest)?);
                tracked_files.push(safe_rel_str);
                total_installed_size = total_installed_size
                    .checked_add(written)
                    .ok_or_else(|| "Installed size overflow".to_string())?;
            }
        }

        // 2. Download modpack files from index
        let files_to_download: Vec<ModrinthIndexFile> = index
            .files
            .into_iter()
            .filter(|f| {
                if let Some(ref env) = f.env {
                    env.client.as_deref() != Some("unsupported")
                } else {
                    true
                }
            })
            .filter(|file| !preserved_paths.contains(&file.path.replace('\\', "/")))
            .collect();
        let files_total = files_to_download.len();

        for (file_index, file_info) in files_to_download.into_iter().enumerate() {
            let safe_path = file_info.path.replace('\\', "/");
            let p = Path::new(&safe_path);
            let dest_file = safe_join(&staged_files, p)?;
            let dl_url = file_info
                .downloads
                .iter()
                .find_map(|url| trusted_content_url(url))
                .ok_or_else(|| format!("No trusted HTTPS download URL for {}", safe_path))?;

            if let Some(parent) = dest_file.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }

            let file_resp = client
                .get(dl_url)
                .send()
                .await
                .map_err(|e| format!("Failed to download {}: {}", safe_path, e))?;
            if !file_resp.status().is_success() {
                return Err(format!(
                    "Failed to download {}: HTTP {}",
                    safe_path,
                    file_resp.status()
                ));
            }
            let remaining = MAX_EXTRACTED_SIZE
                .checked_sub(total_installed_size)
                .ok_or_else(|| "Modpack exceeds installed size limit".to_string())?;
            let per_file_limit = remaining.min(MAX_ARCHIVE_ENTRY_SIZE);
            let downloaded = response_to_hashed_file(
                file_resp,
                &dest_file,
                per_file_limit,
                Some(StreamProgress {
                    reporter: &reporter,
                    phase: "files",
                    message: "Скачивание файлов модпака",
                    current_file: &safe_path,
                    files_done: file_index,
                    files_total,
                }),
            )
            .await?;
            if let Some(expected_size) = file_info.file_size {
                if expected_size != downloaded.size {
                    return Err(format!("Size mismatch for {}", safe_path));
                }
            }

            if !downloaded.sha1.eq_ignore_ascii_case(&file_info.hashes.sha1)
                || (!is_curseforge && file_info.hashes.sha512.is_empty())
                || (!file_info.hashes.sha512.is_empty()
                    && !downloaded
                        .sha512
                        .eq_ignore_ascii_case(&file_info.hashes.sha512))
            {
                return Err(format!("Hash mismatch for {}", safe_path));
            }

            total_installed_size = total_installed_size
                .checked_add(downloaded.size)
                .ok_or_else(|| "Installed size overflow".to_string())?;
            file_hashes.insert(safe_path.clone(), downloaded.sha512);
            tracked_files.push(safe_path);
        }

        // 3. Save modpack metadata
        let now_sec = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        reporter.stage("install", "Установка файлов модпака");
        let committed =
            commit_modpack_files(game_path, &staged_files, &tracked_files, install_unique)?;

        records.retain(|r| r.id != modpack_id);
        let detected_loader = extract_loader_from_dependencies(&index.dependencies);
        records.push(ModpackRecord {
            id: modpack_id,
            name: resolved_name,
            version: index.version_id,
            summary: index.summary,
            enabled: true,
            files: tracked_files,
            file_hashes,
            installed_at: now_sec,
            total_size: total_installed_size,
            loader: detected_loader,
        });
        if let Err(error) = save_installed_modpacks(game_path, &records) {
            let rollback = rollback_modpack_files(&committed).err();
            return Err(rollback.map_or(error.clone(), |rollback| {
                format!("{}; rollback failed: {}", error, rollback)
            }));
        }
        finish_modpack_commit(&committed)?;

        reporter.stage("done", "Модпак установлен");
        return Ok(());
    }

    // ── Default: Mods, Shaders, Resourcepacks ─────────────────────────────
    let target_dir = resolve_content_dir(&game_dir, content_type.as_deref(), subfolder.as_deref())?;
    fs::create_dir_all(&target_dir)
        .map_err(|e| format!("Failed to create destination directory: {}", e))?;

    let dest_path = target_dir.join(&valid_name);
    if category == "plugins" {
        let temp = target_dir.join(format!(".plugin-{}.tmp", uuid::Uuid::new_v4()));
        let _cleanup = TemporaryFile(temp.clone());
        let downloaded = response_to_hashed_file(
            response,
            &temp,
            MAX_CONTENT_SIZE,
            Some(StreamProgress {
                reporter: &reporter,
                phase: "download",
                message: "Скачивание плагина",
                current_file: valid_name,
                files_done: 0,
                files_total: 1,
            }),
        )
        .await?;
        let actual = if is_curseforge {
            &downloaded.sha1
        } else {
            &downloaded.sha512
        };
        if !actual.eq_ignore_ascii_case(plugin_hash.as_deref().unwrap_or_default()) {
            return Err("Контрольная сумма плагина не совпадает".into());
        }
        check_plugin_jar(&temp, loader.as_deref())?;
        // Never replace a different JAR, even if a second concurrent request
        // uses the same file name.
        if fs::hard_link(&temp, &dest_path).is_err() {
            if !fs::symlink_metadata(&dest_path).is_ok_and(|m| m.file_type().is_file())
                || file_sha512(&dest_path)? != downloaded.sha512
            {
                return Err(format!("Не удалось сохранить {valid_name}. Проверь права и файл с таким именем в папке плагинов."));
            }
        }
        reporter.stage("done", "Плагин установлен");
        return Ok(());
    }
    let temp_dest_path = target_dir.join(format!("{}.tmp", valid_name));
    let mut file = fs::File::create(&temp_dest_path).map_err(|e| e.to_string())?;

    let download_total = response.content_length();
    let mut stream = response.bytes_stream();
    let mut downloaded: u64 = 0;
    let mut last_progress_emit = std::time::Instant::now();
    reporter.emit(
        "download",
        "Скачивание файла",
        0,
        download_total,
        Some(0),
        Some(1),
        Some(valid_name.to_string()),
    );
    while let Some(chunk_res) = stream.next().await {
        let chunk = chunk_res.map_err(|e| format!("Download stream error: {}", e))?;
        downloaded += chunk.len() as u64;
        if downloaded > MAX_CONTENT_SIZE {
            let _ = fs::remove_file(&temp_dest_path);
            return Err("Download exceeded maximum allowed size".to_string());
        }
        file.write_all(&chunk).map_err(|e| e.to_string())?;
        let finished = download_total.is_some_and(|expected| downloaded >= expected);
        if finished || last_progress_emit.elapsed() >= std::time::Duration::from_millis(80) {
            reporter.emit(
                "download",
                "Скачивание файла",
                downloaded,
                download_total,
                Some(0),
                Some(1),
                Some(valid_name.to_string()),
            );
            last_progress_emit = std::time::Instant::now();
        }
    }
    drop(file);

    reporter.emit(
        "install",
        "Установка файла",
        downloaded,
        download_total.or(Some(downloaded)),
        Some(1),
        Some(1),
        Some(valid_name.to_string()),
    );
    fs::rename(&temp_dest_path, &dest_path)
        .map_err(|e| format!("Failed to finalize downloaded file: {}", e))?;

    reporter.stage("done", "Контент установлен");
    Ok(())
}

fn is_mod_filename(name: &str) -> bool {
    name.ends_with(".jar") || name.ends_with(".jar.disabled")
}

fn copy_file_atomic(source: &Path, destination: &Path) -> Result<(), String> {
    if let Ok(metadata) = fs::symlink_metadata(source) {
        if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
            return Err(format!(
                "Refusing to copy non-regular mod file: {}",
                source.display()
            ));
        }
    }
    let destination_exists = match fs::symlink_metadata(destination) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
                return Err(format!(
                    "Refusing to replace non-regular file: {}",
                    destination.display()
                ));
            }
            true
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => {
            return Err(format!(
                "Failed to inspect {}: {}",
                destination.display(),
                error
            ))
        }
    };
    if destination_exists && file_sha512(source)? == file_sha512(destination)? {
        return Ok(());
    }
    let parent = destination
        .parent()
        .ok_or_else(|| format!("Invalid destination: {}", destination.display()))?;
    fs::create_dir_all(parent)
        .map_err(|e| format!("Failed to create {}: {}", parent.display(), e))?;
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let file_name = destination
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "Invalid mod filename".to_string())?;
    let temporary = parent.join(format!(".{}.{}.tmp", file_name, unique));
    let backup = parent.join(format!(".{}.{}.bak", file_name, unique));

    fs::copy(source, &temporary)
        .map_err(|e| format!("Failed to stage {}: {}", source.display(), e))?;
    if file_sha512(source)? != file_sha512(&temporary)? {
        let _ = fs::remove_file(&temporary);
        return Err(format!(
            "Verification failed while copying {}",
            source.display()
        ));
    }
    if let Ok(file) = fs::File::open(&temporary) {
        let _ = file.sync_all();
    }

    if destination_exists {
        fs::rename(destination, &backup)
            .map_err(|e| format!("Failed to preserve {}: {}", destination.display(), e))?;
    }
    if let Err(error) = fs::rename(&temporary, destination) {
        if destination_exists {
            let _ = fs::rename(&backup, destination);
        }
        let _ = fs::remove_file(&temporary);
        return Err(format!(
            "Failed to finalize {}: {}",
            destination.display(),
            error
        ));
    }
    if destination_exists {
        let _ = fs::remove_file(&backup);
    }
    Ok(())
}

fn clear_mod_files(directory: &Path) -> Result<(), String> {
    let entries = fs::read_dir(directory)
        .map_err(|e| format!("Failed to read {}: {}", directory.display(), e))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("Failed to read mod directory entry: {}", e))?;
        let file_type = entry.file_type().map_err(|e| e.to_string())?;
        let name = entry.file_name().to_string_lossy().to_string();
        if file_type.is_file() && is_mod_filename(&name) {
            fs::remove_file(entry.path())
                .map_err(|e| format!("Failed to remove {}: {}", name, e))?;
        }
    }
    Ok(())
}

fn copy_mod_set(source: &Path, destination: &Path, include_disabled: bool) -> Result<(), String> {
    let entries =
        fs::read_dir(source).map_err(|e| format!("Failed to read {}: {}", source.display(), e))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("Failed to read mod directory entry: {}", e))?;
        let file_type = entry.file_type().map_err(|e| e.to_string())?;
        let name = entry.file_name().to_string_lossy().to_string();
        let wanted =
            name.ends_with(".jar") || (include_disabled && name.ends_with(".jar.disabled"));
        if file_type.is_file() && wanted && name != crate::version::forgeoptifine::MANAGED_MOD {
            copy_file_atomic(&entry.path(), &destination.join(&name))?;
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct ActiveModFile {
    filename: String,
    hash: String,
}

#[derive(Serialize, Deserialize)]
struct ActiveModSnapshot {
    version: String,
    files: HashMap<String, ActiveModFile>,
}

fn mod_file_states(directory: &Path) -> Result<HashMap<String, ActiveModFile>, String> {
    let mut files = HashMap::new();
    for entry in fs::read_dir(directory).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let filename = entry.file_name().to_string_lossy().to_string();
        let key = filename
            .strip_suffix(".disabled")
            .unwrap_or(&filename)
            .to_string();
        if !entry.file_type().map_err(|e| e.to_string())?.is_file()
            || !is_mod_filename(&filename)
            || key == crate::version::forgeoptifine::MANAGED_MOD
        {
            continue;
        }
        let state = ActiveModFile {
            filename,
            hash: file_sha512(&entry.path())?,
        };
        // If both states exist, an enabled JAR is what the loader actually uses.
        if !files.contains_key(&key) || state.filename.ends_with(".jar") {
            files.insert(key, state);
        }
    }
    Ok(files)
}

fn reconcile_active_mods(
    active: &Path,
    stored: &Path,
    baseline: Option<&HashMap<String, ActiveModFile>>,
    first_launch: bool,
) -> Result<(), String> {
    let current = mod_file_states(active)?;
    let saved = mod_file_states(stored)?;
    let empty = HashMap::new();
    let keys: HashSet<_> = current
        .keys()
        .chain(baseline.unwrap_or(&empty).keys())
        .collect();
    for key in keys {
        let live = current.get(key);
        let library = saved.get(key);
        let apply = if let Some(baseline) = baseline {
            // Import manual changes only if the library has not changed since launch.
            // A stale active copy must never undo a launcher toggle or deletion.
            live != baseline.get(key) && library == baseline.get(key)
        } else {
            // Old builds have no snapshot: their isolated library is authoritative.
            first_launch && library.is_none()
        };
        if !apply {
            continue;
        }
        if let Some(live) = live {
            copy_file_atomic(&active.join(&live.filename), &stored.join(&live.filename))?;
        }
        for name in [key.clone(), format!("{}.disabled", key)] {
            if live.is_some_and(|state| state.filename == name) {
                continue;
            }
            let path = stored.join(name);
            match fs::symlink_metadata(&path) {
                Ok(meta) if meta.is_file() && !meta.file_type().is_symlink() => {
                    fs::remove_file(path).map_err(|e| e.to_string())?;
                }
                Ok(_) => return Err("Refusing to replace a non-regular mod file".into()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.to_string()),
            }
        }
    }
    Ok(())
}

/// Synchronizes mods only immediately before launch. The active directory is
/// snapshotted and the next version is fully staged before any active file is removed.
pub fn sync_isolated_mods_for_launch(
    game_dir: &str,
    version_id: Option<&str>,
    isolate: bool,
) -> Result<(), String> {
    if !isolate {
        return Ok(());
    }
    let Some(ver_clean) = version_id
        .map(str::trim)
        .filter(|version| !version.is_empty())
    else {
        return Ok(());
    };
    crate::version::installed::validate_version_id(ver_clean)
        .map_err(|e| format!("Invalid version ID: {}", e))?;

    let game_path_buf = validated_game_path(game_dir, true)?;
    let game_path = game_path_buf.as_path();
    let base_mods = ensure_child_directory(game_path, &["mods"])?;
    let version_mods_root = ensure_child_directory(game_path, &["version_mods"])?;
    let selected_mods = version_mods_root.join(ver_clean);
    let marker_file = base_mods.join(".active_version");
    let snapshot_file = base_mods.join(".active_mods.json");
    ensure_child_directory(&version_mods_root, &[ver_clean])?;

    let previous_version = fs::read_to_string(&marker_file)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| crate::version::installed::validate_version_id(value).is_ok());
    let previous_snapshot = match fs::symlink_metadata(&snapshot_file) {
        Ok(meta)
            if meta.is_file() && !meta.file_type().is_symlink() && meta.len() <= 1024 * 1024 =>
        {
            Some(fs::read(&snapshot_file).map_err(|e| e.to_string())?)
        }
        Ok(_) => return Err("Invalid active mod snapshot".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.to_string()),
    };
    let baseline = previous_snapshot
        .as_deref()
        .and_then(|bytes| serde_json::from_slice::<ActiveModSnapshot>(bytes).ok())
        .filter(|snapshot| {
            previous_version.as_deref() == Some(snapshot.version.as_str())
                && snapshot.files.iter().all(|(key, file)| {
                    validate_filename(key, Some("mods")).is_ok()
                        && key.ends_with(".jar")
                        && (file.filename == *key || file.filename == format!("{}.disabled", key))
                        && file.hash.len() == 128
                        && file.hash.bytes().all(|c| c.is_ascii_hexdigit())
                })
        });
    let backup_mods = previous_version
        .as_deref()
        .map(|version| version_mods_root.join(version))
        .unwrap_or_else(|| selected_mods.clone());
    fs::create_dir_all(&backup_mods)
        .map_err(|e| format!("Failed to create backup mods folder: {}", e))?;

    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let staging_root = game_path.join(format!(
        ".chilllauncher-mod-sync-{}-{}",
        std::process::id(),
        unique
    ));
    let rollback_dir = staging_root.join("rollback");
    let next_dir = staging_root.join("next");
    fs::create_dir(&staging_root)
        .map_err(|e| format!("Failed to create mod staging folder: {}", e))?;
    fs::create_dir(&rollback_dir).map_err(|e| e.to_string())?;
    fs::create_dir(&next_dir).map_err(|e| e.to_string())?;

    let prepare_result = (|| -> Result<(), String> {
        copy_mod_set(&base_mods, &rollback_dir, true)?;

        // An older build cannot tell a stale cache from a manually edited JAR.
        // Preserve that cache once for recovery, outside every loader's mods path.
        if previous_version.is_some()
            && baseline.is_none()
            && !mod_file_states(&rollback_dir)?.is_empty()
        {
            let backups = ensure_child_directory(game_path, &[".chilllauncher-mod-backups"])?;
            let recovery = ensure_child_directory(
                &backups,
                &[&format!(
                    "{}-{}",
                    previous_version.as_deref().unwrap(),
                    unique
                )],
            )?;
            copy_mod_set(&rollback_dir, &recovery, true)?;
        }

        reconcile_active_mods(
            &base_mods,
            &backup_mods,
            baseline.as_ref().map(|snapshot| &snapshot.files),
            previous_version.is_none(),
        )?;

        copy_mod_set(&selected_mods, &next_dir, false)?;
        let snapshot = ActiveModSnapshot {
            version: ver_clean.to_string(),
            files: mod_file_states(&next_dir)?,
        };
        fs::write(
            staging_root.join("snapshot.json"),
            serde_json::to_vec(&snapshot).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    })();
    if let Err(error) = prepare_result {
        let _ = fs::remove_dir_all(&staging_root);
        return Err(error);
    }

    let restore = || -> Result<(), String> {
        clear_mod_files(&base_mods)?;
        copy_mod_set(&rollback_dir, &base_mods, true)
    };

    if let Err(error) =
        clear_mod_files(&base_mods).and_then(|_| copy_mod_set(&next_dir, &base_mods, false))
    {
        let restore_error = restore().err();
        let _ = fs::remove_dir_all(&staging_root);
        return Err(match restore_error {
            Some(restore_error) => format!("{}; rollback also failed: {}", error, restore_error),
            None => error,
        });
    }

    let marker_temp = base_mods.join(format!(".active_version.{}.tmp", unique));
    let metadata_result = (|| -> Result<(), String> {
        copy_file_atomic(&staging_root.join("snapshot.json"), &snapshot_file)?;
        fs::write(&marker_temp, ver_clean)
            .and_then(|_| {
                if marker_file.exists() {
                    fs::remove_file(&marker_file)?;
                }
                fs::rename(&marker_temp, &marker_file)
            })
            .map_err(|e| e.to_string())
    })();
    if let Err(error) = metadata_result {
        let restore_error = restore().err();
        if let Some(previous) = previous_version.as_deref() {
            let _ = fs::write(&marker_file, previous);
        } else {
            let _ = fs::remove_file(&marker_file);
        }
        if let Some(bytes) = previous_snapshot.as_ref() {
            let _ = fs::write(&snapshot_file, bytes);
        } else {
            let _ = fs::remove_file(&snapshot_file);
        }
        let _ = fs::remove_file(&marker_temp);
        let _ = fs::remove_dir_all(&staging_root);
        return Err(match restore_error {
            Some(restore_error) => format!(
                "Failed to update active version: {}; rollback also failed: {}",
                error, restore_error
            ),
            None => format!("Failed to update active version: {}", error),
        });
    }

    fs::remove_dir_all(&staging_root)
        .map_err(|e| format!("Failed to clean mod staging folder: {}", e))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_existing_unowned_modpack_files() {
        let root = std::env::temp_dir().join(format!(
            "chill_modpack_conflict_test_{}",
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&root).unwrap();
        let existing = root.join("e4mc.toml");
        fs::write(&existing, b"user configuration").unwrap();

        assert!(
            should_preserve_existing_modpack_file(None, "config/e4mc/e4mc.toml", &existing)
                .unwrap()
        );
        assert!(!should_preserve_existing_modpack_file(
            None,
            "config/new.toml",
            &root.join("new.toml")
        )
        .unwrap());

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn test_validate_filename() {
        // Mods
        assert!(validate_filename("sodium-fabric-0.5.8.jar", Some("mods")).is_ok());
        assert!(validate_filename("iris-1.7.0.jar.disabled", Some("mods")).is_ok());
        assert!(validate_filename("../evil.jar", Some("mods")).is_err());
        assert!(validate_filename("sub/evil.jar", Some("mods")).is_err());
        assert!(validate_filename("evil.exe", Some("mods")).is_err());
        assert!(validate_filename("pack.zip", Some("mods")).is_err());

        // Shaders & Resourcepacks
        assert!(validate_filename("ComplementaryReimagined_r5.1.1.zip", Some("shaders")).is_ok());
        assert!(validate_filename("ComplementaryReimagined.zip.disabled", Some("shaders")).is_ok());
        assert!(validate_filename("Bare_Bones_1.20.zip", Some("resourcepacks")).is_ok());
        assert!(validate_filename("mod.jar", Some("shaders")).is_err());
        assert!(validate_filename("../pack.zip", Some("shaders")).is_err());

        // Maps & Modpacks
        assert!(validate_filename("Parkour_World_v1", Some("maps")).is_ok());
        assert!(validate_filename("Parkour_World_v1.zip", Some("maps")).is_ok());
        assert!(validate_filename("Parkour_World_v1.disabled", Some("maps")).is_ok());
        assert!(validate_filename("../bad_map", Some("maps")).is_err());
        assert!(validate_filename("fabulously-optimized", Some("modpacks")).is_ok());
    }

    #[test]
    fn plugin_descriptor_must_match_server_api() {
        let path = std::env::temp_dir().join(format!("plugin-{}.jar", uuid::Uuid::new_v4()));
        for (entry, bukkit, paper) in [
            ("plugin.yml", true, true),
            ("paper-plugin.yml", false, true),
            ("fabric.mod.json", false, false),
            ("nested/plugin.yml", false, false),
        ] {
            let mut jar = zip::ZipWriter::new(fs::File::create(&path).unwrap());
            jar.start_file(entry, zip::write::SimpleFileOptions::default())
                .unwrap();
            jar.finish().unwrap();
            for engine in ["spigot", "craftbukkit"] {
                assert_eq!(
                    check_plugin_jar(&path, Some(engine)).is_ok(),
                    bukkit,
                    "{entry} on {engine}"
                );
            }
            for engine in ["paper", "purpur"] {
                assert_eq!(
                    check_plugin_jar(&path, Some(engine)).is_ok(),
                    paper,
                    "{entry} on {engine}"
                );
            }
        }
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn test_resolve_content_dir() {
        let root = std::env::temp_dir().join(format!(
            "chill_resolve_test_{}",
            uuid::Uuid::new_v4().simple()
        ));
        let game_dir = root.to_str().unwrap();
        let res_mods = resolve_content_dir(game_dir, Some("mods"), Some("1.20.1"));
        assert!(res_mods.is_ok());
        let canonical_root = crate::path_safety::game_directory(game_dir, false).unwrap();
        assert_eq!(
            res_mods.unwrap(),
            canonical_root.join("version_mods").join("1.20.1")
        );

        let global_mods = resolve_content_dir(game_dir, Some("mods"), None);
        assert!(global_mods.is_ok());
        assert_eq!(global_mods.unwrap(), canonical_root.join("mods"));

        let shaders = resolve_content_dir(game_dir, Some("shaders"), None);
        assert!(shaders.is_ok());
        assert_eq!(shaders.unwrap(), canonical_root.join("shaderpacks"));

        let rpacks = resolve_content_dir(game_dir, Some("resourcepacks"), None);
        assert!(rpacks.is_ok());
        assert_eq!(rpacks.unwrap(), canonical_root.join("resourcepacks"));

        let maps = resolve_content_dir(game_dir, Some("maps"), None);
        assert!(maps.is_ok());
        assert_eq!(maps.unwrap(), canonical_root.join("saves"));

        let modpacks = resolve_content_dir(game_dir, Some("modpacks"), None);
        assert!(modpacks.is_ok());
        assert_eq!(modpacks.unwrap(), canonical_root.join("modpacks"));
        let plugins = resolve_content_dir(game_dir, Some("plugins"), Some("paper-1.21.1"));
        assert_eq!(
            plugins.unwrap(),
            canonical_root
                .join("servers")
                .join("paper-1.21.1")
                .join("plugins")
        );
        assert!(resolve_content_dir(game_dir, Some("plugins"), None).is_err());
        assert!(resolve_content_dir(game_dir, Some("plugins"), Some("vanilla-1.21.1")).is_err());
        assert!(plugin_server("vanilla-1.21.1", Some("1.21.1"), Some("vanilla")).is_err());
        assert!(plugin_server("paper-1.21.1", Some("1.21.1"), Some("paper")).is_ok());
        assert!(plugin_server("paper-1.21.1", Some("1.21.2"), Some("paper")).is_err());
        assert!(plugin_server("paper-1.21.1", Some("1.21.1"), Some("purpur")).is_err());
        assert!(resolve_content_dir(game_dir, Some("plugins"), Some("paper-../escape")).is_err());
        assert!(validate_filename("LuckPerms.jar", Some("plugins")).is_ok());
        assert!(validate_filename("not-a-plugin.zip", Some("plugins")).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn test_sync_isolated_mods_for_launch() {
        let test_id = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let test_dir = std::env::temp_dir().join(format!("chill_sync_test_{}", test_id));
        let game_dir = test_dir.to_str().unwrap();

        // Invalid version ID should fail
        assert!(sync_isolated_mods_for_launch(game_dir, Some("../evil"), true).is_err());
        assert!(sync_isolated_mods_for_launch(game_dir, Some("bad:ver"), true).is_err());

        // Launch 1.20.1: put a mod in mods folder
        let mods_dir = test_dir.join("mods");
        let _ = fs::create_dir_all(&mods_dir);
        let mod_a = mods_dir.join("mod-a.jar");
        fs::write(&mod_a, b"mod_a_content").unwrap();

        // Sync for 1.20.1
        assert!(sync_isolated_mods_for_launch(game_dir, Some("1.20.1"), true).is_ok());
        // Verify mod-a is preserved in version_mods/1.20.1
        let v1_mod = test_dir
            .join("version_mods")
            .join("1.20.1")
            .join("mod-a.jar");
        assert!(v1_mod.exists());

        // Equal-size content changes must still be detected and preserved.
        fs::write(&mod_a, b"new_a_content").unwrap();
        assert!(sync_isolated_mods_for_launch(game_dir, Some("1.20.1"), true).is_ok());
        assert_eq!(fs::read(&v1_mod).unwrap(), b"new_a_content");

        // Now prepare version_mods/1.21 with mod-b.jar
        let v2_dir = test_dir.join("version_mods").join("1.21");
        let _ = fs::create_dir_all(&v2_dir);
        let v2_mod = v2_dir.join("mod-b.jar");
        fs::write(&v2_mod, b"mod_b_content").unwrap();

        // Switch to 1.21
        assert!(sync_isolated_mods_for_launch(game_dir, Some("1.21"), true).is_ok());
        // In mods/, mod-a should be gone, and mod-b should be present
        assert!(!mod_a.exists());
        assert!(mods_dir.join("mod-b.jar").exists());
        // In version_mods/1.20.1, mod-a must still exist!
        assert!(v1_mod.exists());

        // Clean up
        let _ = fs::remove_dir_all(&test_dir);
    }

    #[tokio::test]
    async fn isolated_toggle_and_delete_survive_relaunch_and_version_switch() {
        let root = std::env::temp_dir().join(format!("chill_mod_state_{}", uuid::Uuid::new_v4()));
        let game = root.to_str().unwrap().to_string();
        let library = resolve_mods_dir(&game, Some("1.20.1")).unwrap();
        fs::write(library.join("toggle.jar"), b"toggle mod").unwrap();
        fs::write(library.join("delete.jar"), b"delete mod").unwrap();
        sync_isolated_mods_for_launch(&game, Some("1.20.1"), true).unwrap();
        assert!(!toggle_mod(
            game.clone(),
            "toggle.jar".into(),
            Some("1.20.1".into()),
            Some("mods".into())
        )
        .await
        .unwrap());
        delete_mod(
            game.clone(),
            "delete.jar".into(),
            Some("1.20.1".into()),
            Some("mods".into()),
        )
        .await
        .unwrap();
        for version in ["1.20.1", "1.21", "1.20.1"] {
            sync_isolated_mods_for_launch(&game, Some(version), true).unwrap();
            assert!(!root.join("mods/toggle.jar").exists());
            assert!(!root.join("mods/delete.jar").exists());
            assert!(library.join("toggle.jar.disabled").exists());
            assert!(!library.join("delete.jar").exists());
        }
        toggle_mod(
            game.clone(),
            "toggle.jar.disabled".into(),
            Some("1.20.1".into()),
            Some("mods".into()),
        )
        .await
        .unwrap();
        sync_isolated_mods_for_launch(&game, Some("1.20.1"), true).unwrap();
        assert!(root.join("mods/toggle.jar").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn legacy_active_copies_do_not_restore_library_changes() {
        let root = std::env::temp_dir().join(format!("chill_mod_legacy_{}", uuid::Uuid::new_v4()));
        let game = root.to_str().unwrap();
        let library = resolve_mods_dir(game, Some("1.20.1")).unwrap();
        let active = resolve_mods_dir(game, None).unwrap();
        fs::write(active.join(".active_version"), "1.20.1").unwrap();
        fs::write(active.join("disabled.jar"), b"old active").unwrap();
        fs::write(active.join("deleted.jar"), b"old active").unwrap();
        fs::write(library.join("disabled.jar.disabled"), b"old active").unwrap();
        sync_isolated_mods_for_launch(game, Some("1.20.1"), true).unwrap();
        assert!(library.join("disabled.jar.disabled").exists());
        assert!(!library.join("disabled.jar").exists());
        assert!(!library.join("deleted.jar").exists());
        assert!(!active.join("disabled.jar").exists());
        assert!(!active.join("deleted.jar").exists());
        let recovery = fs::read_dir(root.join(".chilllauncher-mod-backups"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert_eq!(
            fs::read(recovery.join("deleted.jar")).unwrap(),
            b"old active"
        );
        // The snapshot makes migration one-shot; subsequent launches add no backups.
        sync_isolated_mods_for_launch(game, Some("1.20.1"), true).unwrap();
        assert_eq!(
            fs::read_dir(root.join(".chilllauncher-mod-backups"))
                .unwrap()
                .count(),
            1
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn manual_active_toggles_and_deletions_are_imported() {
        let root = std::env::temp_dir().join(format!("chill_mod_manual_{}", uuid::Uuid::new_v4()));
        let game = root.to_str().unwrap();
        let library = resolve_mods_dir(game, Some("1.20.1")).unwrap();
        fs::write(library.join("toggle.jar"), b"mod").unwrap();
        fs::write(library.join("delete.jar"), b"mod").unwrap();
        sync_isolated_mods_for_launch(game, Some("1.20.1"), true).unwrap();
        let active = root.join("mods");
        fs::rename(
            active.join("toggle.jar"),
            active.join("toggle.jar.disabled"),
        )
        .unwrap();
        fs::remove_file(active.join("delete.jar")).unwrap();
        fs::write(active.join("manual.jar"), b"new mod").unwrap();
        sync_isolated_mods_for_launch(game, Some("1.21"), true).unwrap();
        assert!(library.join("toggle.jar.disabled").exists());
        assert!(!library.join("toggle.jar").exists());
        assert!(!library.join("delete.jar").exists());
        assert_eq!(fs::read(library.join("manual.jar")).unwrap(), b"new mod");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn test_detect_mod_loader() {
        let dummy = Path::new("dummy");
        assert_eq!(
            detect_mod_loader(dummy, "sodium-fabric-mc1.20.1-0.5.8.jar"),
            Some("fabric".to_string())
        );
        assert_eq!(
            detect_mod_loader(dummy, "jer-forge-1.20.1-1.4.0.247.jar"),
            Some("forge".to_string())
        );
        assert_eq!(
            detect_mod_loader(dummy, "sodium-neoforge-2.0.4.jar"),
            Some("neoforge".to_string())
        );
        assert_eq!(
            detect_mod_loader(dummy, "cloth-config-11.1.118-fabric.jar"),
            Some("fabric".to_string())
        );
        assert_eq!(detect_mod_loader(dummy, "unknown-mod-1.0.jar"), None);
    }

    #[tokio::test]
    async fn test_toggle_all_mods() {
        let test_id = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let test_dir = std::env::temp_dir().join(format!("chill_toggle_all_test_{}", test_id));
        let game_dir = test_dir.to_str().unwrap().to_string();

        let mods_dir = test_dir.join("mods");
        let _ = fs::create_dir_all(&mods_dir);
        let m1 = mods_dir.join("mod1.jar");
        let m2 = mods_dir.join("mod2.jar");
        fs::write(&m1, b"1").unwrap();
        fs::write(&m2, b"2").unwrap();

        // Toggle all OFF
        let count_off = toggle_all_mods(game_dir.clone(), Some("mods".to_string()), None, false)
            .await
            .unwrap();
        assert_eq!(count_off, 2);
        assert!(!m1.exists());
        assert!(mods_dir.join("mod1.jar.disabled").exists());
        assert!(!m2.exists());
        assert!(mods_dir.join("mod2.jar.disabled").exists());

        // Toggle all ON
        let count_on = toggle_all_mods(game_dir.clone(), Some("mods".to_string()), None, true)
            .await
            .unwrap();
        assert_eq!(count_on, 2);
        assert!(m1.exists());
        assert!(!mods_dir.join("mod1.jar.disabled").exists());

        let _ = fs::remove_dir_all(&test_dir);
    }

    #[tokio::test]
    async fn test_toggle_maps() {
        let test_id = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let test_dir = std::env::temp_dir().join(format!("chill_toggle_maps_test_{}", test_id));
        let game_dir = test_dir.to_str().unwrap().to_string();

        let saves_dir = test_dir.join("saves");
        let _ = fs::create_dir_all(&saves_dir);
        let world_dir = saves_dir.join("MyWorld");
        let _ = fs::create_dir_all(&world_dir);
        let world_zip = saves_dir.join("SkyBlock.zip");
        fs::write(&world_zip, b"zip_content").unwrap();

        // 1. Single toggle OFF for directory
        let now_enabled = toggle_mod(
            game_dir.clone(),
            "MyWorld".to_string(),
            None,
            Some("maps".to_string()),
        )
        .await
        .unwrap();
        assert!(!now_enabled);
        assert!(!world_dir.exists());
        assert!(saves_dir.join("MyWorld.disabled").is_dir());

        // 2. Single toggle ON for directory
        let now_enabled = toggle_mod(
            game_dir.clone(),
            "MyWorld.disabled".to_string(),
            None,
            Some("maps".to_string()),
        )
        .await
        .unwrap();
        assert!(now_enabled);
        assert!(world_dir.is_dir());

        // 3. Toggle all OFF for maps
        let count_off = toggle_all_mods(game_dir.clone(), Some("maps".to_string()), None, false)
            .await
            .unwrap();
        assert_eq!(count_off, 2);
        assert!(saves_dir.join("MyWorld.disabled").is_dir());
        assert!(saves_dir.join("SkyBlock.zip.disabled").is_file());

        // 4. Toggle all ON for maps
        let count_on = toggle_all_mods(game_dir.clone(), Some("maps".to_string()), None, true)
            .await
            .unwrap();
        assert_eq!(count_on, 2);
        assert!(saves_dir.join("MyWorld").is_dir());
        assert!(saves_dir.join("SkyBlock.zip").is_file());

        let _ = fs::remove_dir_all(&test_dir);
    }

    #[tokio::test]
    async fn test_toggle_modpacks() {
        let test_id = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let test_dir = std::env::temp_dir().join(format!("chill_toggle_modpack_test_{}", test_id));
        let game_dir = test_dir.to_str().unwrap().to_string();

        let mods_dir = test_dir.join("mods");
        let _ = fs::create_dir_all(&mods_dir);
        let pack_mod = mods_dir.join("pack-mod.jar");
        fs::write(&pack_mod, b"jar").unwrap();

        let record = ModpackRecord {
            id: "testpack".to_string(),
            name: "Test Pack".to_string(),
            version: "1.0".to_string(),
            summary: None,
            enabled: true,
            files: vec!["mods/pack-mod.jar".to_string()],
            file_hashes: HashMap::new(),
            installed_at: 100,
            total_size: 1000,
            loader: Some("fabric".to_string()),
        };
        save_installed_modpacks(&test_dir, &[record]).unwrap();

        // 1. Single toggle OFF
        let now_enabled = toggle_mod(
            game_dir.clone(),
            "testpack.modpack".to_string(),
            None,
            Some("modpacks".to_string()),
        )
        .await
        .unwrap();
        assert!(!now_enabled);
        assert!(!pack_mod.exists());
        assert!(mods_dir.join("pack-mod.jar.disabled").is_file());

        // 2. Single toggle ON
        let now_enabled = toggle_mod(
            game_dir.clone(),
            "testpack.modpack".to_string(),
            None,
            Some("modpacks".to_string()),
        )
        .await
        .unwrap();
        assert!(now_enabled);
        assert!(pack_mod.is_file());

        // 3. Toggle all OFF
        let count_off =
            toggle_all_mods(game_dir.clone(), Some("modpacks".to_string()), None, false)
                .await
                .unwrap();
        assert_eq!(count_off, 1);
        assert!(mods_dir.join("pack-mod.jar.disabled").is_file());

        // 4. Toggle all ON
        let count_on = toggle_all_mods(game_dir.clone(), Some("modpacks".to_string()), None, true)
            .await
            .unwrap();
        assert_eq!(count_on, 1);
        assert!(pack_mod.is_file());

        let _ = fs::remove_dir_all(&test_dir);
    }

    #[tokio::test]
    async fn test_delete_modpack_preserves_modified_and_shared_files() {
        let test_id = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let test_dir = std::env::temp_dir().join(format!("chill_delete_modpack_test_{}", test_id));
        let mods_dir = test_dir.join("mods");
        fs::create_dir_all(&mods_dir).unwrap();

        let owned = mods_dir.join("owned.jar");
        let modified = mods_dir.join("modified.jar");
        let shared = mods_dir.join("shared.jar");
        fs::write(&owned, b"owned").unwrap();
        fs::write(&modified, b"original").unwrap();
        fs::write(&shared, b"shared").unwrap();

        let mut first_hashes = HashMap::new();
        first_hashes.insert("mods/owned.jar".to_string(), file_sha512(&owned).unwrap());
        first_hashes.insert(
            "mods/modified.jar".to_string(),
            file_sha512(&modified).unwrap(),
        );
        first_hashes.insert("mods/shared.jar".to_string(), file_sha512(&shared).unwrap());
        let mut second_hashes = HashMap::new();
        second_hashes.insert("mods/shared.jar".to_string(), file_sha512(&shared).unwrap());

        let record = |id: &str, files: Vec<&str>, hashes: HashMap<String, String>| ModpackRecord {
            id: id.to_string(),
            name: id.to_string(),
            version: "1".to_string(),
            summary: None,
            enabled: true,
            files: files.into_iter().map(str::to_string).collect(),
            file_hashes: hashes,
            installed_at: 1,
            total_size: 1,
            loader: None,
        };
        save_installed_modpacks(
            &test_dir,
            &[
                record(
                    "first",
                    vec!["mods/owned.jar", "mods/modified.jar", "mods/shared.jar"],
                    first_hashes,
                ),
                record("second", vec!["mods/shared.jar"], second_hashes),
            ],
        )
        .unwrap();

        fs::write(&modified, b"user change").unwrap();
        delete_mod(
            test_dir.to_string_lossy().to_string(),
            "first.modpack".to_string(),
            None,
            Some("modpacks".to_string()),
        )
        .await
        .unwrap();

        assert!(!owned.exists());
        assert!(modified.exists());
        assert!(shared.exists());
        let remaining = load_installed_modpacks(&test_dir).unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, "second");
        let _ = fs::remove_dir_all(&test_dir);
    }
}
