/// Skin storage and management for ChillLauncher accounts.
/// Skins are saved locally in %APPDATA%/CraftLauncher/skins/<uuid>.png.
#[cfg(not(test))]
use crate::storage::accounts::app_data_dir;
use crate::storage::accounts::AccountStorage;
use base64::Engine;
use std::io::Read;
use std::path::{Path, PathBuf};

pub fn skins_dir() -> Result<PathBuf, String> {
    #[cfg(test)]
    let dir = std::env::temp_dir().join("chilllauncher-test-skins");
    #[cfg(not(test))]
    let dir = app_data_dir()
        .map_err(|error| error.to_string())?
        .join("skins");
    std::fs::create_dir_all(&dir)
        .map_err(|error| format!("Не удалось создать папку скинов: {error}"))?;
    let metadata = std::fs::symlink_metadata(&dir)
        .map_err(|error| format!("Не удалось проверить папку скинов: {error}"))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err("Папка скинов не является обычным каталогом".to_string());
    }
    Ok(dir)
}

fn normalize_model(model: &str) -> Result<&'static str, String> {
    match model {
        "classic" | "steve" => Ok("classic"),
        "slim" | "alex" => Ok("slim"),
        _ => Err("Invalid skin model".to_string()),
    }
}

pub(crate) fn read_regular_file_limited(path: &Path, max_size: u64) -> Result<Option<Vec<u8>>, String> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("Failed to inspect {}: {error}", path.display())),
    };
    if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
        return Err(format!("{} is not a regular file", path.display()));
    }
    if metadata.len() > max_size {
        return Err(format!("{} is too large", path.display()));
    }
    let bytes = std::fs::read(path)
        .map_err(|error| format!("Failed to read {}: {error}", path.display()))?;
    if bytes.len() as u64 > max_size {
        return Err(format!("{} is too large", path.display()));
    }
    Ok(Some(bytes))
}

fn remove_regular_file(path: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
                return Err(format!("{} is not a regular file", path.display()));
            }
            std::fs::remove_file(path)
                .map_err(|error| format!("Failed to remove {}: {error}", path.display()))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("Failed to inspect {}: {error}", path.display())),
    }
}

pub(crate) fn atomic_write_regular(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;

    let parent = path
        .parent()
        .ok_or_else(|| "Destination has no parent directory".to_string())?;
    std::fs::create_dir_all(parent)
        .map_err(|error| format!("Failed to create {}: {error}", parent.display()))?;
    let parent_metadata = std::fs::symlink_metadata(parent)
        .map_err(|error| format!("Failed to inspect {}: {error}", parent.display()))?;
    if parent_metadata.file_type().is_symlink() || !parent_metadata.is_dir() {
        return Err(format!("{} is not a regular directory", parent.display()));
    }

    let had_previous = match std::fs::symlink_metadata(path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
                return Err(format!("{} is not a regular file", path.display()));
            }
            true
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => return Err(format!("Failed to inspect {}: {error}", path.display())),
    };

    let unique = uuid::Uuid::new_v4().simple().to_string();
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("skin");
    let temporary = parent.join(format!(".{file_name}.{unique}.tmp"));
    let backup = parent.join(format!(".{file_name}.{unique}.bak"));
    let write_result = (|| -> Result<(), std::io::Error> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(error) = write_result {
        let _ = std::fs::remove_file(&temporary);
        return Err(format!("Failed to prepare {}: {error}", path.display()));
    }

    if had_previous {
        if let Err(error) = std::fs::rename(path, &backup) {
            let _ = std::fs::remove_file(&temporary);
            return Err(format!("Failed to replace {}: {error}", path.display()));
        }
    }
    if let Err(error) = std::fs::rename(&temporary, path) {
        let restore_error = if had_previous {
            std::fs::rename(&backup, path).err()
        } else {
            None
        };
        let _ = std::fs::remove_file(&temporary);
        return Err(format!(
            "Failed to write {}: {error}; restore failed: {}",
            path.display(),
            restore_error
                .map(|value| value.to_string())
                .unwrap_or_default()
        ));
    }
    if had_previous {
        if let Err(error) = std::fs::remove_file(&backup) {
            let remove_new_error = std::fs::remove_file(path).err();
            let restore_error = std::fs::rename(&backup, path).err();
            return Err(format!(
                "Failed to remove the backup for {}: {error}; cleanup failed: {}; restore failed: {}",
                path.display(),
                remove_new_error
                    .map(|value| value.to_string())
                    .unwrap_or_default(),
                restore_error
                    .map(|value| value.to_string())
                    .unwrap_or_default()
            ));
        }
    }
    Ok(())
}

fn ensure_child_directory(root: &Path, relative: &Path) -> Result<PathBuf, String> {
    if !root.is_absolute() {
        return Err("Game directory must be absolute".to_string());
    }
    let root_metadata = std::fs::symlink_metadata(root)
        .map_err(|error| format!("Failed to inspect {}: {error}", root.display()))?;
    if root_metadata.file_type().is_symlink() || !root_metadata.is_dir() {
        return Err(format!("{} is not a regular directory", root.display()));
    }

    let mut current = root.to_path_buf();
    for component in relative.components() {
        let std::path::Component::Normal(component) = component else {
            return Err("Unsafe relative directory path".to_string());
        };
        current.push(component);
        match std::fs::symlink_metadata(&current) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() || !metadata.is_dir() {
                    return Err(format!("{} is not a regular directory", current.display()));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                std::fs::create_dir(&current)
                    .map_err(|error| format!("Failed to create {}: {error}", current.display()))?;
            }
            Err(error) => {
                return Err(format!("Failed to inspect {}: {error}", current.display()));
            }
        }
    }
    Ok(current)
}

fn custom_skin_loader_installed(game_root: &Path) -> Result<bool, String> {
    let mods_dir = game_root.join("mods");
    let metadata = match std::fs::symlink_metadata(&mods_dir) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(format!("Failed to inspect {}: {error}", mods_dir.display())),
    };
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(format!("{} is not a regular directory", mods_dir.display()));
    }

    for (index, entry) in std::fs::read_dir(&mods_dir)
        .map_err(|error| format!("Failed to read {}: {error}", mods_dir.display()))?
        .enumerate()
    {
        if index >= 10_000 {
            return Err("Mods directory contains too many entries".to_string());
        }
        let entry = entry.map_err(|error| error.to_string())?;
        let file_type = entry.file_type().map_err(|error| error.to_string())?;
        if file_type.is_symlink() {
            return Err(format!(
                "Symbolic links are not allowed in the mods directory: {}",
                entry.path().display()
            ));
        }
        if !file_type.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if name.ends_with(".jar")
            && (name.contains("customskinloader") || name.contains("custom-skin-loader"))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

const CSL_OWNERSHIP_MANIFEST: &str = ".chilllauncher_owned.json";

fn validate_csl_owned_filename(name: &str) -> Result<(), String> {
    let path = Path::new(name);
    let mut components = path.components();
    let is_single_component = matches!(components.next(), Some(std::path::Component::Normal(_)))
        && components.next().is_none();
    let stem = name
        .strip_suffix(".png")
        .or_else(|| name.strip_suffix(".json"));
    if name.len() > 128
        || !is_single_component
        || stem.is_none()
        || !stem
            .unwrap_or_default()
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '_' | '-'))
    {
        return Err("Invalid CustomSkinLoader ownership entry".to_string());
    }
    Ok(())
}

