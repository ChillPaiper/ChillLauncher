//! The custom font from the appearance settings. The launcher keeps one font file in its own
//! data folder and hands it to the page as base64; the page loads it with FontFace.
//! Only TrueType, OpenType and WOFF files pass, checked by their first bytes, and the size is capped.

use base64::Engine as _;
use serde::Serialize;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager};

const MAX_FONT_BYTES: usize = 3 * 1024 * 1024;
const FONT_FILES: [&str; 4] = ["font.ttf", "font.otf", "font.woff", "font.woff2"];

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomFont {
    /// Base64 of the font file.
    data: String,
    /// The CSS `format()` name for the file.
    format: &'static str,
}

/// File name and CSS format for a font file, or None when it is not a font we accept.
fn font_kind(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    match bytes {
        [0x00, 0x01, 0x00, 0x00, ..] | [b't', b'r', b'u', b'e', ..] => Some(("font.ttf", "truetype")),
        [b'O', b'T', b'T', b'O', ..] => Some(("font.otf", "opentype")),
        [b'w', b'O', b'F', b'F', ..] => Some(("font.woff", "woff")),
        [b'w', b'O', b'F', b'2', ..] => Some(("font.woff2", "woff2")),
        _ => None,
    }
}

fn font_directory(app: &AppHandle) -> Result<PathBuf, String> {
    let base = app.path().app_data_dir().map_err(|error| error.to_string())?;
    std::fs::create_dir_all(&base).map_err(|error| error.to_string())?;
    crate::path_safety::child_directory(&base, &["appearance"], true).map_err(|error| error.to_string())
}

fn remove_stored_fonts(directory: &Path) -> Result<(), String> {
    for name in FONT_FILES {
        match std::fs::remove_file(directory.join(name)) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(())
}

#[tauri::command]
pub fn save_custom_font(app: AppHandle, data: String) -> Result<(), String> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data.as_bytes())
        .map_err(|_| "Файл шрифта не читается".to_string())?;
    if bytes.len() > MAX_FONT_BYTES {
        return Err("Шрифт больше 3 МБ".into());
    }
    let (name, _) = font_kind(&bytes).ok_or_else(|| "Это не файл шрифта TTF, OTF или WOFF".to_string())?;
    let directory = font_directory(&app)?;
    remove_stored_fonts(&directory)?;
    std::fs::write(directory.join(name), &bytes).map_err(|error| error.to_string())
}

#[tauri::command]
pub fn read_custom_font(app: AppHandle) -> Result<Option<CustomFont>, String> {
    let directory = font_directory(&app)?;
    for name in FONT_FILES {
        let path = directory.join(name);
        if !path.is_file() {
            continue;
        }
        let bytes = std::fs::read(&path).map_err(|error| error.to_string())?;
        let Some((_, format)) = font_kind(&bytes) else {
            return Ok(None);
        };
        return Ok(Some(CustomFont {
            data: base64::engine::general_purpose::STANDARD.encode(&bytes),
            format,
        }));
    }
    Ok(None)
}

#[tauri::command]
pub fn remove_custom_font(app: AppHandle) -> Result<(), String> {
    remove_stored_fonts(&font_directory(&app)?)
}

#[cfg(test)]
mod tests {
    use super::font_kind;

    #[test]
    fn accepts_only_real_font_signatures() {
        assert_eq!(font_kind(&[0x00, 0x01, 0x00, 0x00, 0x00]), Some(("font.ttf", "truetype")));
        assert_eq!(font_kind(b"OTTO\0\0"), Some(("font.otf", "opentype")));
        assert_eq!(font_kind(b"wOFF\0\0"), Some(("font.woff", "woff")));
        assert_eq!(font_kind(b"wOF2\0\0"), Some(("font.woff2", "woff2")));
        assert_eq!(font_kind(b"<html>"), None);
        assert_eq!(font_kind(b""), None);
    }
}
