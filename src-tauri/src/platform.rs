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
        rooms_supported: cfg!(all(windows, target_arch = "x86_64")),
        installer_updates: cfg!(windows),
    }
}
