//! Small, data-only seasonal themes served by the download site.
//! The launcher never executes remote CSS or accepts a URL or filesystem path
//! from the frontend for theme operations.

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tauri::Manager;

const THEME_ORIGIN: &str = "https://download.chillpaiper.ru/themes/v2";
const THEME_IDS: [&str; 7] = [
    "autumn",
    "halloween",
    "winter",
    "new-year",
    "spring",
    "summer",
    "end",
];
const MAX_THEME_BYTES: usize = 16 * 1024;
const MAX_ART_BYTES: usize = 8 * 1024 * 1024;
const MAX_DECODED_ART_BYTES: usize = 2048 * 2048 * 4;
const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

fn has_art(id: &str) -> bool {
    valid_id(id)
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThemePalette {
    bg: String,
    frame: String,
    sidebar: String,
    panel: String,
    panel_alt: String,
    border: String,
    text: String,
    muted: String,
    accent: String,
    accent_light: String,
    accent_ink: String,
    accent_shadow: String,
    highlight: String,
    glow: String,
    hero1: String,
    hero2: String,
    hero3: String,
}

impl ThemePalette {
    fn valid(&self) -> bool {
        [
            &self.bg,
            &self.frame,
            &self.sidebar,
            &self.panel,
            &self.panel_alt,
            &self.border,
            &self.text,
            &self.muted,
            &self.accent,
            &self.accent_light,
            &self.accent_ink,
            &self.accent_shadow,
            &self.highlight,
            &self.glow,
            &self.hero1,
            &self.hero2,
            &self.hero3,
        ]
        .into_iter()
        .all(|color| {
            color.len() == 7
                && color.as_bytes()[0] == b'#'
                && color.as_bytes()[1..]
                    .iter()
                    .all(|byte| byte.is_ascii_hexdigit())
        })
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeData {
    id: String,
    name: String,
    description: String,
    version: u32,
    #[serde(default)]
    revision: u32,
    palette: ThemePalette,
}

fn valid_id(id: &str) -> bool {
    THEME_IDS.contains(&id)
}

fn validate_text(value: &str, max_chars: usize) -> bool {
    !value.trim().is_empty()
        && value.trim() == value
        && value.chars().count() <= max_chars
        && !value.chars().any(char::is_control)
}

fn parse_theme(bytes: &[u8], expected_id: &str) -> Result<ThemeData, String> {
    if bytes.is_empty() || bytes.len() > MAX_THEME_BYTES {
        return Err("Theme file has an invalid size".into());
    }
    let theme: ThemeData =
        serde_json::from_slice(bytes).map_err(|_| "Theme file is invalid JSON".to_string())?;
    if theme.id != expected_id
        || !valid_id(&theme.id)
        || theme.version != 1
        || !validate_text(&theme.name, 40)
        || !validate_text(&theme.description, 200)
        || !theme.palette.valid()
    {
        return Err("Theme file failed validation".into());
    }
    Ok(theme)
}

fn theme_directory(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    let base = app
        .path()
        .app_data_dir()
        .map_err(|error| error.to_string())?;
    std::fs::create_dir_all(&base).map_err(|error| error.to_string())?;
    let metadata = std::fs::symlink_metadata(&base).map_err(|error| error.to_string())?;
    if !metadata.file_type().is_dir() || metadata.file_type().is_symlink() {
        return Err("Theme data directory is not a regular directory".into());
    }
    crate::path_safety::child_directory(&base, &["themes", "v1"], true)
        .map_err(|error| error.to_string())
}

fn theme_file(dir: &Path, id: &str) -> Result<PathBuf, String> {
    if !valid_id(id) {
        return Err("Unknown theme".into());
    }
    Ok(dir.join(format!("{id}.json")))
}

fn art_file(dir: &Path, id: &str) -> Result<PathBuf, String> {
    if !has_art(id) {
        return Err("This theme has no seasonal artwork".into());
    }
    Ok(dir.join(format!("{id}.png")))
}

fn read_bounded_file(path: &Path, max_bytes: usize) -> Result<Option<Vec<u8>>, String> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    if !metadata.file_type().is_file() || metadata.len() > max_bytes as u64 {
        return Err("Theme cache contains an invalid file".into());
    }
    let file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    file.take(max_bytes as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() > max_bytes {
        return Err("Theme cache file is too large".into());
    }
    Ok(Some(bytes))
}

fn read_regular_file(path: &Path) -> Result<Option<Vec<u8>>, String> {
    read_bounded_file(path, MAX_THEME_BYTES)
}

fn cache_file_exists(path: &Path) -> Result<bool, String> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_file() => Ok(true),
        Ok(_) => Err("Theme cache contains an invalid file".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.to_string()),
    }
}

fn validate_art(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() < 32 || bytes.len() > MAX_ART_BYTES || !bytes.starts_with(PNG_MAGIC) {
        return Err("Theme artwork is not a valid PNG".into());
    }
    let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    let mut reader = decoder
        .read_info()
        .map_err(|error| format!("Invalid theme PNG: {error}"))?;
    let info = reader.info();
    if info.width < 512
        || info.width > 2048
        || info.height != info.width
        || info.color_type != png::ColorType::Rgba
    {
        return Err("Theme artwork must be a transparent square PNG".into());
    }
    let output_size = reader
        .output_buffer_size()
        .ok_or("Theme artwork is too large to decode")?;
    if output_size > MAX_DECODED_ART_BYTES {
        return Err("Theme artwork is too large to decode".into());
    }
    let mut decoded = vec![0; output_size];
    reader
        .next_frame(&mut decoded)
        .map_err(|error| format!("Invalid theme PNG data: {error}"))?;
    if decoded.get(3).is_none_or(|alpha| *alpha > 64) {
        return Err("Theme artwork needs a transparent background".into());
    }
    Ok(())
}

fn read_art_file(path: &Path) -> Result<Option<Vec<u8>>, String> {
    let bytes = read_bounded_file(path, MAX_ART_BYTES)?;
    if let Some(ref bytes) = bytes {
        validate_art(bytes)?;
    }
    Ok(bytes)
}

fn write_cache_file(
    dir: &Path,
    destination: &Path,
    name: &str,
    bytes: &[u8],
    max_bytes: usize,
) -> Result<(), String> {
    if bytes.len() > max_bytes {
        return Err("Theme file is too large".into());
    }
    let _ = cache_file_exists(destination)?;
    let temporary = dir.join(format!(".{name}-{}.tmp", uuid::Uuid::new_v4()));
    let write_result = (|| -> Result<(), String> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|error| error.to_string())?;
        file.write_all(bytes).map_err(|error| error.to_string())?;
        file.sync_all().map_err(|error| error.to_string())?;
        match std::fs::rename(&temporary, destination) {
            Ok(()) => Ok(()),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::PermissionDenied
                ) =>
            {
                if !cache_file_exists(destination)? {
                    return Err(error.to_string());
                }
                std::fs::remove_file(destination).map_err(|error| error.to_string())?;
                std::fs::rename(&temporary, destination).map_err(|error| error.to_string())
            }
            Err(error) => Err(error.to_string()),
        }
    })();
    if write_result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    write_result
}