fn load_csl_owned_files(directory: &Path) -> Result<Option<Vec<String>>, String> {
    let manifest_path = directory.join(CSL_OWNERSHIP_MANIFEST);
    let Some(bytes) = read_regular_file_limited(&manifest_path, 16 * 1024)? else {
        return Ok(None);
    };
    let files: Vec<String> = serde_json::from_slice(&bytes)
        .map_err(|error| format!("Invalid CustomSkinLoader ownership manifest: {error}"))?;
    if files.len() > 8 {
        return Err("CustomSkinLoader ownership manifest has too many entries".to_string());
    }
    let mut unique = std::collections::HashSet::new();
    for file in &files {
        validate_csl_owned_filename(file)?;
        if !unique.insert(file.as_str()) {
            return Err("CustomSkinLoader ownership manifest has duplicate entries".to_string());
        }
    }
    Ok(Some(files))
}

fn skin_pack_is_owned(pack_dir: &Path) -> Result<bool, String> {
    let marker = pack_dir.join(".chilllauncher_owned");
    if read_regular_file_limited(&marker, 128)?
        .is_some_and(|bytes| bytes == b"ChillLauncher skin pack")
    {
        return Ok(true);
    }
    let metadata = pack_dir.join("pack.mcmeta");
    let Some(bytes) = read_regular_file_limited(&metadata, 64 * 1024)? else {
        return Ok(false);
    };
    let value: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|error| format!("Invalid {}: {error}", metadata.display()))?;
    let Some(description) = value["pack"]["description"].as_str() else {
        return Ok(false);
    };

    // Builds prior to 1.1.5 wrote the Minecraft version after an em dash and
    // did not create the ownership marker. Accept that exact legacy prefix so
    // those launcher-created packs can be upgraded or removed safely.
    Ok(description == "ChillLauncher Custom Skin"
        || description.starts_with("ChillLauncher Custom Skin — "))
}

fn update_resource_pack_options(game_root: &Path, pack_id: Option<&str>) -> Result<(), String> {
    let options_path = game_root.join("options.txt");
    let existing = read_regular_file_limited(&options_path, 4 * 1024 * 1024)?;
    let mut lines = Vec::new();
    let mut found_resource_packs = false;
    if let Some(bytes) = existing.as_deref() {
        let content =
            std::str::from_utf8(bytes).map_err(|_| "options.txt is not valid UTF-8".to_string())?;
        for line in content.lines() {
            if let Some(json) = line.strip_prefix("resourcePacks:") {
                found_resource_packs = true;
                let mut packs = serde_json::from_str::<Vec<String>>(json.trim()).map_err(|_| {
                    "Cannot safely update malformed resourcePacks in options.txt".to_string()
                })?;
                packs
                    .retain(|pack| pack != "ChillLauncherSkin" && pack != "file/ChillLauncherSkin");
                if let Some(pack) = pack_id {
                    packs.insert(0, pack.to_string());
                }
                lines.push(format!(
                    "resourcePacks:{}",
                    serde_json::to_string(&packs).map_err(|error| error.to_string())?
                ));
            } else if let Some(json) = line.strip_prefix("incompatibleResourcePacks:") {
                let mut packs = serde_json::from_str::<Vec<String>>(json.trim()).map_err(|_| {
                    "Cannot safely update malformed incompatibleResourcePacks in options.txt"
                        .to_string()
                })?;
                packs
                    .retain(|pack| pack != "ChillLauncherSkin" && pack != "file/ChillLauncherSkin");
                lines.push(format!(
                    "incompatibleResourcePacks:{}",
                    serde_json::to_string(&packs).map_err(|error| error.to_string())?
                ));
            } else {
                lines.push(line.to_string());
            }
        }
    }

    if let Some(pack) = pack_id {
        if !found_resource_packs {
            lines.push(format!(
                "resourcePacks:{}",
                serde_json::to_string(&vec![pack, "vanilla"]).map_err(|error| error.to_string())?
            ));
        }
    } else if existing.is_none() {
        return Ok(());
    }

    let mut serialized = lines.join("\r\n");
    if !serialized.is_empty() {
        serialized.push_str("\r\n");
    }
    atomic_write_regular(&options_path, serialized.as_bytes())
}

fn remove_owned_skin_pack(game_root: &Path) -> Result<(), String> {
    let resourcepacks = ensure_child_directory(game_root, Path::new("resourcepacks"))?;
    let pack_dir = resourcepacks.join("ChillLauncherSkin");
    match std::fs::symlink_metadata(&pack_dir) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                return Err(format!("{} is not a regular directory", pack_dir.display()));
            }
            if !skin_pack_is_owned(&pack_dir)? {
                return Err(format!(
                    "Refusing to remove unowned resource pack {}",
                    pack_dir.display()
                ));
            }
            std::fs::remove_dir_all(&pack_dir)
                .map_err(|error| format!("Failed to remove {}: {error}", pack_dir.display()))?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("Failed to inspect {}: {error}", pack_dir.display())),
    }
    update_resource_pack_options(game_root, None)
}

