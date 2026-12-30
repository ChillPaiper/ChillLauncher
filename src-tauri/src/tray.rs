//! Hiding the launcher while a game or a room runs. On Windows the window goes
//! to the notification area, where a click brings it back. Linux has no
//! reliable tray (it needs an appindicator library), so the window is
//! minimized there instead.

use std::sync::atomic::{AtomicU8, Ordering};
use tauri::{AppHandle, Manager};

static LANGUAGE: AtomicU8 = AtomicU8::new(0); // 0 = ru, 1 = en, 2 = sr, 3 = sr-cyrl

#[cfg(windows)]
const TRAY_ID: &str = "main";

#[cfg(windows)]
fn build_menu(app: &AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{Menu, MenuItem};
    let (show_label, quit_label) = match LANGUAGE.load(Ordering::Relaxed) {
        1 => ("Open ChillLauncher", "Quit"),
        2 => ("Otvori ChillLauncher", "Izađi"),
        3 => ("Отвори ChillLauncher", "Изађи"),
        _ => ("Открыть ChillLauncher", "Выйти"),
    };
    let show = MenuItem::with_id(app, "show", show_label, true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", quit_label, true, None::<&str>)?;
    Menu::with_items(app, &[&show, &quit])
}

#[cfg(windows)]
fn tray(app: &AppHandle) -> Option<tauri::tray::TrayIcon> {
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        return Some(tray);
    }
    let menu = build_menu(app).ok()?;
    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("ChillLauncher")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "show" => show_window(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app).ok()
}

/// Hides the main window. Returns false when the window could not be hidden,
/// so callers do not wait for a window that is still on screen.
pub fn hide_window(app: &AppHandle) -> bool {
    let Some(window) = app.get_webview_window("main") else {
        return false;
    };
    #[cfg(windows)]
    {
        // Without a tray icon a hidden window could not be reopened.
        match tray(app) {
            Some(tray) if tray.set_visible(true).is_ok() => window.hide().is_ok(),
            _ => window.minimize().is_ok(),
        }
    }
    #[cfg(not(windows))]
    {
        window.minimize().is_ok()
    }
}

pub fn show_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
    #[cfg(windows)]
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_visible(false);
    }
}

/// The tray menu follows the launcher language.
#[tauri::command]
pub fn set_tray_language(app: AppHandle, language: String) {
    let code = match language.as_str() {
        "en" => 1,
        "sr" => 2,
        "sr-cyrl" => 3,
        _ => 0,
    };
    LANGUAGE.store(code, Ordering::Relaxed);
    #[cfg(windows)]
    if let (Some(tray), Ok(menu)) = (app.tray_by_id(TRAY_ID), build_menu(&app)) {
        let _ = tray.set_menu(Some(menu));
    }
    #[cfg(not(windows))]
    let _ = app;
}
