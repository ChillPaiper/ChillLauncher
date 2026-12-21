//! Unsupported target. Only Linux and Windows on x86_64 embed the room helper.
use serde_json::{json, Value};
use tauri::AppHandle;

const UNAVAILABLE: &str = "Комнаты недоступны на этой платформе";

pub fn room_active() -> bool {
    false
}

#[tauri::command]
pub async fn vpn_room_create(
    app: AppHandle,
    account_uuid: String,
    avatar: Option<String>,
) -> Result<Value, String> {
    let _ = (app, account_uuid, avatar);
    Err(UNAVAILABLE.into())
}

#[tauri::command]
pub async fn vpn_room_join(
    app: AppHandle,
    code: String,
    account_uuid: String,
    avatar: Option<String>,
) -> Result<Value, String> {
    let _ = (app, code, account_uuid, avatar);
    Err(UNAVAILABLE.into())
}

#[tauri::command]
pub async fn vpn_room_leave(app: AppHandle, server: Option<bool>) -> Result<Value, String> {
    let _ = app;
    vpn_room_status(server).await
}

#[tauri::command]
pub async fn vpn_room_status(server: Option<bool>) -> Result<Value, String> {
    Ok(json!({"state": "unavailable", "supported": false, "directOnly": server.unwrap_or(false)}))
}
