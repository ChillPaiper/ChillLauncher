// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod appearance;
mod auth;
mod custom_home;
pub mod download;
mod error;
mod installation;
mod java;
pub mod launch;
mod mods;
mod path_safety;
mod memory;
mod platform;
mod rooms;
mod server;
mod storage;
mod tray;
mod updates;
mod chillserver;
mod chill_files;
mod chill_ssh;
pub use chill_ssh::handle_askpass;
pub mod version;
#[cfg(all(target_arch = "x86_64", any(windows, target_os = "linux")))]
mod vpn_rooms;
#[cfg(not(all(target_arch = "x86_64", any(windows, target_os = "linux"))))]
#[path = "vpn_rooms_unavailable.rs"]
mod vpn_rooms;

use crate::auth::microsoft::MicrosoftAuth;
use crate::auth::offline::OfflineAuth;
use crate::download::downloader::Downloader;
use crate::launch::builder::LaunchBuilder;
use crate::storage::accounts::AccountStorage;
use crate::version::manifest::VersionManifest;
use crate::version::meta::VersionMeta;
use tauri::Manager;

// ─────────────────────────────────────────────────────────────────────────────
// Tauri Commands — Auth
// ─────────────────────────────────────────────────────────────────────────────

#[tauri::command]
async fn microsoft_start_auth() -> Result<serde_json::Value, String> {
    MicrosoftAuth::start_device_flow()
        .await
        .map_err(|e| e.to_string())
}

// No session credential crosses the WebView boundary, including first login.
async fn persist_login(account: serde_json::Value) -> Result<serde_json::Value, String> {
    let identity = serde_json::json!({"uuid":account["uuid"],"username":account["username"]});
    tokio::task::spawn_blocking(move || AccountStorage::save(account))
        .await.map_err(|_| "Не удалось сохранить аккаунт".to_string())?
        .map_err(|e| e.to_string())?;
    Ok(identity)
}

#[tauri::command]
async fn microsoft_poll_auth(device_code: String) -> Result<serde_json::Value, String> {
    let account = MicrosoftAuth::poll_device_flow(&device_code).await.map_err(|e| e.to_string())?;
    if account.is_null() || account["poll_status"] == "slow_down" {
        return Ok(account);
    }
    persist_login(account).await
}

#[tauri::command]
async fn create_offline_account(nickname: String) -> Result<serde_json::Value, String> {
    persist_login(OfflineAuth::create_profile(&nickname).map_err(|e| e.to_string())?).await
}

#[tauri::command]
async fn elyby_login(username: String, password: String) -> Result<serde_json::Value, String> {
    let password = zeroize::Zeroizing::new(password);
    let account = crate::auth::elyby::ElybyAuth::login(&username, &password)
        .await.map_err(|e| e.to_string())?;
    persist_login(account).await
}

#[tauri::command]
async fn elyby_browser_login() -> Result<serde_json::Value, String> {
    let account = crate::auth::elyby_broker::login_in_browser()
        .await.map_err(|e| e.to_string())?;
    persist_login(account).await
}

// ─────────────────────────────────────────────────────────────────────────────
// Tauri Commands — Accounts Storage
// ─────────────────────────────────────────────────────────────────────────────

#[tauri::command]
async fn list_accounts() -> Result<serde_json::Value, String> {
    AccountStorage::list_sanitized().map_err(|e| e.to_string())
}

#[tauri::command]
async fn remove_account(uuid: String) -> Result<(), String> {
    crate::storage::skins::SkinStorage::delete_skin(&uuid).await?;
    AccountStorage::remove(&uuid).map_err(|e| e.to_string())?;
    crate::storage::skins::forget_official_skin(&uuid)
}

// ─────────────────────────────────────────────────────────────────────────────
// Tauri Commands — Skins
// ─────────────────────────────────────────────────────────────────────────────

#[tauri::command]
async fn select_skin_file() -> Result<Option<String>, String> {
    crate::storage::skins::SkinStorage::select_skin_file().await
}

