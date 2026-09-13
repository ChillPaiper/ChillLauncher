// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod auth;
mod download;
mod java;
mod launch;
mod storage;
mod version;
mod mods;
mod error;

use tauri::Manager;
use crate::auth::microsoft::MicrosoftAuth;
use crate::auth::offline::OfflineAuth;
use crate::version::manifest::VersionManifest;
use crate::version::meta::VersionMeta;
use crate::download::downloader::Downloader;
use crate::launch::builder::LaunchBuilder;
use crate::storage::accounts::AccountStorage;

// ─────────────────────────────────────────────────────────────────────────────
// Tauri Commands — Auth
// ─────────────────────────────────────────────────────────────────────────────

#[tauri::command]
async fn microsoft_start_auth() -> Result<serde_json::Value, String> {
    MicrosoftAuth::start_device_flow().await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn microsoft_poll_auth(device_code: String) -> Result<serde_json::Value, String> {
    MicrosoftAuth::poll_device_flow(&device_code).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn create_offline_account(nickname: String) -> Result<serde_json::Value, String> {
    OfflineAuth::create_profile(&nickname).map_err(|e| e.to_string())
}

#[tauri::command]
async fn elyby_login(username: String, password: String) -> Result<serde_json::Value, String> {
    crate::auth::elyby::ElybyAuth::login(&username, &password).await.map_err(|e| e.to_string())
}

// ─────────────────────────────────────────────────────────────────────────────
// Tauri Commands — Accounts Storage
// ─────────────────────────────────────────────────────────────────────────────

#[tauri::command]
async fn list_accounts() -> Result<serde_json::Value, String> {
    AccountStorage::list_sanitized().map_err(|e| e.to_string())
}

#[tauri::command]
async fn save_account(account: serde_json::Value) -> Result<(), String> {
    AccountStorage::save(account).map_err(|e| e.to_string())
}

#[tauri::command]
async fn remove_account(uuid: String) -> Result<(), String> {
    let _ = crate::storage::skins::SkinStorage::delete_skin(&uuid).await;
    AccountStorage::remove(&uuid).map_err(|e| e.to_string())
}

// ─────────────────────────────────────────────────────────────────────────────
// Tauri Commands — Skins
// ─────────────────────────────────────────────────────────────────────────────

#[tauri::command]
async fn select_skin_file() -> Result<Option<String>, String> {
    crate::storage::skins::SkinStorage::select_skin_file().await
}

#[tauri::command]
async fn save_account_skin(uuid: String, skin_path: String, model: String) -> Result<serde_json::Value, String> {
    crate::storage::skins::SkinStorage::save_skin(&uuid, &skin_path, &model).await
}

#[tauri::command]
async fn get_account_skin(uuid: String) -> Result<Option<serde_json::Value>, String> {
    crate::storage::skins::SkinStorage::get_skin(&uuid).await
}

#[tauri::command]
async fn delete_account_skin(uuid: String) -> Result<(), String> {
    crate::storage::skins::SkinStorage::delete_skin(&uuid).await
}

#[tauri::command]
async fn export_account_skin(uuid: String) -> Result<Option<String>, String> {
    crate::storage::skins::SkinStorage::export_skin(&uuid).await
}

#[tauri::command]
async fn set_account_skin_model(uuid: String, model: String) -> Result<(), String> {
    crate::storage::skins::SkinStorage::set_skin_model(&uuid, &model).await
}

// ─────────────────────────────────────────────────────────────────────────────
// Tauri Commands — Versions
// ─────────────────────────────────────────────────────────────────────────────

#[tauri::command]
async fn fetch_version_manifest() -> Result<serde_json::Value, String> {
    VersionManifest::fetch().await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn fetch_version_meta(version_id: String, url: String) -> Result<serde_json::Value, String> {
    VersionMeta::fetch(&version_id, &url).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn fetch_fabric_versions(mc_version: String) -> Result<serde_json::Value, String> {
    crate::version::fabric::fetch_fabric_versions(&mc_version)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn fetch_neoforge_versions(mc_version: String) -> Result<serde_json::Value, String> {
    crate::version::neoforge::fetch_neoforge_versions(&mc_version)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn fetch_forge_versions(mc_version: String) -> Result<serde_json::Value, String> {
    crate::version::forge::fetch_forge_versions(&mc_version)
        .await
        .map_err(|e| e.to_string())
}

// ─────────────────────────────────────────────────────────────────────────────
// Tauri Commands — Download & Launch
// ─────────────────────────────────────────────────────────────────────────────

#[tauri::command]
async fn download_version(
    app: tauri::AppHandle,
    version_id: String,
    version_url: String,
    game_dir: String,
    fabric_loader: Option<String>,
    forge_version: Option<String>,
    neoforge_version: Option<String>,
) -> Result<(), String> {
    Downloader::download_version(
        app,
        &version_id,
        &version_url,
        &game_dir,
        fabric_loader.as_deref(),
        forge_version.as_deref(),
        neoforge_version.as_deref(),
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_installed_versions(game_dir: String) -> Result<serde_json::Value, String> {
    let map = crate::version::installed::get_installed_versions(&game_dir);
    Ok(serde_json::json!(map))
}

#[tauri::command]
async fn get_installed_version_sizes(game_dir: String) -> Result<serde_json::Value, String> {
    let sizes = crate::version::installed::get_installed_version_sizes(&game_dir);
    Ok(serde_json::json!(sizes))
}

#[tauri::command]
async fn delete_installed_version(game_dir: String, version_id: String) -> Result<(), String> {
    crate::version::installed::delete_installed_version(&game_dir, &version_id)
}

#[tauri::command]
async fn launch_game(
    app: tauri::AppHandle,
    version_id: String,
    game_dir: String,
    account: serde_json::Value,
    ram_mb: u32,
    extra_jvm_args: String,
    loader: Option<String>,
    server: Option<String>,
    isolate_mods: Option<bool>,
) -> Result<(), String> {
    if isolate_mods.unwrap_or(false) {
        crate::mods::sync_isolated_mods_for_launch(&game_dir, Some(&version_id), true)?;
    }
    LaunchBuilder::launch(
        app,
        &version_id,
        &game_dir,
        account,
        ram_mb,
        &extra_jvm_args,
        loader.as_deref(),
        server.as_deref(),
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn find_java() -> Result<String, String> {
    crate::java::runtime::find_or_detect_java()
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_system_ram_mb() -> u64 {
    crate::java::runtime::get_system_ram_mb()
}

#[tauri::command]
async fn get_game_dir() -> String {
    crate::launch::builder::default_game_dir()
}

#[tauri::command]
fn win_minimize(window: tauri::Window) {
    let _ = window.minimize();
}

#[tauri::command]
fn win_maximize(window: tauri::Window) {
    if let Ok(true) = window.is_maximized() {
        let _ = window.unmaximize();
    } else {
        let _ = window.maximize();
    }
}

#[tauri::command]
fn win_close(window: tauri::Window) {
    let _ = window.close();
}

#[tauri::command]
fn win_drag(window: tauri::Window) {
    let _ = window.start_dragging();
}

#[tauri::command]
fn open_url_cmd(url: String) {
    // Only allow https:// URLs to prevent open::that from executing arbitrary commands
    if url.starts_with("https://") {
        let _ = open::that(url);
    }
}

#[tauri::command]
async fn pick_folder(default_path: Option<String>) -> Result<Option<String>, String> {
    let mut dialog = rfd::AsyncFileDialog::new();
    if let Some(ref dir) = default_path {
        let p = std::path::Path::new(dir);
        if p.exists() {
            dialog = dialog.set_directory(p);
        }
    }
    Ok(dialog
        .pick_folder()
        .await
        .map(|f| f.path().to_string_lossy().to_string()))
}

#[tauri::command]
fn open_game_folder(game_dir: String) -> Result<(), String> {
    let trimmed = game_dir.trim();
    let dir = if trimmed.is_empty() {
        crate::launch::builder::default_game_dir()
    } else {
        if trimmed.starts_with(r"\\") || trimmed.starts_with("//") {
            return Err("Сетевые и UNC-пути запрещены".to_string());
        }
        let p = std::path::Path::new(trimmed);
        if !p.is_absolute() {
            return Err("Путь к папке игры должен быть абсолютным".to_string());
        }
        for comp in p.components() {
            if let std::path::Component::ParentDir = comp {
                return Err("Символы перехода (..) запрещены в пути".to_string());
            }
        }
        trimmed.to_string()
    };
    let path = std::path::Path::new(&dir);
    if !path.exists() {
        std::fs::create_dir_all(path).map_err(|e| format!("Не удалось создать папку игры: {}", e))?;
    } else if !path.is_dir() {
        return Err("Указанный путь не является папкой".to_string());
    }
    let canonical = path.canonicalize().map_err(|e| format!("Не удалось разрешить путь: {}", e))?;
    open::that(canonical).map_err(|e| format!("Не удалось открыть папку игры: {}", e))?;
    Ok(())
}

#[tauri::command]
fn is_game_running() -> bool {
    crate::launch::builder::get_running_game_count() > 0
}

#[tauri::command]
fn get_running_game_count() -> usize {
    crate::launch::builder::get_running_game_count()
}

#[tauri::command]
fn open_mods_folder(game_dir: String, subfolder: Option<String>, content_type: Option<String>) -> Result<(), String> {
    let folder_path = crate::mods::resolve_content_dir(&game_dir, content_type.as_deref(), subfolder.as_deref())?;
    if !folder_path.exists() {
        std::fs::create_dir_all(&folder_path).map_err(|e| format!("Failed to create folder: {}", e))?;
    }
    let canonical = folder_path.canonicalize().map_err(|e| format!("Failed to resolve path: {}", e))?;
    open::that(&canonical).map_err(|e| format!("Failed to open folder: {}", e))?;
    Ok(())
}




// ─────────────────────────────────────────────────────────────────────────────
// Main
// ─────────────────────────────────────────────────────────────────────────────

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_shell::init())
        .setup(|app| {
            // Ensure app data dirs exist
            let app_dir = app.path().app_data_dir().expect("No AppData dir");
            std::fs::create_dir_all(&app_dir).ok();
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            // Auth
            microsoft_start_auth,
            microsoft_poll_auth,
            create_offline_account,
            elyby_login,


            // Accounts
            list_accounts,
            save_account,
            remove_account,
            // Skins
            select_skin_file,
            save_account_skin,
            get_account_skin,
            set_account_skin_model,
            delete_account_skin,
            export_account_skin,
            // Versions
            fetch_version_manifest,
            fetch_version_meta,
            fetch_fabric_versions,
            fetch_forge_versions,
            fetch_neoforge_versions,
            get_installed_versions,
            get_installed_version_sizes,
            delete_installed_version,
            // Mods
            mods::list_mods,
            mods::toggle_mod,
            mods::delete_mod,
            mods::download_mod_file,
            // Download & Launch
            download_version,
            launch_game,
            is_game_running,
            get_running_game_count,
            find_java,
            get_system_ram_mb,
            get_game_dir,
            win_minimize,
            win_maximize,
            win_close,
            win_drag,
            open_url_cmd,
            pick_folder,
            open_game_folder,
            open_mods_folder,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

