//! Play history: one record per game session (start, end, version, loader, build).
//! The home screen turns it into hours played, weekly bars and the last game.
//! Stored locally in `play_history.json`; nothing leaves the computer.

use crate::storage::accounts::app_data_dir;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;

/// Oldest sessions are dropped beyond this, which keeps the file under ~1 MB.
const MAX_SESSIONS: usize = 5000;
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;

static LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Session {
    pub id: String,
    /// Unix seconds.
    pub start: u64,
    /// Unix seconds; missing while the game runs or when the launcher was closed before it exited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<u64>,
    pub version: String,
    #[serde(default)]
    pub loader: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn history_path() -> Result<PathBuf, String> {
    Ok(app_data_dir().map_err(|e| e.to_string())?.join("play_history.json"))
}

fn read(path: &PathBuf) -> Vec<Session> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && meta.len() <= MAX_FILE_BYTES => std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

fn write(path: &PathBuf, sessions: &[Session]) -> Result<(), String> {
    let bytes = serde_json::to_vec(sessions).map_err(|e| e.to_string())?;
    crate::storage::skins::atomic_write_regular(path, &bytes)
}

fn push(sessions: &mut Vec<Session>, session: Session) {
    sessions.push(session);
    if sessions.len() > MAX_SESSIONS {
        let extra = sessions.len() - MAX_SESSIONS;
        sessions.drain(..extra);
    }
}

fn close(sessions: &mut [Session], id: &str, end: u64) -> bool {
    match sessions.iter_mut().rev().find(|s| s.id == id) {
        Some(session) if session.end.is_none() => {
            session.end = Some(end.max(session.start));
            true
        }
        _ => false,
    }
}

/// Records the start of a game session and returns its id. Failures only cost the statistics.
pub fn begin(version: &str, loader: Option<&str>, build: Option<&str>) -> Option<String> {
    let _guard = LOCK.lock().ok()?;
    let path = history_path().ok()?;
    let mut sessions = read(&path);
    let id = uuid::Uuid::new_v4().simple().to_string();
    push(
        &mut sessions,
        Session {
            id: id.clone(),
            start: now(),
            end: None,
            version: version.to_string(),
            loader: loader.unwrap_or("vanilla").to_string(),
            build: build.map(str::to_string),
        },
    );
    match write(&path, &sessions) {
        Ok(()) => Some(id),
        Err(error) => {
            eprintln!("Failed to record the game session: {error}");
            None
        }
    }
}

/// Records the end of a session started with [`begin`].
pub fn finish(id: &str) {
    let Ok(_guard) = LOCK.lock() else { return };
    let Ok(path) = history_path() else { return };
    let mut sessions = read(&path);
    if close(&mut sessions, id, now()) {
        if let Err(error) = write(&path, &sessions) {
            eprintln!("Failed to record the end of the game session: {error}");
        }
    }
}

#[tauri::command]
pub fn get_play_history() -> Result<Vec<Session>, String> {
    let _guard = LOCK.lock().map_err(|_| "Play history is busy".to_string())?;
    Ok(read(&history_path()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, start: u64) -> Session {
        Session {
            id: id.into(),
            start,
            end: None,
            version: "1.21.1".into(),
            loader: "fabric".into(),
            build: None,
        }
    }

    #[test]
    fn keeps_only_the_newest_sessions() {
        let mut sessions = Vec::new();
        for i in 0..(MAX_SESSIONS + 3) {
            push(&mut sessions, session(&i.to_string(), i as u64));
        }
        assert_eq!(sessions.len(), MAX_SESSIONS);
        assert_eq!(sessions[0].id, "3");
    }

    #[test]
    fn closes_a_session_once() {
        let mut sessions = vec![session("a", 100), session("b", 200)];
        assert!(close(&mut sessions, "a", 160));
        assert_eq!(sessions[0].end, Some(160));
        assert!(!close(&mut sessions, "a", 900));
        assert!(!close(&mut sessions, "missing", 900));
        // A clock that went backwards never yields a negative length.
        assert!(close(&mut sessions, "b", 150));
        assert_eq!(sessions[1].end, Some(200));
    }

    #[test]
    fn round_trips_without_optional_fields() {
        let json = r#"[{"id":"x","start":5,"version":"1.20.1"}]"#;
        let parsed: Vec<Session> = serde_json::from_str(json).unwrap();
        assert_eq!(parsed[0].loader, "");
        assert_eq!(parsed[0].end, None);
        assert_eq!(parsed[0].build, None);
    }
}