#[tauri::command]
async fn save_account_skin(
    uuid: String,
    skin_path: String,
    model: String,
) -> Result<serde_json::Value, String> {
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
    VersionMeta::fetch(&version_id, &url)
        .await
        .map_err(|e| e.to_string())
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
    chill_profile: Option<String>,
) -> Result<(), String> {
    if let Some(id) = &chill_profile {
        chillserver::check_launch(id, &version_id, None).await?;
        if fabric_loader.is_some() || forge_version.is_some() || neoforge_version.is_some() {
            return Err("Для этого мира нужен чистый клиент".into());
        }
    }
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
    launcher_behavior: Option<crate::launch::window_behavior::WindowBehavior>,
    build: Option<String>,
    chill_profile: Option<String>,
) -> Result<(), String> {
    if let Some(id) = &chill_profile {
        if server.is_none() || loader.as_deref() != Some("vanilla") || build.is_some() {
            return Err("Неверная конфигурация входа в ChillServer".into());
        }
        chillserver::check_launch(id, &version_id, server.as_deref()).await?;
        // Не трогаем .active_version, ForgeOptiFine и сборку текущего пользователя.
        return LaunchBuilder::launch(
            app, &version_id, &game_dir, account, ram_mb, "", Some("vanilla"),
            server.as_deref(), launcher_behavior.unwrap_or_default(), None, Some(id),
        ).await.map_err(|e| e.to_string());
    }
    let root = crate::path_safety::game_directory(&game_dir, false).map_err(|e| e.to_string())?;
    crate::installation::remember_game_directory(&root)?;
    if crate::launch::builder::get_running_game_count() > 0
        && (loader.as_deref() == Some("forgeoptifine")
            || root
                .join("mods")
                .join(crate::version::forgeoptifine::MANAGED_MOD)
                .exists())
    {
        return Err("Закрой Minecraft перед переключением ForgeOptiFine, чтобы активная игра сохранила свой набор модов".into());
    }
    crate::version::forgeoptifine::deactivate(&root)?;
    // A build's mods are one more set in the per-version store (`version_mods/build-<id>`).
    let build_key = match build.as_deref() {
        Some(id) => Some(crate::storage::builds::mods_key(id)?),
        None => None,
    };
    let active_set = std::fs::read_to_string(root.join("mods").join(".active_version"))
        .map(|value| value.trim().to_string())
        .ok();
    if let Some(key) = build_key.as_deref() {
        if !isolate_mods.unwrap_or(false) {
            return Err("Сборки работают, когда в настройках включено «Отдельные моды для каждой версии»".into());
        }
        // The very first isolated launch parks the shared mods under the version, not inside the build.
        if active_set.is_none() {
            crate::mods::sync_isolated_mods_for_launch(&game_dir, Some(&version_id), true)?;
        }
        crate::mods::sync_isolated_mods_for_launch(&game_dir, Some(key), true)?;
    } else if isolate_mods.unwrap_or(false)
        || active_set.as_deref().is_some_and(|set| set.starts_with("build-"))
    {
        crate::mods::sync_isolated_mods_for_launch(&game_dir, Some(&version_id), true)?;
    }
    if loader.as_deref() == Some("forgeoptifine") {
        let profile =
            LaunchBuilder::resolve_version_meta(&game_dir, &version_id, Some("forgeoptifine"))
                .map_err(|e| e.to_string())?;
        crate::version::forgeoptifine::activate(&root, &profile)?;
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
        launcher_behavior.unwrap_or_default(),
        build.as_deref(),
        None,
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn find_java() -> Result<String, String> {
    crate::java::runtime::find_or_detect_java().map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_game_dir() -> String {
    crate::launch::builder::default_game_dir()
}

#[tauri::command]
fn check_folder_exists(path: String) -> bool {
    std::path::Path::new(&path).is_dir()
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
fn open_url_cmd(url: String) -> Result<(), String> {
    let is_official_url = reqwest::Url::parse(&url)
        .ok()
        .filter(|parsed| {
            parsed.scheme() == "https"
                && parsed.username().is_empty()
                && parsed.password().is_none()
                && parsed.port_or_known_default() == Some(443)
        })
        .and_then(|parsed| {
            parsed.host_str().map(|host| {
                host == "microsoft.com"
                    || host.ends_with(".microsoft.com")
                    || host == "www.curseforge.com"
                    || host == "curseforge.com"
            })
        })
        .unwrap_or(false);
    if !is_official_url {
        return Err("Only official Microsoft or CurseForge HTTPS links can be opened".to_string());
    }
    open::that(url).map_err(|error| format!("Failed to open browser: {error}"))?;
    Ok(())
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
        trimmed.to_string()
    };
    let canonical =
        crate::path_safety::game_directory(&dir, true).map_err(|error| error.to_string())?;
    open::that(canonical).map_err(|e| format!("Не удалось открыть папку игры: {}", e))?;
    Ok(())
}

#[tauri::command]
fn validate_game_directory(game_dir: String) -> Result<(), String> {
    crate::path_safety::game_directory(&game_dir, true)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn remember_game_directory(game_dir: String) -> Result<(), String> {
    let path = crate::path_safety::game_directory(&game_dir, true).map_err(|e| e.to_string())?;
    crate::installation::remember_game_directory(&path)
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
fn open_mods_folder(
    game_dir: String,
    subfolder: Option<String>,
    content_type: Option<String>,
) -> Result<(), String> {
    let folder_path =
        crate::mods::resolve_content_dir(&game_dir, content_type.as_deref(), subfolder.as_deref())?;
    if !folder_path.exists() {
        std::fs::create_dir_all(&folder_path)
            .map_err(|e| format!("Failed to create folder: {}", e))?;
    }
    let canonical = folder_path
        .canonicalize()
        .map_err(|e| format!("Failed to resolve path: {}", e))?;
    open::that(&canonical).map_err(|e| format!("Failed to open folder: {}", e))?;
    Ok(())
}

// ─────────────────────────────────────────────────────────────────────────────
// Main
// ─────────────────────────────────────────────────────────────────────────────

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(target_os = "linux")]
    platform::prepare_linux_webview();
    tauri::Builder::default()
        .setup(|app| {
            // Ensure app data dirs exist
            let app_dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&app_dir)?;
            Ok(())
        })
        // The custom home screen's folder (custom_home.rs), shown in a sandboxed frame on home.
        .register_asynchronous_uri_scheme_protocol(custom_home::SCHEME, custom_home::serve)
        .on_window_event(|window, event| {
            // Closing would end an open room (the title bar button, Alt+F4 and
            // the taskbar all land here), so hide to the tray and keep it running.
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if vpn_rooms::room_active() && tray::hide_window(window.app_handle()) {
                    api.prevent_close();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            platform::get_launcher_platform,
            storage::history::get_play_history,
            storage::builds::list_builds,
            storage::builds::save_build,
            storage::builds::delete_build,
            // Auth
            microsoft_start_auth,
            microsoft_poll_auth,
            create_offline_account,
            elyby_login,
            elyby_browser_login,
            // Accounts
            list_accounts,
            remove_account,
            // Skins
            select_skin_file,
            save_account_skin,
            get_account_skin,
            set_account_skin_model,
            delete_account_skin,
            export_account_skin,
            // Versions
            updates::check_launcher_update,
            validate_game_directory,
            remember_game_directory,
            updates::install_launcher_update,
            fetch_version_manifest,
            fetch_version_meta,
            fetch_fabric_versions,
            fetch_forge_versions,
            crate::version::transport::fetch_loader_availability,
            fetch_neoforge_versions,
            version::optifine::install_optifine,
            version::forgeoptifine::install_forge_optifine,
            get_installed_versions,
            get_installed_version_sizes,
            delete_installed_version,
            // Mods
            mods::list_mods,
            mods::toggle_mod,
            mods::toggle_all_mods,
            mods::delete_mod,
            mods::download_mod_file,
            mods::save_content_metadata,
            mods::compute_content_hashes,
            mods::curseforge::search_curseforge,
            mods::curseforge::install_curseforge,
            // Local dedicated servers
            server::server_versions,
            server::server_install,
            server::server_import,
            server::server_status,
            server::server_set_online_mode,
            server::server_accept_eula,
            server::server_start,
            server::server_open_folder,
            // Peer-to-peer multiplayer rooms
            rooms::room_create,
            vpn_rooms::vpn_room_create,
            vpn_rooms::vpn_room_join,
            vpn_rooms::vpn_room_leave,
            vpn_rooms::vpn_room_status,
            rooms::room_join,
            rooms::room_leave,
            rooms::room_status,
            rooms::room_signal,
            rooms::room_p2p_state,
            rooms::room_p2p_frame,
            // Appearance settings
            appearance::themes::appearance_effects,
            appearance::themes::list_themes,
            appearance::themes::save_theme,
            appearance::themes::apply_theme,
            appearance::themes::delete_theme,
            appearance::save_custom_font,
            appearance::read_custom_font,
            appearance::remove_custom_font,
            appearance::save_home_picture,
            appearance::read_home_picture,
            appearance::remove_home_picture,
            custom_home::custom_home_prepare,
            custom_home::custom_home_open,
            custom_home::custom_home_stamp,
            // Download & Launch
            download_version,
            launch_game,
            chillserver::chill_guest,
            chillserver::chill_manage,
            chill_files::chill_file_download,
            chill_files::chill_file_upload,
            chillserver::chill_disconnect,
            chillserver::chill_visibility,
            chillserver::chill_install_host,
            chillserver::chill_eula,
            chillserver::chill_package,
            is_game_running,
            get_running_game_count,
            find_java,
            memory::game_memory,
            get_game_dir,
            check_folder_exists,
            win_minimize,
            win_maximize,
            win_close,
            win_drag,
            tray::set_tray_language,
            open_url_cmd,
            pick_folder,
            open_game_folder,
            open_mods_folder,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