/// Simple RFC 4648 Base64 encoder without external crate dependencies
fn to_base64(data: &[u8]) -> String {
    const CHARSET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut result = String::with_capacity((data.len() + 2) / 3 * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0];
        let b1 = if chunk.len() > 1 { chunk[1] } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] } else { 0 };

        result.push(CHARSET[(b0 >> 2) as usize] as char);
        result.push(CHARSET[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            result.push(CHARSET[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            result.push('=');
        }
        if chunk.len() > 2 {
            result.push(CHARSET[(b2 & 0x3f) as usize] as char);
        } else {
            result.push('=');
        }
    }
    result
}

fn to_data_url(png_bytes: &[u8]) -> String {
    format!("data:image/png;base64,{}", to_base64(png_bytes))
}

const MAX_REMOTE_SKIN_SIZE: usize = 2 * 1024 * 1024;
const MAX_REMOTE_PROFILE_SIZE: usize = 1024 * 1024;

async fn response_bytes_limited(
    mut response: reqwest::Response,
    limit: usize,
) -> Result<Vec<u8>, String> {
    if !response.status().is_success() {
        return Err(format!("Skin service returned HTTP {}", response.status()));
    }
    if response
        .content_length()
        .is_some_and(|length| length > limit as u64)
    {
        return Err("Skin service response is too large".to_string());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| error.to_string())? {
        if body.len().saturating_add(chunk.len()) > limit {
            return Err("Skin service response is too large".to_string());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn trusted_skin_url(value: &str) -> Result<reqwest::Url, String> {
    let normalized = value.replacen(
        "http://textures.minecraft.net/",
        "https://textures.minecraft.net/",
        1,
    );
    let url = reqwest::Url::parse(&normalized).map_err(|_| "Invalid skin URL".to_string())?;
    if url.scheme() != "https"
        || !matches!(
            url.host_str(),
            Some("textures.minecraft.net" | "skinsystem.ely.by")
        )
    {
        return Err("Untrusted skin URL".to_string());
    }
    Ok(url)
}

fn elyby_skin_redirect(original: &reqwest::Url, location: &str) -> Result<reqwest::Url, String> {
    if original.scheme() != "https"
        || original.host_str() != Some("skinsystem.ely.by")
        || !original.path().starts_with("/skins/")
    {
        return Err("Unexpected Ely.by skin redirect source".to_string());
    }
    let mut target =
        reqwest::Url::parse(location).map_err(|_| "Invalid Ely.by skin redirect".to_string())?;
    let texture_id = target
        .path()
        .strip_prefix("/storage/skins/")
        .and_then(|name| name.strip_suffix(".png"))
        .ok_or_else(|| "Unexpected Ely.by skin redirect path".to_string())?;
    if !matches!(target.scheme(), "http" | "https")
        || target.host_str() != Some("ely.by")
        || !target.username().is_empty()
        || target.password().is_some()
        || target.port().is_some()
        || target.query().is_some()
        || target.fragment().is_some()
        || !matches!(texture_id.len(), 32 | 64)
        || !texture_id.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err("Untrusted Ely.by skin redirect".to_string());
    }
    target
        .set_scheme("https")
        .map_err(|_| "Cannot use HTTPS for Ely.by skin redirect".to_string())?;
    Ok(target)
}

async fn microsoft_public_skin(
    client: &reqwest::Client,
    uuid: &str,
) -> Result<Option<(reqwest::Url, &'static str)>, String> {
    let uuid = uuid::Uuid::parse_str(uuid)
        .map_err(|_| "Invalid Microsoft account UUID".to_string())?
        .simple()
        .to_string();
    let profile_url = format!("https://sessionserver.mojang.com/session/minecraft/profile/{uuid}");
    let response = client
        .get(profile_url)
        .send()
        .await
        .map_err(|error| error.to_string())?;
    if matches!(
        response.status(),
        reqwest::StatusCode::NO_CONTENT | reqwest::StatusCode::NOT_FOUND
    ) {
        return Ok(None);
    }
    let body = response_bytes_limited(response, MAX_REMOTE_PROFILE_SIZE).await?;
    let profile: serde_json::Value =
        serde_json::from_slice(&body).map_err(|error| error.to_string())?;
    let encoded = profile["properties"]
        .as_array()
        .and_then(|properties| {
            properties
                .iter()
                .find(|property| property["name"].as_str() == Some("textures"))
        })
        .and_then(|property| property["value"].as_str())
        .ok_or_else(|| "Microsoft profile has no skin texture".to_string())?;
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|error| format!("Invalid Microsoft skin metadata: {error}"))?;
    if decoded.len() > MAX_REMOTE_PROFILE_SIZE {
        return Err("Microsoft skin metadata is too large".to_string());
    }
    let textures: serde_json::Value =
        serde_json::from_slice(&decoded).map_err(|error| error.to_string())?;
    let skin = &textures["textures"]["SKIN"];
    let url = trusted_skin_url(
        skin["url"]
            .as_str()
            .ok_or_else(|| "Microsoft profile has no skin URL".to_string())?,
    )?;
    let model = if skin["metadata"]["model"].as_str() == Some("slim") {
        "slim"
    } else {
        "classic"
    };
    Ok(Some((url, model)))
}

async fn fetch_official_skin(
    account: &serde_json::Value,
) -> Result<Option<(Vec<u8>, &'static str, String)>, String> {
    let account_type = account["type"].as_str().unwrap_or("offline");
    if account_type == "offline" {
        return Ok(None);
    }

    let client = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(5))
        .timeout(std::time::Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|error| error.to_string())?;
    let stored_model = normalize_model(account["skin_model"].as_str().unwrap_or("classic"))?;

    let (url, model, source) = if let Some(value) = account["skin_url"].as_str() {
        let source = if account_type == "microsoft" {
            "microsoft"
        } else {
            "elyby"
        };
        (trusted_skin_url(value)?, stored_model, source)
    } else if account_type == "microsoft" {
        let Some((url, model)) =
            microsoft_public_skin(&client, account["uuid"].as_str().unwrap_or_default()).await?
        else {
            return Ok(None);
        };
        (url, model, "microsoft")
    } else {
        let username = account["username"]
            .as_str()
            .ok_or_else(|| "Ely.by account has no username".to_string())?;
        let value = format!("https://skinsystem.ely.by/skins/{username}.png");
        (trusted_skin_url(&value)?, stored_model, "elyby")
    };

    let response = client
        .get(url.clone())
        .send()
        .await
        .map_err(|error| error.to_string())?;
    let response = if source == "elyby" && response.status().is_redirection() {
        let location = response
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|value| value.to_str().ok())
            .ok_or_else(|| "Ely.by skin redirect has no Location header".to_string())?;
        let redirected = elyby_skin_redirect(&url, location)?;
        client
            .get(redirected)
            .send()
            .await
            .map_err(|error| error.to_string())?
    } else {
        response
    };
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let bytes = response_bytes_limited(response, MAX_REMOTE_SKIN_SIZE).await?;
    parse_png_dimensions(&bytes)?;
    Ok(Some((bytes, source, model.to_string())))
}

// The last official skin each account got from Mojang or Ely.by. Those services are slow from
// some networks and sometimes drop a request; without a saved copy the launcher fell back to
// Steve or Alex until the next restart.
fn official_skin_cache(uuid: &str) -> Result<PathBuf, String> {
    Ok(skins_dir()?.join("official").join(format!("{uuid}.png")))
}

/// Forgets the saved official skin of an account (when the account is removed).
pub fn forget_official_skin(uuid: &str) -> Result<(), String> {
    validate_uuid(uuid)?;
    remove_regular_file(&official_skin_cache(uuid)?)
}