async fn fetch_limited(
    client: &reqwest::Client,
    url: String,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(|error| format!("Could not download theme: {error}"))?;
    if !response.status().is_success() {
        return Err(format!("Theme download failed: HTTP {}", response.status()));
    }
    if response
        .content_length()
        .is_some_and(|length| length > max_bytes as u64)
    {
        return Err("Theme file is too large".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| error.to_string())? {
        if bytes.len().saturating_add(chunk.len()) > max_bytes {
            return Err("Theme file is too large".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

#[tauri::command]
pub fn list_theme_cache(app: tauri::AppHandle) -> Result<Vec<String>, String> {
    let dir = theme_directory(&app)?;
    let mut installed = Vec::new();
    for id in THEME_IDS {
        let path = theme_file(&dir, id)?;
        if let Ok(Some(bytes)) = read_regular_file(&path) {
            let artwork_ready = !has_art(id)
                || art_file(&dir, id)
                    .ok()
                    .and_then(|path| read_art_file(&path).ok().flatten())
                    .is_some();
            if parse_theme(&bytes, id).is_ok() && artwork_ready {
                installed.push(id.to_string());
            }
        }
    }
    Ok(installed)
}

#[tauri::command]
pub fn read_theme(app: tauri::AppHandle, id: String) -> Result<ThemeData, String> {
    let path = theme_file(&theme_directory(&app)?, &id)?;
    let bytes = read_regular_file(&path)?.ok_or("Theme is not downloaded")?;
    parse_theme(&bytes, &id)
}

#[tauri::command]
pub fn read_theme_art(app: tauri::AppHandle, id: String) -> Result<Option<String>, String> {
    if !has_art(&id) {
        if valid_id(&id) {
            return Ok(None);
        }
        return Err("Unknown theme".into());
    }
    let path = art_file(&theme_directory(&app)?, &id)?;
    let bytes = read_art_file(&path)?.ok_or("Theme artwork is not downloaded")?;
    Ok(Some(format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    )))
}

async fn fetch_theme(
    app: tauri::AppHandle,
    id: String,
    only_if_new: bool,
) -> Result<(ThemeData, bool), String> {
    if !valid_id(&id) {
        return Err("Unknown theme".into());
    }
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(25))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|error| error.to_string())?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let bytes = fetch_limited(
        &client,
        format!("{THEME_ORIGIN}/{id}.json?check={stamp}"),
        MAX_THEME_BYTES,
    )
    .await?;
    let theme = parse_theme(&bytes, &id)?;

    let dir = theme_directory(&app)?;
    if only_if_new {
        if let Some(cached) = read_regular_file(&theme_file(&dir, &id)?)? {
            if let Ok(current) = parse_theme(&cached, &id) {
                if current.revision >= theme.revision
                    && read_art_file(&art_file(&dir, &id)?)?.is_some()
                {
                    return Ok((current, false));
                }
            }
        }
    }

    let artwork = if has_art(&id) {
        let image = fetch_limited(
            &client,
            format!("{THEME_ORIGIN}/{id}.png?revision={}", theme.revision),
            MAX_ART_BYTES,
        )
        .await?;
        validate_art(&image)?;
        Some(image)
    } else {
        None
    };

    if let Some(ref image) = artwork {
        write_cache_file(&dir, &art_file(&dir, &id)?, &id, image, MAX_ART_BYTES)?;
    }
    write_cache_file(&dir, &theme_file(&dir, &id)?, &id, &bytes, MAX_THEME_BYTES)?;
    Ok((theme, true))
}

#[tauri::command]
pub async fn download_theme(app: tauri::AppHandle, id: String) -> Result<ThemeData, String> {
    fetch_theme(app, id, false).await.map(|(theme, _)| theme)
}

#[tauri::command]
pub async fn refresh_theme(app: tauri::AppHandle, id: String) -> Result<bool, String> {
    fetch_theme(app, id, true).await.map(|(_, changed)| changed)
}

#[tauri::command]
pub fn delete_theme(app: tauri::AppHandle, id: String) -> Result<(), String> {
    let dir = theme_directory(&app)?;
    let path = theme_file(&dir, &id)?;
    if has_art(&id) {
        let artwork = art_file(&dir, &id)?;
        remove_cache_file(&artwork)?;
    }
    remove_cache_file(&path)?;
    Ok(())
}

fn remove_cache_file(path: &Path) -> Result<(), String> {
    if cache_file_exists(path)? {
        std::fs::remove_file(path).map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{parse_theme, valid_id, validate_art};

    fn sample(id: &str) -> String {
        let colors = [
            "bg",
            "frame",
            "sidebar",
            "panel",
            "panelAlt",
            "border",
            "text",
            "muted",
            "accent",
            "accentLight",
            "accentInk",
            "accentShadow",
            "highlight",
            "glow",
            "hero1",
            "hero2",
            "hero3",
        ]
        .into_iter()
        .map(|key| format!("\"{key}\":\"#AABBCC\""))
        .collect::<Vec<_>>()
        .join(",");
        format!(
            r#"{{"id":"{id}","name":"Осень","description":"Тёплая тема","version":1,"palette":{{{colors}}}}}"#
        )
    }

    #[test]
    fn allows_only_known_theme_ids() {
        assert!(valid_id("autumn"));
        assert!(valid_id("new-year"));
        assert!(valid_id("end"));
        assert!(!valid_id("classic"));
        assert!(!valid_id("../settings"));
    }

    #[test]
    fn accepts_valid_palette_and_rejects_remote_css() {
        assert!(parse_theme(sample("autumn").as_bytes(), "autumn").is_ok());
        assert!(parse_theme(sample("autumn").as_bytes(), "winter").is_err());
        assert!(parse_theme(
            sample("autumn")
                .replace("#AABBCC", "url(https://evil.example)")
                .as_bytes(),
            "autumn"
        )
        .is_err());
    }

    #[test]
    fn rejects_missing_and_extra_fields() {
        assert!(parse_theme(
            sample("summer")
                .replace(",\"hero3\":\"#AABBCC\"", "")
                .as_bytes(),
            "summer"
        )
        .is_err());
        assert!(parse_theme(
            sample("summer")
                .replace("\"version\":1", "\"version\":2")
                .as_bytes(),
            "summer"
        )
        .is_err());
        assert!(parse_theme(
            sample("summer")
                .replace("\"version\":1", "\"version\":1,\"css\":\"*{}\"")
                .as_bytes(),
            "summer"
        )
        .is_err());
    }

    #[test]
    fn validates_every_published_theme_payload() {
        for (id, bytes) in [
            (
                "end",
                include_bytes!("../../download-site-beta/themes/v2/end.json").as_slice(),
            ),
            (
                "autumn",
                include_bytes!("../../download-site-beta/themes/v1/autumn.json").as_slice(),
            ),
            (
                "halloween",
                include_bytes!("../../download-site-beta/themes/v1/halloween.json").as_slice(),
            ),
            (
                "winter",
                include_bytes!("../../download-site-beta/themes/v1/winter.json").as_slice(),
            ),
            (
                "new-year",
                include_bytes!("../../download-site-beta/themes/v1/new-year.json").as_slice(),
            ),
            (
                "spring",
                include_bytes!("../../download-site-beta/themes/v1/spring.json").as_slice(),
            ),
            (
                "summer",
                include_bytes!("../../download-site-beta/themes/v1/summer.json").as_slice(),
            ),
        ] {
            parse_theme(bytes, id).unwrap_or_else(|error| panic!("{id}: {error}"));
        }
    }

    #[test]
    fn validates_every_published_seasonal_illustration() {
        for (id, bytes) in [
            (
                "end",
                include_bytes!("../../download-site-beta/themes/v2/end.png").as_slice(),
            ),
            (
                "autumn",
                include_bytes!("../../download-site-beta/themes/v1/autumn.png").as_slice(),
            ),
            (
                "halloween",
                include_bytes!("../../download-site-beta/themes/v1/halloween.png").as_slice(),
            ),
            (
                "winter",
                include_bytes!("../../download-site-beta/themes/v1/winter.png").as_slice(),
            ),
            (
                "new-year",
                include_bytes!("../../download-site-beta/themes/v1/new-year.png").as_slice(),
            ),
        ] {
            validate_art(bytes).unwrap_or_else(|error| panic!("{id}: {error}"));
        }
    }
}
