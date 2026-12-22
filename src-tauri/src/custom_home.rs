//! The custom home screen for people who write code: `appearance/home/index.html` in the
//! launcher's data folder, plus any files next to it, shown in place of the home picture.
//!
//! js/home-custom.js shows the page in a sandboxed frame (scripts allowed, its own opaque origin),
//! and the `chillhome` protocol below serves the folder with its own CSP: scripts, styles,
//! pictures and fonts come from the folder only, with no network, no forms and no nested frames.
//! The page gets the player's name, skin, numbers and palette by postMessage and cannot call
//! the launcher's commands. WebView2 runs Tauri's scripts in every frame, so the page does have
//! `__TAURI__`, but nothing it sends arrives: the CSP blocks requests to the IPC address, such
//! requests would carry the opaque origin `null` that the IPC rejects, and WebView2 delivers
//! `chrome.webview.postMessage` only from the top document (checked in 1.9.3 with a command that
//! minimizes the window: it did not run). WebKitGTK keeps Tauri's scripts in the main frame.
//!
//! `/_launcher/...` serves a few of the launcher's own files to the page: the interface font
//! (`ui-font`: the custom one from Оформление, otherwise Tektur), `tektur.woff2` and
//! `skinview3d.js`.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use tauri::http::{header, Request, Response, StatusCode};
use tauri::{AppHandle, UriSchemeContext, UriSchemeResponder, Wry};

pub const SCHEME: &str = "chillhome";
/// The documented starting page, written as index.html when the folder has none.
const TEMPLATE: &str = include_str!("../home-template/index.html");
const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// How many entries the change check looks at, and how deep, so a huge folder cannot stall it.
const MAX_STAMP_ENTRIES: usize = 2000;
const MAX_STAMP_DEPTH: usize = 4;
// The scheme's origin is http://chillhome.localhost on Windows and chillhome://localhost on Linux.
const CSP: &str = concat!(
    "default-src 'none'; ",
    "script-src 'self' 'unsafe-inline' http://chillhome.localhost chillhome://localhost; ",
    "style-src 'self' 'unsafe-inline' http://chillhome.localhost chillhome://localhost; ",
    "img-src 'self' data: blob: http://chillhome.localhost chillhome://localhost; ",
    "font-src 'self' data: http://chillhome.localhost chillhome://localhost; ",
    "media-src 'self' data: blob: http://chillhome.localhost chillhome://localhost; ",
    "connect-src 'self' http://chillhome.localhost chillhome://localhost; ",
    "worker-src 'self' blob: http://chillhome.localhost chillhome://localhost; ",
    "form-action 'none'; base-uri 'none'; frame-src 'none'; object-src 'none'"
);

fn home_directory(app: &AppHandle) -> Result<PathBuf, String> {
    let appearance = crate::appearance::appearance_directory(app)?;
    crate::path_safety::child_directory(&appearance, &["home"], true).map_err(|error| error.to_string())
}

/// Creates the folder with the template as index.html when there is none, and keeps
/// template.html there as an untouched copy of the current template.
fn prepare(app: &AppHandle) -> Result<PathBuf, String> {
    let directory = home_directory(app)?;
    use std::io::Write;
    for name in ["index.html", "template.html"] {
        let path = directory.join(name);
        crate::path_safety::reject_links(&path).map_err(|e| e.to_string())?;
        let exists = path.try_exists().map_err(|e|e.to_string())?;
        if exists && (name == "index.html" ||
            (std::fs::metadata(&path).is_ok_and(|m| m.len()==TEMPLATE.len() as u64)
                && std::fs::read_to_string(&path).ok().as_deref()==Some(TEMPLATE))) {
            continue;
        }
        let mut file = tempfile::NamedTempFile::new_in(&directory).map_err(|e|e.to_string())?;
        file.write_all(TEMPLATE.as_bytes()).map_err(|e|e.to_string())?;
        if name == "index.html" {
            file.persist_noclobber(path).map_err(|e|e.to_string())?;
        } else {
            file.persist(path).map_err(|e|e.to_string())?;
        }
    }
    Ok(directory)
}

#[tauri::command]
pub fn custom_home_prepare(app: AppHandle) -> Result<String, String> {
    Ok(prepare(&app)?.to_string_lossy().into_owned())
}

#[tauri::command]
pub fn custom_home_open(app: AppHandle) -> Result<(), String> {
    open::that(prepare(&app)?).map_err(|error| error.to_string())
}

/// The newest change time (ms) of the folder's files, or None while there is no index.html.
/// The page reloads the frame when it changes.
#[tauri::command]
pub fn custom_home_stamp(app: AppHandle) -> Result<Option<u64>, String> {
    let directory = home_directory(&app)?;
    if !directory.join("index.html").is_file() {
        return Ok(None);
    }
    Ok(Some(newest_change(&directory)))
}

fn newest_change(root: &Path) -> u64 {
    let mut newest = 0;
    let mut seen = 0;
    let mut folders = vec![(root.to_path_buf(), 0)];
    while let Some((folder, depth)) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else { continue };
        for entry in entries.flatten() {
            seen += 1;
            if seen > MAX_STAMP_ENTRIES {
                return newest;
            }
            // DirEntry::metadata does not follow links, so a link cannot lead the walk outside.
            let Ok(metadata) = entry.metadata() else { continue };
            if let Some(ms) = metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            {
                newest = newest.max(ms.as_millis() as u64);
            }
            if metadata.is_dir() && depth < MAX_STAMP_DEPTH {
                folders.push((entry.path(), depth + 1));
            }
        }
    }
    newest
}

