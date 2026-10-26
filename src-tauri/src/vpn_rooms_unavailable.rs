//! Linux preview has no virtual adapter. Never embed or execute the Windows helper.
use serde_json::{json, Value};
use tauri::AppHandle;

const UNAVAILABLE: &str = "Комнаты пока доступны только в версии для Windows. В Linux можно играть через обычные серверы Minecraft.";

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
pub async fn vpn_room_leave(app: AppHandle) -> Result<Value, String> {
    let _ = app;
    vpn_room_status().await
}

#[tauri::command]
pub async fn vpn_room_status() -> Result<Value, String> {
    Ok(json!({"state": "unavailable", "supported": false}))
}