/// Validate PNG header and read dimensions (width, height)
fn parse_png_dimensions(bytes: &[u8]) -> Result<(u32, u32), String> {
    const PNG_MAGIC: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
    if bytes.len() < 45 {
        return Err("Файл слишком мал для изображения PNG".to_string());
    }
    if bytes.len() > 2 * 1024 * 1024 {
        return Err("Файл скина слишком большой (максимум 2 МБ)".to_string());
    }
    if &bytes[0..8] != PNG_MAGIC {
        return Err("Выбранный файл не является валидным изображением PNG".to_string());
    }

    let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    let mut reader = decoder
        .read_info()
        .map_err(|error| format!("Invalid PNG: {error}"))?;
    let width = reader.info().width;
    let height = reader.info().height;

    // Standard Minecraft skin resolutions
    if !((width == 64 && height == 64)
        || (width == 64 && height == 32)
        || (width == 128 && height == 128))
    {
        return Err(format!(
            "Неверный размер скина ({}x{}). Скин Minecraft должен быть 64x64 или 64x32 пикселей.",
            width, height
        ));
    }

    let output_size = reader
        .output_buffer_size()
        .ok_or_else(|| "PNG output size is too large".to_string())?;
    if output_size > 128 * 128 * 8 {
        return Err("PNG decoded output is too large".to_string());
    }
    let mut decoded = vec![0; output_size];
    reader
        .next_frame(&mut decoded)
        .map_err(|error| format!("Invalid PNG image data: {error}"))?;

    Ok((width, height))
}

fn validate_uuid(uuid: &str) -> Result<(), String> {
    if uuid.len() > 64 || uuid::Uuid::parse_str(uuid).is_err() {
        return Err("Недопустимый идентификатор аккаунта".to_string());
    }
    Ok(())
}

pub struct SkinStorage;

impl SkinStorage {
    fn resource_pack_format(game_dir: &str, version_id: &str) -> (u32, u32) {
        let client_jar = Path::new(game_dir)
            .join("versions")
            .join(version_id)
            .join(format!("{}.jar", version_id));
        if let Ok(file) = std::fs::File::open(client_jar) {
            if let Ok(mut archive) = zip::ZipArchive::new(file) {
                if let Ok(mut entry) = archive.by_name("version.json") {
                    let mut content = String::new();
                    if entry.read_to_string(&mut content).is_ok() {
                        if let Ok(version) = serde_json::from_str::<serde_json::Value>(&content) {
                            let resource = &version["pack_version"]["resource"];
                            if let Some(major) = resource.as_u64() {
                                return (major as u32, 0);
                            }
                            if let Some(value) = resource.as_f64() {
                                let major = value.floor() as u32;
                                let minor = ((value - value.floor()) * 10.0).round() as u32;
                                return (major, minor);
                            }
                            if let (Some(major), Some(minor)) =
                                (resource["major"].as_u64(), resource["minor"].as_u64())
                            {
                                return (major as u32, minor as u32);
                            }
                        }
                    }
                }
            }
        }

        let parts: Vec<u32> = version_id
            .split('.')
            .filter_map(|part| part.parse::<u32>().ok())
            .collect();
        match parts.as_slice() {
            [major, minor, ..] if *major >= 26 => {
                if *minor >= 2 {
                    (88, 0)
                } else {
                    (84, 0)
                }
            }
            [1, 21, patch, ..] if *patch >= 11 => (75, 0),
            [1, 21, patch, ..] if *patch >= 9 => (69, 0),
            [1, 21, patch, ..] if *patch >= 7 => (64, 0),
            [1, 21, 6, ..] => (63, 0),
            [1, 21, 5, ..] => (55, 0),
            [1, 21, 4, ..] => (46, 0),
            [1, 21, patch, ..] if *patch >= 2 => (42, 0),
            [1, 21, ..] => (34, 0),
            [1, 20, patch, ..] if *patch >= 5 => (32, 0),
            [1, 20, patch, ..] if *patch >= 3 => (22, 0),
            [1, 20, 2, ..] => (18, 0),
            [1, 20, ..] => (15, 0),
            [1, 19, patch, ..] if *patch >= 4 => (13, 0),
            [1, 19, 3, ..] => (12, 0),
            [1, 19, ..] => (9, 0),
            [1, 18, ..] => (8, 0),
            [1, 17, ..] => (7, 0),
            [1, 16, patch, ..] if *patch >= 2 => (6, 0),
            [1, 15, ..] | [1, 16, ..] => (5, 0),
            [1, 13, ..] | [1, 14, ..] => (4, 0),
            [1, 11, ..] | [1, 12, ..] => (3, 0),
            [1, 9, ..] | [1, 10, ..] => (2, 0),
            _ => (1, 0),
        }
    }

    /// Opens a native file dialog to choose a PNG skin file.
    pub async fn select_skin_file() -> Result<Option<String>, String> {
        let file = rfd::AsyncFileDialog::new()
            .set_title("Выберите файл скина Minecraft")
            .add_filter("Скин Minecraft (*.png)", &["png"])
            .pick_file()
            .await;

        Ok(file.map(|f| f.path().to_string_lossy().to_string()))
    }

    /// Saves a skin file for the specified account UUID.
    pub async fn save_skin(
        uuid: &str,
        source_path: &str,
        model: &str,
    ) -> Result<serde_json::Value, String> {
        validate_uuid(uuid)?;
        let source = Path::new(source_path);
        let bytes = read_regular_file_limited(source, 2 * 1024 * 1024)?
            .ok_or_else(|| "Skin file was not found".to_string())?;
        let (width, height) = parse_png_dimensions(&bytes)?;
        let target_path = skins_dir()?.join(format!("{}.png", uuid));
        let previous_skin = read_regular_file_limited(&target_path, 2 * 1024 * 1024)?;
        let normalized_model = normalize_model(model)?;
        let filename = source
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|name| name.len() <= 255 && !name.chars().any(char::is_control))
            .unwrap_or("skin.png")
            .to_string();

        let mut accounts = AccountStorage::load_all().map_err(|error| error.to_string())?;
        let account = accounts
            .as_array_mut()
            .and_then(|list| {
                list.iter_mut()
                    .find(|account| account["uuid"].as_str() == Some(uuid))
            })
            .ok_or_else(|| "Account was not found".to_string())?;
        let object = account
            .as_object_mut()
            .ok_or_else(|| "Account record is invalid".to_string())?;
        object.insert("has_custom_skin".to_string(), serde_json::json!(true));
        object.insert(
            "skin_model".to_string(),
            serde_json::json!(normalized_model),
        );
        object.insert("skin_filename".to_string(), serde_json::json!(filename));
        object.insert(
            "skin_updated_at".to_string(),
            serde_json::json!(chrono::Utc::now().timestamp()),
        );
        let updated_account = account.clone();