/// The protocol handler: reads the file off the main thread and answers with the page's CSP.
pub fn serve(ctx: UriSchemeContext<'_, Wry>, request: Request<Vec<u8>>, responder: UriSchemeResponder) {
    let app = ctx.app_handle().clone();
    let path = request.uri().path().to_string();
    tauri::async_runtime::spawn_blocking(move || {
        let response = match load(&app, &path) {
            Ok((bytes, mime)) => reply(StatusCode::OK, &mime, bytes),
            Err(status) => reply(status, "text/plain; charset=utf-8", status.as_str().as_bytes().to_vec()),
        };
        responder.respond(response);
    });
}

fn reply(status: StatusCode, mime: &str, body: Vec<u8>) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CONTENT_SECURITY_POLICY, CSP)
        // The frame has an opaque origin, so module scripts and fonts load as cross-origin requests.
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::REFERRER_POLICY, "no-referrer")
        .body(body)
        .unwrap_or_default()
}

fn load(app: &AppHandle, path: &str) -> Result<(Vec<u8>, String), StatusCode> {
    let segments = request_segments(path).ok_or(StatusCode::BAD_REQUEST)?;
    if let [first, name] = segments.as_slice() {
        if first == "_launcher" {
            return launcher_file(app, name);
        }
    }
    let root = home_directory(app).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let mut file = segments.iter().fold(root.clone(), |path, segment| path.join(segment));
    if file.is_dir() {
        file.push("index.html");
    }
    // The folder may hold links; whatever they point to must still be inside it.
    let real = file.canonicalize().map_err(|_| StatusCode::NOT_FOUND)?;
    let real_root = root.canonicalize().map_err(|_| StatusCode::NOT_FOUND)?;
    if !real.starts_with(&real_root) {
        return Err(StatusCode::FORBIDDEN);
    }
    let metadata = std::fs::metadata(&real).map_err(|_| StatusCode::NOT_FOUND)?;
    if !metadata.is_file() {
        return Err(StatusCode::NOT_FOUND);
    }
    if metadata.len() > MAX_FILE_BYTES {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    let bytes = std::fs::read(&real).map_err(|_| StatusCode::NOT_FOUND)?;
    Ok((bytes, mime_for(&real).to_string()))
}

fn launcher_file(app: &AppHandle, name: &str) -> Result<(Vec<u8>, String), StatusCode> {
    if name == "ui-font" {
        let directory = crate::appearance::appearance_directory(app).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        if let Ok(Some((bytes, format))) = crate::appearance::stored_font(&directory) {
            let mime = match format {
                "truetype" => "font/ttf",
                "opentype" => "font/otf",
                "woff" => "font/woff",
                _ => "font/woff2",
            };
            return Ok((bytes, mime.to_string()));
        }
    }
    let asset = match name {
        "ui-font" | "tektur.woff2" => "assets/fonts/tektur.woff2",
        "skinview3d.js" => "vendor/skinview3d.bundle.js",
        _ => return Err(StatusCode::NOT_FOUND),
    };
    let asset = app.asset_resolver().get(asset.to_string()).ok_or(StatusCode::NOT_FOUND)?;
    Ok((asset.bytes, asset.mime_type))
}

/// The decoded path segments of a request, or None when one could step outside the folder.
/// An empty path means index.html.
fn request_segments(path: &str) -> Option<Vec<String>> {
    let mut segments = Vec::new();
    for raw in path.split('/').filter(|segment| !segment.is_empty()) {
        let segment = percent_decode(raw)?;
        let unsafe_segment = segment == "."
            || segment == ".."
            || segment.chars().any(|c| c.is_control() || matches!(c, '/' | '\\' | ':'));
        if unsafe_segment {
            return None;
        }
        segments.push(segment);
    }
    if segments.is_empty() {
        segments.push("index.html".to_string());
    }
    Some(segments)
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = text.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn mime_for(path: &Path) -> &'static str {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "txt" | "md" => "text/plain; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "mp3" => "audio/mpeg",
        "ogg" => "audio/ogg",
        "wav" => "audio/wav",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::{mime_for, request_segments, TEMPLATE};
    use std::path::Path;

    #[test]
    fn paths_stay_inside_the_folder() {
        assert_eq!(request_segments("/"), Some(vec!["index.html".to_string()]));
        assert_eq!(request_segments("/index.html"), Some(vec!["index.html".to_string()]));
        assert_eq!(
            request_segments("/img/%D1%84%D0%BE%D0%BD%20.png"),
            Some(vec!["img".to_string(), "фон .png".to_string()])
        );
        for path in [
            "/../secret.txt",
            "/a/../../b",
            "/%2e%2e/accounts.json",
            "/a%2fb",
            "/a%5c..%5cb",
            "/C:/Windows/win.ini",
            "/x%00.html",
            "/bad%zz",
            "/%ff",
        ] {
            assert_eq!(request_segments(path), None, "{path}");
        }
    }

    #[test]
    fn known_files_get_their_types() {
        assert_eq!(mime_for(Path::new("index.HTML")), "text/html; charset=utf-8");
        assert_eq!(mime_for(Path::new("app.mjs")), "text/javascript; charset=utf-8");
        assert_eq!(mime_for(Path::new("photo.JPEG")), "image/jpeg");
        assert_eq!(mime_for(Path::new("noext")), "application/octet-stream");
    }

    #[test]
    fn the_template_talks_to_the_launcher() {
        assert!(TEMPLATE.contains("chill:ready"));
        assert!(TEMPLATE.contains("chill:state"));
    }
}
