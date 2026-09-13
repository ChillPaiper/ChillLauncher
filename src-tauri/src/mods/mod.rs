use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::fs;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModFile {
    pub filename: String,
    pub name: String,
    pub enabled: bool,
    pub size: u64,
    pub modified: u64,
}

/// Normalizes content type to a canonical category: "mods", "shaders", or "resourcepacks".
pub fn normalize_content_type(content_type: Option<&str>) -> &'static str {
    match content_type.map(|s| s.trim().to_lowercase()).as_deref() {
        Some("shader") | Some("shaders") | Some("shaderpack") | Some("shaderpacks") => "shaders",
        Some("resourcepack") | Some("resourcepacks") | Some("textures") | Some("texturepack") | Some("texturepacks") => "resourcepacks",
        _ => "mods",
    }
}

/// Validates game_dir and resolves folder path safely against path traversal.
pub fn resolve_content_dir(game_dir: &str, content_type: Option<&str>, subfolder: Option<&str>) -> Result<PathBuf, String> {
    let trimmed = game_dir.trim();
    if trimmed.is_empty() {
        return Err("Game directory cannot be empty".to_string());
    }
    if trimmed.starts_with(r"\\") || trimmed.starts_with("//") {
        return Err("Network and UNC paths are not allowed".to_string());
    }
    let p = Path::new(trimmed);
    if !p.is_absolute() {
        return Err("Game directory path must be absolute".to_string());
    }
    for comp in p.components() {
        if let std::path::Component::ParentDir = comp {
            return Err("Path traversal components (..) are not allowed".to_string());
        }
    }

    let category = normalize_content_type(content_type);
    match category {
        "shaders" => Ok(p.join("shaderpacks")),
        "resourcepacks" => Ok(p.join("resourcepacks")),
        _ => {
            if let Some(sub) = subfolder {
                let sub_trimmed = sub.trim();
                if !sub_trimmed.is_empty() {
                    if sub_trimmed.contains("..") || sub_trimmed.contains('/') || sub_trimmed.contains('\\') || sub_trimmed.contains(':') {
                        return Err("Invalid subfolder name".to_string());
                    }
                    // Isolated folder per version
                    return Ok(p.join("version_mods").join(sub_trimmed));
                }
            }
            // Default global mods folder
            Ok(p.join("mods"))
        }
    }
}

/// Backward compatibility wrapper for resolving mods directory.
#[allow(dead_code)]
pub fn resolve_mods_dir(game_dir: &str, subfolder: Option<&str>) -> Result<PathBuf, String> {
    resolve_content_dir(game_dir, Some("mods"), subfolder)
}

/// Validates a filename against path traversal and ensures acceptable extension.
/// For mods: .jar or .jar.disabled
/// For shaders/resourcepacks: .zip or .zip.disabled
pub fn validate_filename<'a>(filename: &'a str, content_type: Option<&str>) -> Result<&'a str, String> {
    let trimmed = filename.trim();
    if trimmed.is_empty() {
        return Err("Filename cannot be empty".to_string());
    }
    if trimmed.contains("..") || trimmed.contains('/') || trimmed.contains('\\') {
        return Err("Path traversal characters not allowed in filename".to_string());
    }

    let category = normalize_content_type(content_type);
    if category == "mods" {
        if !trimmed.ends_with(".jar") && !trimmed.ends_with(".jar.disabled") {
            return Err("Mod file must have .jar or .jar.disabled extension".to_string());
        }
    } else {
        if !trimmed.ends_with(".zip") && !trimmed.ends_with(".zip.disabled") {
            return Err("File must have .zip or .zip.disabled extension".to_string());
        }
    }
    Ok(trimmed)
}

