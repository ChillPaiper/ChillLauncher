/// Download progress event emitter.
/// Sends events to the Tauri frontend via app.emit().
use tauri::{AppHandle, Emitter};

#[derive(Clone, serde::Serialize)]
pub struct DownloadProgress {
    pub file: String,
    pub downloaded: u64,
    pub total: u64,
    pub speed_kbps: f64,
    pub files_done: usize,
    pub files_total: usize,
    pub status: String,
}

pub fn emit_progress(app: &AppHandle, progress: DownloadProgress) {
    app.emit("download-progress", progress).ok();
}

pub fn emit_status(app: &AppHandle, status: &str) {
    app.emit("download-status", serde_json::json!({ "status": status }))
        .ok();
}
