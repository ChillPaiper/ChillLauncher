#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
use std::os::windows::ffi::OsStrExt;
use std::{
    env,
    ffi::OsStr,
    fs,
    io::{self, Write},
    iter::once,
    path::{Path, PathBuf},
    process::Command,
    ptr::null,
    thread,
    time::Duration,
};
use tauri::{Manager, State};
use windows_sys::Win32::{
    Foundation::*,
    Storage::FileSystem::*,
    System::{Diagnostics::ToolHelp::*, Threading::*},
};
use winreg::{enums::*, RegKey};
#[path = "../../setup-common/filesystem.rs"]
mod filesystem;
fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(once(0)).collect()
}
fn from_wide(w: &[u16]) -> String {
    String::from_utf16_lossy(&w[..w.iter().position(|&c| c == 0).unwrap_or(w.len())])
}
include!("legacy_cleanup.rs");
mod credentials;

#[derive(Default)]
struct RemovalState {
    plan: std::sync::Mutex<Option<Vec<PathBuf>>>,
    busy: std::sync::atomic::AtomicBool,
    complete: std::sync::atomic::AtomicBool,
}

fn install_root() -> Result<PathBuf, String> {
    let exe = env::current_exe().map_err(|e| e.to_string())?;
    let root = exe.parent().ok_or("Не найдена папка установки")?;
    if !exe
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("Uninstall.exe"))
        || !root
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("ChillLauncher"))
    {
        return Err("Запусти Uninstall.exe из папки установки ChillLauncher.".into());
    }
    filesystem::checked_directory(root)
}
fn data_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(base) = directories::BaseDirs::new() {
        for name in [
            ".minecraft",
            ".craft-launcher",
            "CraftLauncher",
            "ChillLauncher",
            "com.chill.craft-launcher",
        ] {
            paths.push(base.data_dir().join(name));
        }
        paths.push(base.data_local_dir().join("com.chill.craft-launcher"));
        paths.push(base.data_local_dir().join("ChillLauncher"));
        paths.push(base.data_local_dir().join("com.chill.launcher.setup"));
        paths.push(base.data_dir().join("com.chill.launcher.setup"));
    }
    if let Ok(key) = RegKey::predef(HKEY_CURRENT_USER).open_subkey(r"Software\ChillLauncher\Data") {
        if let Ok(dirs) = key.get_value::<Vec<String>, _>("GameDirectories") {
            paths.extend(dirs.into_iter().map(PathBuf::from));
        }
    }
    paths.retain(|p| p.exists());
    paths.sort();
    paths.dedup_by(|a, b| filesystem::same_path(a, b));
    paths
}
#[tauri::command]
fn removal_plan(
    state: State<RemovalState>,
    extra_game_dir: Option<String>,
) -> Result<Vec<String>, String> {
    let root = install_root()?;
    let mut paths = data_paths();
    if let Some(extra) = extra_game_dir.filter(|s| !s.trim().is_empty()) {
        let extra = filesystem::checked_directory(Path::new(&extra))?;
        if !extra.is_dir() {
            return Err("Игровая папка не найдена.".into());
        }
        if let Some(previous) = state
            .plan
            .lock()
            .map_err(|_| "План удаления недоступен")?
            .as_ref()
        {
            paths.extend(previous.iter().cloned());
        }
        paths.push(extra);
    }
    paths.insert(0, root);
    paths.sort();
    paths.dedup_by(|a, b| filesystem::same_path(a, b));
    for path in &paths {
        filesystem::checked_directory(path)?;
    }
    let display = paths.iter().map(|p| p.display().to_string()).collect();
    *state.plan.lock().map_err(|_| "План удаления недоступен")? = Some(paths);
    Ok(display)
}
#[tauri::command]
async fn pick_game_folder() -> Option<String> {
    rfd::AsyncFileDialog::new()
        .pick_folder()
        .await
        .map(|p| p.path().display().to_string())
}
fn remove_data(paths: &[PathBuf], install: &Path) -> Result<(), String> {
    // Check every root before deleting the first one, so an unsafe saved path
    // cannot produce a partially completed full removal.
    for path in paths {
        filesystem::checked_directory(path)?;
    }
    credentials::remove_launcher_credentials()?;
    for path in paths {
        if filesystem::same_path(path, install) {
            continue;
        }
        if install.starts_with(path) {
            return Err(format!(
                "Игровая папка содержит установку лаунчера: {}",
                path.display()
            ));
        }
        filesystem::remove_directory(path)?;
    }
    filesystem::clear_directory(
        install,
        Some(&env::current_exe().map_err(|e| e.to_string())?),
    )?;
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    match hkcu.delete_subkey_all(r"Software\ChillLauncher\Data") {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.to_string()),
    }
    Ok(())
}
fn remove_application(full: bool, paths: &[PathBuf]) -> Result<(), String> {
    let install = install_root()?;
    if full {
        for p in paths {
            filesystem::checked_directory(p)?;
            if !filesystem::same_path(p, &install) && install.starts_with(p) {
                return Err(format!(
                    "Нельзя удалить родительскую папку установки: {}",
                    p.display()
                ));
            }
        }
    }
    terminate_launcher_processes(&install);
    if full {
        remove_data(paths, &install)?;
    } else {
        for name in [
            "ChillLauncher.exe",
            "craft-launcher.exe",
            "launcher_debug.log",
            "crash.log",
        ] {
            let p = install.join(name);
            if p.exists() {
                fs::remove_file(&p)
                    .map_err(|e| format!("Не удалось удалить {}: {e}", p.display()))?;
            }
        }
    }
    remove_shortcuts_and_registry(&install)
}
#[tauri::command]
async fn uninstall(full: bool, state: State<'_, RemovalState>) -> Result<(), String> {
    use std::sync::atomic::Ordering::SeqCst;
    if state.busy.swap(true, SeqCst) {
        return Err("Удаление уже выполняется".into());
    }
    let paths = state
        .plan
        .lock()
        .map_err(|_| "План удаления недоступен")?
        .clone();
    let result = match paths {
        Some(paths) => {
            tauri::async_runtime::spawn_blocking(move || remove_application(full, &paths))
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r)
        }
        None => Err("Сначала проверь список удаляемых папок.".into()),
    };
    state.busy.store(false, SeqCst);
    if result.is_ok() {
        state.complete.store(true, SeqCst);
    }
    result
}
#[tauri::command]
fn win_minimize(window: tauri::Window) {
    let _ = window.minimize();
}
#[tauri::command]
fn win_maximize(window: tauri::Window) {
    if window.is_maximized().unwrap_or(false) {
        let _ = window.unmaximize();
    } else {
        let _ = window.maximize();
    }
}
#[tauri::command]
fn win_close(app: tauri::AppHandle, state: State<RemovalState>) -> Result<(), String> {
    use std::sync::atomic::Ordering::SeqCst;
    if state.busy.load(SeqCst) {
        return Err("Дождись завершения удаления.".into());
    }
    if state.complete.load(SeqCst) {
        schedule_self_delete()?;
    }
    app.exit(0);
    Ok(())
}
fn main() {
    let args: Vec<String> = env::args().collect();
    if args.get(1).is_some_and(|a| a == "--cleanup") {
        run_cleanup_helper(&args);
        return;
    }
    // Silent removal preserves user data. Full removal always shows a warning.
    if args.iter().any(|a| a == "--silent") {
        let result = remove_application(false, &[]).and_then(|_| schedule_self_delete());
        std::process::exit(if result.is_ok() { 0 } else { 1 });
    }
    tauri::Builder::default()
        .manage(RemovalState::default())
        .setup(|app| {
            let config = app.config().app.windows[0].clone();
            tauri::WebviewWindowBuilder::from_config(app, &config)?
                .data_directory(env::temp_dir().join(format!(
                    "chilllauncher-uninstall-webview-{}",
                    std::process::id()
                )))
                .build()?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            removal_plan,
            pick_game_folder,
            uninstall,
            win_minimize,
            win_maximize,
            win_close
        ])
        .build(tauri::generate_context!())
        .expect("Unable to start ChillLauncher removal")
        .run(|app, event| {
            if let tauri::RunEvent::WindowEvent {
                event: tauri::WindowEvent::CloseRequested { api, .. },
                ..
            } = event
            {
                let state = app.state::<RemovalState>();
                if state.busy.load(std::sync::atomic::Ordering::SeqCst) {
                    api.prevent_close();
                } else if state.complete.load(std::sync::atomic::Ordering::SeqCst) {
                    if schedule_self_delete().is_err() {
                        api.prevent_close();
                    }
                }
            }
        });
}