/// Lists all items in the specified directory (mods, shaders, or resourcepacks).
#[tauri::command]
pub async fn list_mods(
    game_dir: String,
    subfolder: Option<String>,
    content_type: Option<String>,
) -> Result<Vec<ModFile>, String> {
    let target_dir = resolve_content_dir(&game_dir, content_type.as_deref(), subfolder.as_deref())?;

    if !target_dir.exists() {
        return Ok(Vec::new());
    }

    let read_dir = fs::read_dir(&target_dir).map_err(|e| format!("Failed to read directory: {}", e))?;
    let mut list = Vec::new();
    let category = normalize_content_type(content_type.as_deref());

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
        let (is_enabled, is_disabled) = if category == "mods" {
            (filename.ends_with(".jar"), filename.ends_with(".jar.disabled"))
        } else {
            (filename.ends_with(".zip"), filename.ends_with(".zip.disabled"))
        };

        if !is_enabled && !is_disabled {
            continue;
        }

        let clean_name = if category == "mods" {
            if is_disabled {
                filename.trim_end_matches(".disabled").trim_end_matches(".jar").to_string()
            } else {
                filename.trim_end_matches(".jar").to_string()
            }
        } else {
            if is_disabled {
                filename.trim_end_matches(".disabled").trim_end_matches(".zip").to_string()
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

        list.push(ModFile {
            filename,
            name: clean_name,
            enabled: is_enabled,
            size,
            modified,
        });
    }

    list.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok(list)
}

/// Toggles a file between enabled and disabled state.
#[tauri::command]
pub async fn toggle_mod(
    game_dir: String,
    filename: String,
    subfolder: Option<String>,
    content_type: Option<String>,
) -> Result<bool, String> {
    let valid_name = validate_filename(&filename, content_type.as_deref())?;
    let target_dir = resolve_content_dir(&game_dir, content_type.as_deref(), subfolder.as_deref())?;

    let current_path = target_dir.join(valid_name);
    if !current_path.is_file() {
        return Err(format!("File does not exist: {}", valid_name));
    }

    let category = normalize_content_type(content_type.as_deref());
    let (new_name, now_enabled) = if category == "mods" {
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
        return Err(format!("Target file already exists: {}", new_name));
    }

    fs::rename(&current_path, &target_path)
        .map_err(|e| format!("Failed to rename file: {}", e))?;

    Ok(now_enabled)
}

/// Deletes a file safely.
#[tauri::command]
pub async fn delete_mod(
    game_dir: String,
    filename: String,
    subfolder: Option<String>,
    content_type: Option<String>,
) -> Result<(), String> {
    let valid_name = validate_filename(&filename, content_type.as_deref())?;
    let target_dir = resolve_content_dir(&game_dir, content_type.as_deref(), subfolder.as_deref())?;

    let file_path = target_dir.join(valid_name);
    if !file_path.is_file() {
        return Err(format!("File does not exist: {}", valid_name));
    }

    fs::remove_file(&file_path).map_err(|e| format!("Failed to delete file: {}", e))?;
    Ok(())
}

/// Downloads a mod, shader, or resource pack directly from verified HTTPS URLs into the appropriate directory.
#[tauri::command]
pub async fn download_mod_file(
    game_dir: String,
    url: String,
    filename: String,
    subfolder: Option<String>,
    content_type: Option<String>,
) -> Result<(), String> {
    // Validate domain whitelist
    let parsed_url = reqwest::Url::parse(&url).map_err(|e| format!("Invalid URL: {}", e))?;
    if parsed_url.scheme() != "https" {
        return Err("Only secure HTTPS URLs are allowed".to_string());
    }
    let host = parsed_url.host_str().unwrap_or("");
    let is_trusted = host == "cdn.modrinth.com"
        || host.ends_with(".modrinth.com")
        || host == "edge.forgecdn.net"
        || host.ends_with(".forgecdn.net")
        || host == "mediafilez.forgecdn.net";
    if !is_trusted {
        return Err(format!("Downloading from host '{}' is not permitted", host));
    }

    let category = normalize_content_type(content_type.as_deref());
    let valid_name = validate_filename(&filename, content_type.as_deref())?;

    if category == "mods" {
        if !valid_name.ends_with(".jar") {
            return Err("Mod download must be a .jar file".to_string());
        }
    } else {
        if !valid_name.ends_with(".zip") {
            return Err("Shader and resourcepack download must be a .zip file".to_string());
        }
    }

    let target_dir = resolve_content_dir(&game_dir, content_type.as_deref(), subfolder.as_deref())?;
    fs::create_dir_all(&target_dir).map_err(|e| format!("Failed to create destination directory: {}", e))?;

    let client = reqwest::Client::builder()
        .user_agent("ChillLauncher/0.8.0 (contact@chilllauncher.local)")
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            let host = attempt.url().host_str().unwrap_or("");
            let is_trusted = host == "cdn.modrinth.com"
                || host.ends_with(".modrinth.com")
                || host == "edge.forgecdn.net"
                || host.ends_with(".forgecdn.net")
                || host == "mediafilez.forgecdn.net";
            if is_trusted {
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
        return Err(format!("Download failed with status code: {}", response.status()));
    }

    const MAX_CONTENT_SIZE: u64 = 500 * 1024 * 1024; // 500 MB
    if let Some(cl) = response.content_length() {
        if cl > MAX_CONTENT_SIZE {
            return Err(format!("File too large ({} MB > 500 MB limit)", cl / (1024 * 1024)));
        }
    }

    let dest_path = target_dir.join(&valid_name);
    let temp_dest_path = target_dir.join(format!("{}.tmp", valid_name));
    let mut file = fs::File::create(&temp_dest_path).map_err(|e| e.to_string())?;

    use futures::StreamExt;
    use std::io::Write;
    let mut stream = response.bytes_stream();
    let mut downloaded: u64 = 0;
    while let Some(chunk_res) = stream.next().await {
        let chunk = chunk_res.map_err(|e| format!("Download stream error: {}", e))?;
        downloaded += chunk.len() as u64;
        if downloaded > MAX_CONTENT_SIZE {
            let _ = fs::remove_file(&temp_dest_path);
            return Err("Download exceeded maximum allowed size (500 MB)".to_string());
        }
        file.write_all(&chunk).map_err(|e| e.to_string())?;
    }
    drop(file);

    fs::rename(&temp_dest_path, &dest_path).map_err(|e| format!("Failed to finalize downloaded file: {}", e))?;

    Ok(())
}

/// Synchronizes mods for launch when version isolation is enabled.
/// Uses a .active_version marker in mods/ to avoid cross-version mod contamination.
pub fn sync_isolated_mods_for_launch(game_dir: &str, version_id: Option<&str>, isolate: bool) -> Result<(), String> {
    if !isolate {
        return Ok(());
    }

    let Some(ver) = version_id else {
        return Ok(());
    };
    let ver_clean = ver.trim();
    if ver_clean.is_empty() {
        return Ok(());
    }

    let p = Path::new(game_dir);
    let base_mods = p.join("mods");
    let version_mods = p.join("version_mods").join(ver_clean);
    let marker_file = base_mods.join(".active_version");

    fs::create_dir_all(&base_mods).map_err(|e| format!("Failed to create mods folder: {}", e))?;
    fs::create_dir_all(&version_mods).map_err(|e| format!("Failed to create version_mods folder: {}", e))?;

    let prev_active = if marker_file.exists() {
        fs::read_to_string(&marker_file).ok().map(|s| s.trim().to_string())
    } else {
        None
    };

    // 1. Sync any newly added or modified mods from base_mods back to the appropriate version folder:
    if let Some(ref prev) = prev_active {
        if prev != ver_clean && !prev.is_empty() {
            let prev_dir = p.join("version_mods").join(prev);
            let _ = fs::create_dir_all(&prev_dir);
            if let Ok(entries) = fs::read_dir(&base_mods) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_file() {
                        let fn_str = entry.file_name().to_string_lossy().to_string();
                        if fn_str.ends_with(".jar") || fn_str.ends_with(".jar.disabled") {
                            let target = prev_dir.join(&fn_str);
                            if !target.exists() {
                                let _ = fs::copy(&path, &target);
                            }
                        }
                    }
                }
            }
        } else {
            // Same version launched again: sync any user-added mods in base_mods into version_mods/<ver_clean>
            if let Ok(entries) = fs::read_dir(&base_mods) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_file() {
                        let fn_str = entry.file_name().to_string_lossy().to_string();
                        if fn_str.ends_with(".jar") || fn_str.ends_with(".jar.disabled") {
                            let target = version_mods.join(&fn_str);
                            if !target.exists() {
                                let _ = fs::copy(&path, &target);
                            }
                        }
                    }
                }
            }
        }
    } else {
        // First-time sync or no marker: if user manually added mods to base_mods, safely store them
        if let Ok(entries) = fs::read_dir(&base_mods) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_file() {
                    let fn_str = entry.file_name().to_string_lossy().to_string();
                    if fn_str.ends_with(".jar") || fn_str.ends_with(".jar.disabled") {
                        let target = version_mods.join(&fn_str);
                        if !target.exists() {
                            let _ = fs::copy(&path, &target);
                        }
                    }
                }
            }
        }
    }

    // 2. Clean base_mods: remove ALL leftover .jar or .jar.disabled files
    if let Ok(entries) = fs::read_dir(&base_mods) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() {
                let fn_str = entry.file_name().to_string_lossy().to_string();
                if fn_str.ends_with(".jar") || fn_str.ends_with(".jar.disabled") {
                    fs::remove_file(&path).map_err(|e| {
                        format!(
                            "Cannot prepare mods folder: file '{}' is locked or cannot be deleted ({}). Is Minecraft already running?",
                            entry.file_name().to_string_lossy(),
                            e
                        )
                    })?;
                }
            }
        }
    }

    // 3. Copy only enabled (.jar) files for the current version into base_mods
    if let Ok(entries) = fs::read_dir(&version_mods) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() {
                let filename = entry.file_name();
                let fn_str = filename.to_string_lossy();
                if fn_str.ends_with(".jar") {
                    let dest = base_mods.join(&filename);
                    fs::copy(&path, &dest).map_err(|e| {
                        format!("Failed to copy mod '{}' to active mods folder: {}", fn_str, e)
                    })?;
                }
            }
        }
    }

    // 4. Update the active version marker
    let _ = fs::write(&marker_file, ver_clean);

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
    }

    #[test]
    fn test_resolve_content_dir() {
        let res_mods = resolve_content_dir("C:/Games/Minecraft", Some("mods"), Some("1.20.1"));
        assert!(res_mods.is_ok());
        assert_eq!(res_mods.unwrap(), PathBuf::from("C:/Games/Minecraft/version_mods/1.20.1"));

        let global_mods = resolve_content_dir("C:/Games/Minecraft", Some("mods"), None);
        assert!(global_mods.is_ok());
        assert_eq!(global_mods.unwrap(), PathBuf::from("C:/Games/Minecraft/mods"));

        let shaders = resolve_content_dir("C:/Games/Minecraft", Some("shaders"), None);
        assert!(shaders.is_ok());
        assert_eq!(shaders.unwrap(), PathBuf::from("C:/Games/Minecraft/shaderpacks"));

        let rpacks = resolve_content_dir("C:/Games/Minecraft", Some("resourcepacks"), None);
        assert!(rpacks.is_ok());
        assert_eq!(rpacks.unwrap(), PathBuf::from("C:/Games/Minecraft/resourcepacks"));
    }
}
