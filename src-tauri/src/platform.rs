use serde::Serialize;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LauncherPlatform {
    os: &'static str,
    arch: &'static str,
    version: &'static str,
    rooms_supported: bool,
    installer_updates: bool,
}

#[tauri::command]
pub fn get_launcher_platform() -> LauncherPlatform {
    LauncherPlatform {
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        version: env!("CARGO_PKG_VERSION"),
        rooms_supported: cfg!(all(target_arch = "x86_64", any(windows, target_os = "linux"))),
        installer_updates: cfg!(windows),
    }
}

/// Variables set by `prepare_linux_webview`, so the game does not inherit them.
#[cfg(target_os = "linux")]
static WEBVIEW_ENV: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();

/// WebKitGTK shows a blank, frozen or crashing window on NVIDIA graphics: the
/// DMA-BUF renderer fails with the proprietary driver and with nouveau, and
/// Wayland explicit sync breaks with the proprietary one. Intel and AMD work
/// with the defaults, so only NVIDIA systems get the workaround. A value the
/// user set explicitly is left alone. Must run before any thread is started.
#[cfg(target_os = "linux")]
pub fn prepare_linux_webview() {
    use std::path::Path;
    let proprietary = Path::new("/proc/driver/nvidia/version").exists()
        || Path::new("/sys/module/nvidia").exists();
    let nouveau = Path::new("/sys/module/nouveau").exists();
    let mut wanted = Vec::new();
    if proprietary || nouveau {
        wanted.push(("WEBKIT_DISABLE_DMABUF_RENDERER", "1"));
    }
    if proprietary {
        wanted.push(("__NV_DISABLE_EXPLICIT_SYNC", "1"));
    }
    let mut applied = Vec::new();
    for (key, value) in wanted {
        if std::env::var_os(key).is_none() {
            std::env::set_var(key, value);
            applied.push(key);
        }
    }
    let _ = WEBVIEW_ENV.set(applied);
}

/// Removes the launcher's own WebKitGTK workarounds from a child process.
pub fn clean_child_env(command: &mut std::process::Command) {
    #[cfg(target_os = "linux")]
    for key in WEBVIEW_ENV.get().into_iter().flatten() {
        command.env_remove(key);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = command;
}