        atomic_write_regular(&target_path, &bytes)?;
        if let Err(error) = AccountStorage::save(updated_account) {
            let rollback = match previous_skin {
                Some(previous) => atomic_write_regular(&target_path, &previous),
                None => remove_regular_file(&target_path),
            };
            return Err(format!(
                "Failed to save skin settings: {error}; file rollback failed: {}",
                rollback.err().unwrap_or_default()
            ));
        }

        let data_url = to_data_url(&bytes);

        Ok(serde_json::json!({
            "uuid": uuid,
            "has_custom_skin": true,
            "skin_model": normalized_model,
            "data_url": data_url,
            "width": width,
            "height": height
        }))
    }

    /// Loads the custom skin data URL and model for an account if available.
    pub async fn get_skin(uuid: &str) -> Result<Option<serde_json::Value>, String> {
        validate_uuid(uuid)?;
        let skin_path = skins_dir()?.join(format!("{}.png", uuid));
        let accounts = AccountStorage::load_all().map_err(|error| error.to_string())?;
        let Some(account) = accounts.as_array().and_then(|list| {
            list.iter()
                .find(|account| account["uuid"].as_str() == Some(uuid))
        }) else {
            return Ok(None);
        };

        if let Some(bytes) = read_regular_file_limited(&skin_path, MAX_REMOTE_SKIN_SIZE as u64)? {
            let (width, height) = parse_png_dimensions(&bytes)?;
            let data_url = to_data_url(&bytes);
            let model = normalize_model(account["skin_model"].as_str().unwrap_or("classic"))?;

            return Ok(Some(serde_json::json!({
                "uuid": uuid,
                "has_custom_skin": true,
                "skin_source": "custom",
                "skin_model": model,
                "data_url": data_url,
                "width": width,
                "height": height
            })));
        }

        let cache = official_skin_cache(uuid)?;
        let saved = read_regular_file_limited(&cache, MAX_REMOTE_SKIN_SIZE as u64)?
            .filter(|bytes| parse_png_dimensions(bytes).is_ok());
        let fetched = match fetch_official_skin(account).await {
            // Without a saved copy to stand in, a dropped request gets one more try.
            Err(_) if saved.is_none() => fetch_official_skin(account).await,
            result => result,
        };
        let (bytes, source, model, cached) = match fetched {
            Ok(Some((bytes, source, model))) => {
                if saved.as_deref() != Some(bytes.as_slice()) {
                    if let Err(error) = atomic_write_regular(&cache, &bytes) {
                        eprintln!("Failed to save the official skin: {error}");
                    }
                }
                (bytes, source, model, false)
            }
            Ok(None) => {
                remove_regular_file(&cache)?;
                return Ok(None);
            }
            Err(error) => {
                let bytes = saved.ok_or(error)?;
                let source = if account["type"].as_str() == Some("microsoft") {
                    "microsoft"
                } else {
                    "elyby"
                };
                let model = normalize_model(account["skin_model"].as_str().unwrap_or("classic"))?;
                (bytes, source, model.to_string(), true)
            }
        };
        let (width, height) = parse_png_dimensions(&bytes)?;
        let data_url = to_data_url(&bytes);

        Ok(Some(serde_json::json!({
            "uuid": uuid,
            "has_custom_skin": false,
            "skin_source": source,
            "skin_model": model,
            "data_url": data_url,
            "width": width,
            "height": height,
            "cached": cached
        })))
    }

    /// Sets the skin model (classic/slim) for an account.
    pub async fn set_skin_model(uuid: &str, model: &str) -> Result<(), String> {
        validate_uuid(uuid)?;
        let normalized = normalize_model(model)?;
        let mut accounts = AccountStorage::load_all().map_err(|error| error.to_string())?;
        let account = accounts
            .as_array_mut()
            .and_then(|list| {
                list.iter_mut()
                    .find(|account| account["uuid"].as_str() == Some(uuid))
            })
            .ok_or_else(|| "Account was not found".to_string())?;
        account
            .as_object_mut()
            .ok_or_else(|| "Account record is invalid".to_string())?
            .insert("skin_model".to_string(), serde_json::json!(normalized));
        AccountStorage::save(account.clone()).map_err(|error| error.to_string())
    }

    /// Removes custom skin for an account.
    pub async fn delete_skin(uuid: &str) -> Result<(), String> {
        validate_uuid(uuid)?;
        let skin_path = skins_dir()?.join(format!("{}.png", uuid));
        let previous_skin = read_regular_file_limited(&skin_path, 2 * 1024 * 1024)?;
        let mut accounts = AccountStorage::load_all().map_err(|error| error.to_string())?;
        let account = accounts
            .as_array_mut()
            .and_then(|list| {
                list.iter_mut()
                    .find(|account| account["uuid"].as_str() == Some(uuid))
            })
            .ok_or_else(|| "Account was not found".to_string())?;
        let object = account
            .as_object_mut()
            .ok_or_else(|| "Account record is invalid".to_string())?;
        object.insert("has_custom_skin".to_string(), serde_json::json!(false));
        object.remove("skin_model");
        object.remove("skin_filename");
        object.remove("skin_updated_at");
        let updated_account = account.clone();

        remove_regular_file(&skin_path)?;
        if let Err(error) = AccountStorage::save(updated_account) {
            let rollback = match previous_skin {
                Some(previous) => atomic_write_regular(&skin_path, &previous),
                None => Ok(()),
            };
            return Err(format!(
                "Failed to save skin removal: {error}; file rollback failed: {}",
                rollback.err().unwrap_or_default()
            ));
        }
        Ok(())
    }

    /// Exports skin to a user selected path.
    pub async fn export_skin(uuid: &str) -> Result<Option<String>, String> {
        validate_uuid(uuid)?;
        let skin_path = skins_dir()?.join(format!("{}.png", uuid));
        let bytes = read_regular_file_limited(&skin_path, 2 * 1024 * 1024)?
            .ok_or_else(|| "Кастомный скин для этого профиля не найден".to_string())?;
        parse_png_dimensions(&bytes)?;

        let file = rfd::AsyncFileDialog::new()
            .set_title("Сохранить скин как...")
            .set_file_name(&format!("{}_skin.png", uuid))
            .add_filter("PNG Изображение (*.png)", &["png"])
            .save_file()
            .await;

        if let Some(dest) = file {
            std::fs::write(dest.path(), bytes)
                .map_err(|e| format!("Ошибка записи файла: {}", e))?;
            return Ok(Some(dest.path().to_string_lossy().to_string()));
        }

        Ok(None)
    }

    /// Injects the custom skin into the game folder.
    /// Primary method: resource pack with proper wide/slim directory separation and pack priority.
    /// Secondary: writes CustomSkinLoader config with model metadata for modded installs (Forge/Fabric).
    pub fn sync_skin_to_game(
        game_dir: &str,
        uuid: &str,
        username: &str,
        model: &str,
        version_id: &str,
    ) -> Result<(), String> {
        validate_uuid(uuid)?;
        if !(2..=16).contains(&username.len())
            || !username
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || character == '_')
        {
            return Err("Invalid Minecraft username".to_string());
        }
        crate::version::installed::validate_version_id(version_id)?;
        let game_root = Path::new(game_dir);
        ensure_child_directory(game_root, Path::new(""))?;

        let skin_file = skins_dir()?.join(format!("{}.png", uuid));
        let Some(skin_bytes) = read_regular_file_limited(&skin_file, 2 * 1024 * 1024)? else {
            return Ok(());
        };
        parse_png_dimensions(&skin_bytes)?;
        let normalized_model = normalize_model(model)?;

        // Prefer CustomSkinLoader when the mod is actually installed. This keeps the
        // skin scoped to this account instead of replacing vanilla player textures.
        if custom_skin_loader_installed(game_root)? {
            let csl_dir =
                ensure_child_directory(game_root, Path::new("CustomSkinLoader/LocalSkin/skins"))?;
            let csl_model = if normalized_model == "slim" {
                "slim"
            } else {
                "default"
            };
            let csl_meta = serde_json::json!({
                "skin": format!("{}.png", username),
                "model": csl_model
            });
            let csl_meta_bytes = serde_json::to_vec_pretty(&csl_meta).map_err(|e| e.to_string())?;
            let desired_files = vec![
                (format!("{}.png", username), skin_bytes.as_slice()),
                (format!("{}.png", uuid), skin_bytes.as_slice()),
                (format!("{}.json", username), csl_meta_bytes.as_slice()),
                (format!("{}.json", uuid), csl_meta_bytes.as_slice()),
            ];
            let previous_owned = load_csl_owned_files(&csl_dir)?.unwrap_or_default();
            let previous_owned_set: std::collections::HashSet<&str> =
                previous_owned.iter().map(String::as_str).collect();
            let desired_names: Vec<String> =
                desired_files.iter().map(|(name, _)| name.clone()).collect();
            let desired_name_set: std::collections::HashSet<&str> =
                desired_names.iter().map(String::as_str).collect();

            for (name, expected) in &desired_files {
                validate_csl_owned_filename(name)?;
                if !previous_owned_set.contains(name.as_str()) {
                    if let Some(existing) =
                        read_regular_file_limited(&csl_dir.join(name), 2 * 1024 * 1024)?
                    {
                        if existing != *expected {
                            return Err(format!(
                                "Refusing to overwrite an unowned CustomSkinLoader file: {}",
                                name
                            ));
                        }
                    }
                }
            }
            for stale in &previous_owned {
                if !desired_name_set.contains(stale.as_str()) {
                    remove_regular_file(&csl_dir.join(stale))?;
                }
            }
            for (name, contents) in &desired_files {
                atomic_write_regular(&csl_dir.join(name), contents)?;
            }
            let ownership_manifest =
                serde_json::to_vec_pretty(&desired_names).map_err(|error| error.to_string())?;
            atomic_write_regular(&csl_dir.join(CSL_OWNERSHIP_MANIFEST), &ownership_manifest)?;

            let csl_config_dir = ensure_child_directory(game_root, Path::new("CustomSkinLoader"))?;
            let csl_config_path = csl_config_dir.join("CustomSkinLoader.json");
            let csl_backup_path = csl_config_dir.join("CustomSkinLoader.json.chilllauncher.bak");
            let csl_created_marker = csl_config_dir.join(".chilllauncher_config_created");
            let local_skin_source = serde_json::json!({
                "type": "LocalSkin",
                "name": "LocalSkin",
                "directory": "LocalSkin",
                "enable": true
            });
            if let Some(config_bytes) = read_regular_file_limited(&csl_config_path, 1024 * 1024)? {
                let mut config: serde_json::Value = serde_json::from_slice(&config_bytes)
                    .map_err(|error| format!("Invalid CustomSkinLoader config: {error}"))?;
                let object = config
                    .as_object_mut()
                    .ok_or_else(|| "CustomSkinLoader config must be a JSON object".to_string())?;
                let loadlist = object
                    .entry("loadlist")
                    .or_insert_with(|| serde_json::json!([]))
                    .as_array_mut()
                    .ok_or_else(|| "CustomSkinLoader loadlist must be a JSON array".to_string())?;
                if !loadlist
                    .iter()
                    .any(|entry| entry["type"].as_str() == Some("LocalSkin"))
                {
                    if read_regular_file_limited(&csl_backup_path, 1024 * 1024)?.is_none() {
                        atomic_write_regular(&csl_backup_path, &config_bytes)?;
                    }
                    loadlist.insert(0, local_skin_source);
                    let serialized =
                        serde_json::to_vec_pretty(&config).map_err(|e| e.to_string())?;
                    atomic_write_regular(&csl_config_path, &serialized)?;
                }
            } else {
                let config = serde_json::json!({
                    "enable": true,
                    "loadlist": [local_skin_source]
                });
                let serialized = serde_json::to_vec_pretty(&config).map_err(|e| e.to_string())?;
                atomic_write_regular(&csl_config_path, &serialized)?;
                if let Err(error) =
                    atomic_write_regular(&csl_created_marker, b"created by ChillLauncher")
                {
                    let rollback = remove_regular_file(&csl_config_path).err();
                    return Err(format!(
                        "Failed to mark launcher-owned CustomSkinLoader config: {error}; rollback failed: {}",
                        rollback.unwrap_or_default()
                    ));
                }
            }

            remove_owned_skin_pack(game_root)?;
            return Ok(());
        }

        // Vanilla fallback: a launcher-owned resource pack. Minecraft has no
        // account-scoped local-skin API, so this fallback replaces default textures.
        let resourcepacks = ensure_child_directory(game_root, Path::new("resourcepacks"))?;
        let pack_dir = resourcepacks.join("ChillLauncherSkin");
        match std::fs::symlink_metadata(&pack_dir) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() || !metadata.is_dir() {
                    return Err(format!("{} is not a regular directory", pack_dir.display()));
                }
                if !skin_pack_is_owned(&pack_dir)? {
                    return Err(format!(
                        "Refusing to overwrite unowned resource pack {}",
                        pack_dir.display()
                    ));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                std::fs::create_dir(&pack_dir)
                    .map_err(|error| format!("Failed to create {}: {error}", pack_dir.display()))?;
            }
            Err(error) => {
                return Err(format!("Failed to inspect {}: {error}", pack_dir.display()));
            }
        }
        let wide_dir = ensure_child_directory(
            game_root,
            Path::new(
                "resourcepacks/ChillLauncherSkin/assets/minecraft/textures/entity/player/wide",
            ),
        )?;
        let slim_dir = ensure_child_directory(
            game_root,
            Path::new(
                "resourcepacks/ChillLauncherSkin/assets/minecraft/textures/entity/player/slim",
            ),
        )?;
        let entity_dir = ensure_child_directory(
            game_root,
            Path::new("resourcepacks/ChillLauncherSkin/assets/minecraft/textures/entity"),
        )?;

        let (pack_major, pack_minor) = Self::resource_pack_format(game_dir, version_id);
        let modern_pack_format = pack_major >= 65;
        let mcmeta = if modern_pack_format {
            serde_json::json!({
                "pack": {
                    "pack_format": pack_major,
                    "min_format": [pack_major, pack_minor],
                    "max_format": [pack_major, pack_minor],
                    "description": "ChillLauncher Custom Skin"
                }
            })
        } else {
            serde_json::json!({
                "pack": {
                    "pack_format": pack_major,
                    "description": "ChillLauncher Custom Skin"
                }
            })
        };
        let mcmeta = serde_json::to_vec_pretty(&mcmeta).map_err(|e| e.to_string())?;
        atomic_write_regular(&pack_dir.join("pack.mcmeta"), &mcmeta)?;
        atomic_write_regular(&pack_dir.join("pack.png"), &skin_bytes)?;
        atomic_write_regular(
            &pack_dir.join(".chilllauncher_owned"),
            b"ChillLauncher skin pack",
        )?;

        let default_models = [
            "alex", "ari", "efe", "kai", "makena", "noor", "steve", "sunny", "zuri",
        ];

        if normalized_model == "slim" {
            // Apply custom skin to slim player entities
            for name in &default_models {
                atomic_write_regular(&slim_dir.join(format!("{}.png", name)), &skin_bytes)?;
            }
            atomic_write_regular(&entity_dir.join("alex.png"), &skin_bytes)?;

            // Clean up wide textures so they don't apply to classic model
            for name in &default_models {
                remove_regular_file(&wide_dir.join(format!("{}.png", name)))?;
            }
            remove_regular_file(&entity_dir.join("steve.png"))?;
        } else {
            // Apply custom skin to wide (classic) player entities
            for name in &default_models {
                atomic_write_regular(&wide_dir.join(format!("{}.png", name)), &skin_bytes)?;
            }
            atomic_write_regular(&entity_dir.join("steve.png"), &skin_bytes)?;

            // Clean up slim textures so they don't apply to slim model
            for name in &default_models {
                remove_regular_file(&slim_dir.join(format!("{}.png", name)))?;
            }
            remove_regular_file(&entity_dir.join("alex.png"))?;
        }

        let pack_id = if pack_major <= 3 {
            "ChillLauncherSkin"
        } else {
            "file/ChillLauncherSkin"
        };
        update_resource_pack_options(game_root, Some(pack_id))?;
        Ok(())
    }

    /// Removes the custom skin resource pack and restores the original JAR if backup exists.
    pub fn remove_skin_from_game(
        game_dir: &str,
        version_id: Option<&str>,
        uuid: Option<&str>,
        username: Option<&str>,
    ) -> Result<(), String> {
        if let Some(version_id) = version_id {
            crate::version::installed::validate_version_id(version_id)?;
        }
        if let Some(uuid) = uuid {
            validate_uuid(uuid)?;
        }
        if let Some(username) = username {
            if !(2..=16).contains(&username.len())
                || !username
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric() || character == '_')
            {
                return Err("Invalid Minecraft username".to_string());
            }
        }

        let game_root = Path::new(game_dir);
        ensure_child_directory(game_root, Path::new(""))?;
        remove_owned_skin_pack(game_root)?;

        let csl_dir = ensure_child_directory(game_root, Path::new("CustomSkinLoader"))?;
        let csl_skins =
            ensure_child_directory(game_root, Path::new("CustomSkinLoader/LocalSkin/skins"))?;
        if let Some(owned_files) = load_csl_owned_files(&csl_skins)? {
            for file in owned_files {
                remove_regular_file(&csl_skins.join(file))?;
            }
            remove_regular_file(&csl_skins.join(CSL_OWNERSHIP_MANIFEST))?;
        } else {
            // Migration cleanup for skins written by older launcher builds.
            for identifier in [uuid, username].into_iter().flatten() {
                remove_regular_file(&csl_skins.join(format!("{}.png", identifier)))?;
                remove_regular_file(&csl_skins.join(format!("{}.json", identifier)))?;
            }
        }
        let csl_config = csl_dir.join("CustomSkinLoader.json");
        let csl_backup = csl_dir.join("CustomSkinLoader.json.chilllauncher.bak");
        let csl_created_marker = csl_dir.join(".chilllauncher_config_created");
        if let Some(backup) = read_regular_file_limited(&csl_backup, 1024 * 1024)? {
            let current =
                read_regular_file_limited(&csl_config, 1024 * 1024)?.ok_or_else(|| {
                    "CustomSkinLoader config is missing while its backup exists".to_string()
                })?;
            let current_json: serde_json::Value = serde_json::from_slice(&current)
                .map_err(|error| format!("Invalid CustomSkinLoader config: {error}"))?;
            let has_launcher_source = current_json["loadlist"].as_array().is_some_and(|entries| {
                entries
                    .iter()
                    .any(|entry| entry["type"].as_str() == Some("LocalSkin"))
            });
            if !has_launcher_source {
                return Err(
                    "Refusing to restore CustomSkinLoader backup because the current config is not launcher-managed"
                        .to_string(),
                );
            }
            let _: serde_json::Value = serde_json::from_slice(&backup)
                .map_err(|error| format!("Invalid CustomSkinLoader backup: {error}"))?;
            atomic_write_regular(&csl_config, &backup)?;
            remove_regular_file(&csl_backup)?;
        } else if let Some(marker) = read_regular_file_limited(&csl_created_marker, 128)? {
            if marker != b"created by ChillLauncher" {
                return Err("Invalid CustomSkinLoader ownership marker".to_string());
            }
            remove_regular_file(&csl_config)?;
            remove_regular_file(&csl_created_marker)?;
        }

        for directory in [csl_skins, csl_dir.join("LocalSkin"), csl_dir] {
            match std::fs::remove_dir(&directory) {
                Ok(()) => {}
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::DirectoryNotEmpty
                    ) => {}
                Err(error) => {
                    return Err(format!(
                        "Failed to remove empty directory {}: {error}",
                        directory.display()
                    ));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_only_the_elyby_skin_storage_redirect_over_https() {
        let source =
            reqwest::Url::parse("https://skinsystem.ely.by/skins/ChillPaiper.png").unwrap();
        let texture = "57f087f36a6166c3882eb93211ff99c0";
        let redirected = elyby_skin_redirect(
            &source,
            &format!("http://ely.by/storage/skins/{texture}.png"),
        )
        .unwrap();
        assert_eq!(
            redirected.as_str(),
            format!("https://ely.by/storage/skins/{texture}.png")
        );

        for location in [
            "http://evil.example/storage/skins/57f087f36a6166c3882eb93211ff99c0.png",
            "https://ely.by.evil.example/storage/skins/57f087f36a6166c3882eb93211ff99c0.png",
            "https://ely.by/storage/skins/not-a-texture.png",
            "https://ely.by/storage/skins/57f087f36a6166c3882eb93211ff99c0.png?token=bad",
        ] {
            assert!(elyby_skin_redirect(&source, location).is_err());
        }
    }

    #[test]
    fn recognizes_legacy_versioned_skin_pack() {
        let root = std::env::temp_dir().join(format!(
            "chill_legacy_skin_pack_test_{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("pack.mcmeta"),
            r#"{"pack":{"description":"ChillLauncher Custom Skin — 26.2"}}"#.as_bytes(),
        )
        .unwrap();

        assert!(skin_pack_is_owned(&root).unwrap());

        let _ = std::fs::remove_dir_all(root);
    }

    fn valid_test_skin() -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, 64, 64);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&vec![0x7f; 64 * 64 * 4]).unwrap();
        }
        bytes
    }

    #[test]
    fn forgets_a_saved_official_skin() {
        let uuid = uuid::Uuid::new_v4().simple().to_string();
        let path = official_skin_cache(&uuid).unwrap();
        assert!(path.starts_with(skins_dir().unwrap().join("official")));
        atomic_write_regular(&path, &valid_test_skin()).unwrap();

        forget_official_skin(&uuid).unwrap();
        assert!(!path.exists());
        forget_official_skin(&uuid).unwrap();
        assert!(forget_official_skin("../accounts").is_err());
    }

    #[test]
    fn test_sync_classic_and_slim_skin_separation() {
        let temp_dir =
            std::env::temp_dir().join(format!("test_skin_sync_{}", uuid::Uuid::new_v4()));
        let game_dir = temp_dir.to_str().unwrap();
        std::fs::create_dir_all(&temp_dir).unwrap();

        // Create options.txt with another pack already present
        let options_path = temp_dir.join("options.txt");
        std::fs::write(&options_path, "resourcePacks:[\"file/Faithful32\",\"vanilla\"]\r\nincompatibleResourcePacks:[\"file/ChillLauncherSkin\"]\r\n").unwrap();

        // Create dummy skin file in skins_dir
        let test_uuid = uuid::Uuid::new_v4().simple().to_string();
        let skin_path = skins_dir().unwrap().join(format!("{}.png", test_uuid));
        std::fs::write(&skin_path, valid_test_skin()).unwrap();

        // 1. Sync Classic skin to game
        let res =
            SkinStorage::sync_skin_to_game(game_dir, &test_uuid, "TestUser", "classic", "1.21.1");
        assert!(res.is_ok());

        let wide_makena = temp_dir
            .join("resourcepacks")
            .join("ChillLauncherSkin")
            .join("assets")
            .join("minecraft")
            .join("textures")
            .join("entity")
            .join("player")
            .join("wide")
            .join("makena.png");
        let slim_makena = temp_dir
            .join("resourcepacks")
            .join("ChillLauncherSkin")
            .join("assets")
            .join("minecraft")
            .join("textures")
            .join("entity")
            .join("player")
            .join("slim")
            .join("makena.png");
        let entity_steve = temp_dir
            .join("resourcepacks")
            .join("ChillLauncherSkin")
            .join("assets")
            .join("minecraft")
            .join("textures")
            .join("entity")
            .join("steve.png");
        let entity_alex = temp_dir
            .join("resourcepacks")
            .join("ChillLauncherSkin")
            .join("assets")
            .join("minecraft")
            .join("textures")
            .join("entity")
            .join("alex.png");

        assert!(
            wide_makena.exists(),
            "wide/makena.png should exist for classic model"
        );
        assert!(
            entity_steve.exists(),
            "entity/steve.png should exist for classic model"
        );
        assert!(
            !slim_makena.exists(),
            "slim/makena.png should NOT exist for classic model"
        );
        assert!(
            !entity_alex.exists(),
            "entity/alex.png should NOT exist for classic model"
        );

        // Verify options.txt priority (ChillLauncherSkin is at index 0, ahead of Faithful32)
        let options_content = std::fs::read_to_string(&options_path).unwrap();
        assert!(options_content
            .contains(r#"resourcePacks:["file/ChillLauncherSkin","file/Faithful32","vanilla"]"#));
        assert!(options_content.contains(r#"incompatibleResourcePacks:[]"#));

        // CustomSkinLoader files are not created unless the mod is installed.
        let csl_json_path = temp_dir
            .join("CustomSkinLoader")
            .join("LocalSkin")
            .join("skins")
            .join("TestUser.json");
        assert!(!csl_json_path.exists());

        // 2. Switch model to Slim without restarting
        let res_slim =
            SkinStorage::sync_skin_to_game(game_dir, &test_uuid, "TestUser", "slim", "1.21.1");
        assert!(res_slim.is_ok());

        assert!(
            !wide_makena.exists(),
            "wide/makena.png should be removed after switching to slim"
        );
        assert!(
            !entity_steve.exists(),
            "entity/steve.png should be removed after switching to slim"
        );
        assert!(
            slim_makena.exists(),
            "slim/makena.png should exist for slim model"
        );
        assert!(
            entity_alex.exists(),
            "entity/alex.png should exist for slim model"
        );

        // Installing CustomSkinLoader switches to account-scoped files and removes
        // the global resource-pack fallback.
        let mods_dir = temp_dir.join("mods");
        std::fs::create_dir_all(&mods_dir).unwrap();
        std::fs::write(mods_dir.join("CustomSkinLoader-test.jar"), b"test").unwrap();
        let csl_result =
            SkinStorage::sync_skin_to_game(game_dir, &test_uuid, "TestUser", "slim", "1.21.1");
        assert!(csl_result.is_ok());
        assert!(csl_json_path.exists());
        let csl_content_slim = std::fs::read_to_string(&csl_json_path).unwrap();
        assert!(csl_content_slim.contains(r#""model": "slim""#));
        assert!(!temp_dir
            .join("resourcepacks")
            .join("ChillLauncherSkin")
            .exists());

        // 3. Remove skin
        let remove_res =
            SkinStorage::remove_skin_from_game(game_dir, None, Some(&test_uuid), Some("TestUser"));
        assert!(remove_res.is_ok());

        let pack_dir = temp_dir.join("resourcepacks").join("ChillLauncherSkin");
        assert!(!pack_dir.exists());

        let options_after = std::fs::read_to_string(&options_path).unwrap();
        assert!(!options_after.contains("ChillLauncherSkin"));

        // Cleanup
        let _ = std::fs::remove_file(&skin_path);
        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
