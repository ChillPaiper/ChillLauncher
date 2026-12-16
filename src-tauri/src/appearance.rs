//! Files from the appearance settings: the custom font and the home picture. The launcher keeps
//! one of each in its own data folder (`appearance/`) and hands it to the page as base64; the page
//! loads the font with FontFace and shows the picture behind the home screen.
//! Files are checked by their first bytes (fonts: TrueType, OpenType, WOFF; pictures: PNG, JPEG,
//! WebP), and the size is capped.

pub mod themes;

use base64::Engine as _;
use serde::Serialize;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager};

const MAX_FONT_BYTES: usize = 3 * 1024 * 1024;
const FONT_FILES: [&str; 4] = ["font.ttf", "font.otf", "font.woff", "font.woff2"];
const MAX_PICTURE_BYTES: usize = 10 * 1024 * 1024;
const PICTURE_FILES: [&str; 3] = ["home-picture.png", "home-picture.jpg", "home-picture.webp"];

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomFont {
    /// Base64 of the font file.
    data: String,
    /// The CSS `format()` name for the file.
    format: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HomePicture {
    /// Base64 of the picture file.
    data: String,
    /// Its media type, for a `data:` URL.
    mime: &'static str,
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

/// File name and media type for a picture, or None when it is not a PNG, JPEG or WebP file.
fn picture_kind(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    match bytes {
        [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, ..] => Some(("home-picture.png", "image/png")),
        [0xff, 0xd8, 0xff, ..] => Some(("home-picture.jpg", "image/jpeg")),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some(("home-picture.webp", "image/webp")),
        _ => None,
    }
}

/// The `appearance` folder in the launcher's data folder, created when missing.
pub(crate) fn appearance_directory(app: &AppHandle) -> Result<PathBuf, String> {
    let base = app.path().app_data_dir().map_err(|error| error.to_string())?;
    std::fs::create_dir_all(&base).map_err(|error| error.to_string())?;
    crate::path_safety::child_directory(&base, &["appearance"], true).map_err(|error| error.to_string())
}

fn remove_files(directory: &Path, names: &[&str]) -> Result<(), String> {
    for name in names {
        match std::fs::remove_file(directory.join(name)) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(())
}

/// The stored custom font file and its CSS format, if there is one.
pub(crate) fn stored_font(directory: &Path) -> Result<Option<(Vec<u8>, &'static str)>, String> {
    for name in FONT_FILES {
        let path = directory.join(name);
        if !path.is_file() {
            continue;
        }
        let bytes = std::fs::read(&path).map_err(|error| error.to_string())?;
        return Ok(font_kind(&bytes).map(|(_, format)| (bytes, format)));
    }
    Ok(None)
}

#[tauri::command]
pub fn save_custom_font(app: AppHandle, data: String) -> Result<(), String> {
    let _guard = themes::FILES.lock().map_err(|e|e.to_string())?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data.as_bytes())
        .map_err(|_| "Файл шрифта не читается".to_string())?;
    if bytes.len() > MAX_FONT_BYTES {
        return Err("Шрифт больше 3 МБ".into());
    }
    let (name, _) = font_kind(&bytes).ok_or_else(|| "Это не файл шрифта TTF, OTF или WOFF".to_string())?;
    let directory = appearance_directory(&app)?;
    remove_files(&directory, &FONT_FILES)?;
    std::fs::write(directory.join(name), &bytes).map_err(|error| error.to_string())
}

#[tauri::command]
pub fn read_custom_font(app: AppHandle) -> Result<Option<CustomFont>, String> {
    let _guard = themes::FILES.lock().map_err(|e|e.to_string())?;
    Ok(stored_font(&appearance_directory(&app)?)?.map(|(bytes, format)| CustomFont {
        data: base64::engine::general_purpose::STANDARD.encode(&bytes),
        format,
    }))
}

#[tauri::command]
pub fn remove_custom_font(app: AppHandle) -> Result<(), String> {
    let _guard = themes::FILES.lock().map_err(|e|e.to_string())?;
    remove_files(&appearance_directory(&app)?, &FONT_FILES)
}

#[tauri::command]
pub fn save_home_picture(app: AppHandle, data: String) -> Result<(), String> {
    let _guard = themes::FILES.lock().map_err(|e|e.to_string())?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data.as_bytes())
        .map_err(|_| "Файл картинки не читается".to_string())?;
    if bytes.len() > MAX_PICTURE_BYTES {
        return Err("Картинка больше 10 МБ".into());
    }
    let (name, _) = picture_kind(&bytes).ok_or_else(|| "Это не картинка PNG, JPG или WebP".to_string())?;
    let directory = appearance_directory(&app)?;
    remove_files(&directory, &PICTURE_FILES)?;
    std::fs::write(directory.join(name), &bytes).map_err(|error| error.to_string())
}

#[tauri::command]
pub fn read_home_picture(app: AppHandle) -> Result<Option<HomePicture>, String> {
    let _guard = themes::FILES.lock().map_err(|e|e.to_string())?;
    let directory = appearance_directory(&app)?;
    for name in PICTURE_FILES {
        let path = directory.join(name);
        if !path.is_file() {
            continue;
        }
        let bytes = std::fs::read(&path).map_err(|error| error.to_string())?;
        return Ok(picture_kind(&bytes).map(|(_, mime)| HomePicture {
            data: base64::engine::general_purpose::STANDARD.encode(&bytes),
            mime,
        }));
    }
    Ok(None)
}

#[tauri::command]
pub fn remove_home_picture(app: AppHandle) -> Result<(), String> {
    let _guard = themes::FILES.lock().map_err(|e|e.to_string())?;
    remove_files(&appearance_directory(&app)?, &PICTURE_FILES)
}

#[cfg(test)]
mod tests {
    use super::{font_kind, picture_kind};

    #[test]
    fn accepts_only_real_font_signatures() {
        assert_eq!(font_kind(&[0x00, 0x01, 0x00, 0x00, 0x00]), Some(("font.ttf", "truetype")));
        assert_eq!(font_kind(b"OTTO\0\0"), Some(("font.otf", "opentype")));
        assert_eq!(font_kind(b"wOFF\0\0"), Some(("font.woff", "woff")));
        assert_eq!(font_kind(b"wOF2\0\0"), Some(("font.woff2", "woff2")));
        assert_eq!(font_kind(b"<html>"), None);
        assert_eq!(font_kind(b""), None);
    }

    #[test]
    fn accepts_only_real_picture_signatures() {
        assert_eq!(picture_kind(b"\x89PNG\r\n\x1a\n\0\0"), Some(("home-picture.png", "image/png")));
        assert_eq!(picture_kind(b"\xff\xd8\xff\xe0\0\x10JFIF"), Some(("home-picture.jpg", "image/jpeg")));
        assert_eq!(picture_kind(b"RIFF\x24\0\0\0WEBPVP8 "), Some(("home-picture.webp", "image/webp")));
        assert_eq!(picture_kind(b"RIFF\x24\0\0\0WAVEfmt "), None);
        assert_eq!(picture_kind(b"GIF89a"), None);
        assert_eq!(picture_kind(b"<svg"), None);
        assert_eq!(picture_kind(b""), None);
    }
}
