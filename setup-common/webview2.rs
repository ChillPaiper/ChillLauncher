//! WebView2 check before the first window, shared by the launcher and the setup.
//!
//! Some systems (cleaned-up Windows builds, broken Edge removals) keep the registry entry of the
//! WebView2 Runtime while its files are gone. Tauri then cannot open a window, and Microsoft's
//! installer refuses to run because the runtime "is already installed". Before any window:
//! 1. if the system runtime works, nothing happens;
//! 2. otherwise we offer a repair: an elevated copy of this program removes the stale registry
//!    entry (only when the runtime files are really missing) and reinstalls the runtime;
//! 3. if that fails, we offer a private copy of WebView2 (the Fixed Version runtime) in
//!    `%LOCALAPPDATA%\ChillLauncher\WebView2Runtime`, used through
//!    `WEBVIEW2_BROWSER_EXECUTABLE_FOLDER` and needing no administrator rights.

#![cfg(windows)]

use sha2::{Digest, Sha256};
use std::ffi::c_void;
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// Command-line flag of the elevated repair run.
pub const REPAIR_FLAG: &str = "--repair-webview2";

const RUNTIME_CLIENT: &str = "{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";
const BOOTSTRAPPER_URL: &str = "https://go.microsoft.com/fwlink/p/?LinkId=2124703";
const FIXED_VERSION: &str = "156.0.4314.58";
const FIXED_URL: &str = "https://msedge.sf.dl.delivery.mp.microsoft.com/filestreamingservice/files/b7919cc9-680d-4253-bf32-732988e68aa6/Microsoft.WebView2.FixedVersionRuntime.156.0.4314.58.x64.cab";
const FIXED_SHA256: &str = "857dcfd6f7035508a29645fa2978c3a6a841f220df77cc366d318894e19f4792";
const ALLOWED_HOSTS: [&str; 2] = ["go.microsoft.com", "msedge.sf.dl.delivery.mp.microsoft.com"];

// ── Win32 ────────────────────────────────────────────────────
#[repr(C)]
struct ShellExecuteInfoW {
    cb_size: u32,
    f_mask: u32,
    hwnd: isize,
    lp_verb: *const u16,
    lp_file: *const u16,
    lp_parameters: *const u16,
    lp_directory: *const u16,
    n_show: i32,
    h_inst_app: isize,
    lp_id_list: *mut c_void,
    lp_class: *const u16,
    hkey_class: isize,
    dw_hot_key: u32,
    h_icon_or_monitor: isize,
    h_process: isize,
}

#[link(name = "user32")]
extern "system" {
    fn MessageBoxW(hwnd: isize, text: *const u16, caption: *const u16, kind: u32) -> i32;
}
#[link(name = "shell32")]
extern "system" {
    fn ShellExecuteExW(info: *mut ShellExecuteInfoW) -> i32;
}
#[link(name = "kernel32")]
extern "system" {
    fn WaitForSingleObject(handle: isize, millis: u32) -> u32;
    fn GetExitCodeProcess(handle: isize, code: *mut u32) -> i32;
    fn CloseHandle(handle: isize) -> i32;
    fn GetUserDefaultUILanguage() -> u16;
}

const MB_OK: u32 = 0x0;
const MB_YESNO: u32 = 0x4;
const MB_ICONERROR: u32 = 0x10;
const MB_ICONWARNING: u32 = 0x30;
const MB_ICONINFORMATION: u32 = 0x40;
const IDYES: i32 = 6;
const SEE_MASK_NOCLOSEPROCESS: u32 = 0x40;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn wide(text: &str) -> Vec<u16> {
    std::ffi::OsStr::new(text).encode_wide().chain(Some(0)).collect()
}

fn russian() -> bool {
    unsafe { GetUserDefaultUILanguage() & 0x3ff == 0x19 }
}

fn text(ru: &str, en: &str) -> String {
    if russian() { ru.into() } else { en.into() }
}

fn message(body: &str, kind: u32) -> i32 {
    let caption = wide("ChillLauncher");
    let body = wide(body);
    unsafe { MessageBoxW(0, body.as_ptr(), caption.as_ptr(), kind) }
}

// ── Detection ────────────────────────────────────────────────
fn system_runtime_works() -> bool {
    tauri::webview_version().map(|v| !v.trim().is_empty()).unwrap_or(false)
}

/// Whether any copy of the Evergreen runtime's browser is actually on disk.
fn evergreen_files_present() -> bool {
    let roots = [
        std::env::var_os("ProgramFiles(x86)").map(PathBuf::from),
        std::env::var_os("ProgramFiles").map(PathBuf::from),
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from),
    ];
    roots.into_iter().flatten().any(|root| {
        let app = root.join("Microsoft").join("EdgeWebView").join("Application");
        std::fs::read_dir(app)
            .map(|entries| entries.flatten().any(|e| e.path().join("msedgewebview2.exe").is_file()))
            .unwrap_or(false)
    })
}

fn fixed_root() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("ChillLauncher").join("WebView2Runtime"))
}

fn fixed_dir() -> Option<PathBuf> {
    let dir = fixed_root()?.join(FIXED_VERSION).join(format!("Microsoft.WebView2.FixedVersionRuntime.{FIXED_VERSION}.x64"));
    dir.join("msedgewebview2.exe").is_file().then_some(dir)
}

fn use_fixed(dir: &Path) {
    std::env::set_var("WEBVIEW2_BROWSER_EXECUTABLE_FOLDER", dir);
}

// ── Entry points ─────────────────────────────────────────────
/// Runs the elevated repair when this process was started for it; returns its exit code.
pub fn handle_repair_flag() -> Option<i32> {
    std::env::args().skip(1).any(|a| a == REPAIR_FLAG).then(|| match repair_elevated() {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("WebView2 repair failed: {error}");
            1
        }
    })
}

/// Makes sure a window can open. Returns false when the program should quit.
pub fn ensure_runtime() -> bool {
    if system_runtime_works() {
        return true;
    }
    if let Some(dir) = fixed_dir() {
        use_fixed(&dir);
        return true;
    }

    let repair = message(
        &text(
            "Для окна ChillLauncher нужен компонент Microsoft Edge WebView2, но на этом компьютере он не работает: удалён или повреждён.\n\nПочинить сейчас? Понадобятся права администратора и интернет.",
            "ChillLauncher needs the Microsoft Edge WebView2 component for its window, but it does not work on this computer: it was removed or is damaged.\n\nRepair it now? This needs administrator rights and an internet connection.",
        ),
        MB_YESNO | MB_ICONWARNING,
    );
    if repair == IDYES && run_elevated_repair() && system_runtime_works() {
        return true;
    }

    let private = message(
        &text(
            "Системный WebView2 починить не удалось.\n\nМожно скачать отдельную копию WebView2 только для ChillLauncher: около 310 МБ, на диске займёт около 700 МБ. Права администратора не нужны.\n\nСкачать?",
            "The system WebView2 could not be repaired.\n\nChillLauncher can download its own copy of WebView2: about 310 MB, about 700 MB on disk. No administrator rights are needed.\n\nDownload it?",
        ),
        MB_YESNO | MB_ICONWARNING,
    );
    if private != IDYES {
        return false;
    }
    message(
        &text(
            "Нажми OK, и скачивание начнётся. Это займёт несколько минут; окно ChillLauncher откроется само, когда всё будет готово.",
            "Click OK to start the download. It takes a few minutes; the ChillLauncher window opens by itself when it is ready.",
        ),
        MB_OK | MB_ICONINFORMATION,
    );
    match install_fixed() {
        Ok(dir) => {
            use_fixed(&dir);
            true
        }
        Err(error) => {
            message(
                &format!("{}\n\n{error}", text("Не удалось скачать WebView2.", "Could not download WebView2.")),
                MB_OK | MB_ICONERROR,
            );
            false
        }
    }
}

/// Starts this program elevated with the repair flag and waits for it. False if UAC was declined.
fn run_elevated_repair() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let verb = wide("runas");
    let file = wide(&exe.to_string_lossy());
    let params = wide(REPAIR_FLAG);
    let mut info = ShellExecuteInfoW {
        cb_size: std::mem::size_of::<ShellExecuteInfoW>() as u32,
        f_mask: SEE_MASK_NOCLOSEPROCESS,
        hwnd: 0,
        lp_verb: verb.as_ptr(),
        lp_file: file.as_ptr(),
        lp_parameters: params.as_ptr(),
        lp_directory: std::ptr::null(),
        n_show: 0,
        h_inst_app: 0,
        lp_id_list: std::ptr::null_mut(),
        lp_class: std::ptr::null(),
        hkey_class: 0,
        dw_hot_key: 0,
        h_icon_or_monitor: 0,
        h_process: 0,
    };
    unsafe {
        if ShellExecuteExW(&mut info) == 0 || info.h_process == 0 {
            return false;
        }
        WaitForSingleObject(info.h_process, 15 * 60 * 1000);
        let mut code = 1u32;
        GetExitCodeProcess(info.h_process, &mut code);
        CloseHandle(info.h_process);
        code == 0
    }
}

// ── Elevated repair ──────────────────────────────────────────
fn repair_elevated() -> Result<(), String> {
    if !evergreen_files_present() {
        remove_stale_registration();
    }
    let temp = std::env::temp_dir().join(format!("chill-webview2-{}", std::process::id()));
    std::fs::create_dir_all(&temp).map_err(|e| e.to_string())?;
    let setup = temp.join("MicrosoftEdgeWebview2Setup.exe");
    let result = download(BOOTSTRAPPER_URL, &setup, 16 * 1024 * 1024, None).and_then(|_| {
        use std::os::windows::process::CommandExt;
        let status = std::process::Command::new(&setup)
            .args(["/silent", "/install"])
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .map_err(|e| e.to_string())?;
        // 0 = installed; the bootstrapper also reports "already installed" with a non-zero code.
        if status.success() || evergreen_files_present() { Ok(()) } else { Err(format!("installer exit code {:?}", status.code())) }
    });
    let _ = std::fs::remove_dir_all(&temp);
    result
}

/// Removes EdgeUpdate's record of a runtime whose files are gone, so the installer runs again.
fn remove_stale_registration() {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;
    for (hive, path) in [
        (HKEY_LOCAL_MACHINE, "SOFTWARE\\WOW6432Node\\Microsoft\\EdgeUpdate\\Clients"),
        (HKEY_LOCAL_MACHINE, "SOFTWARE\\Microsoft\\EdgeUpdate\\Clients"),
        (HKEY_CURRENT_USER, "Software\\Microsoft\\EdgeUpdate\\Clients"),
    ] {
        if let Ok(clients) = RegKey::predef(hive).open_subkey_with_flags(path, winreg::enums::KEY_ALL_ACCESS) {
            let _ = clients.delete_subkey_all(RUNTIME_CLIENT);
        }
    }
}

// ── Private Fixed Version runtime ────────────────────────────
fn install_fixed() -> Result<PathBuf, String> {
    let root = fixed_root().ok_or("LOCALAPPDATA is not set")?;
    let target = root.join(FIXED_VERSION);
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let cab = root.join("runtime.cab.part");
    download(FIXED_URL, &cab, 400 * 1024 * 1024, Some(FIXED_SHA256))?;
    let _ = std::fs::remove_dir_all(&target);
    std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
    use std::os::windows::process::CommandExt;
    let expanded = std::process::Command::new("expand.exe")
        .arg(&cab)
        .arg("-F:*")
        .arg(&target)
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|e| format!("expand.exe: {e}"))?;
    let _ = std::fs::remove_file(&cab);
    if !expanded.success() {
        return Err(format!("expand.exe exit code {:?}", expanded.code()));
    }
    // The runtime's sandboxed processes need read access to their own files (Windows 10).
    for sid in ["*S-1-15-2-1", "*S-1-15-2-2"] {
        let _ = std::process::Command::new("icacls.exe")
            .arg(&target)
            .args(["/grant", &format!("{sid}:(OI)(CI)(RX)"), "/T", "/C", "/Q"])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }
    fixed_dir().ok_or_else(|| "msedgewebview2.exe is missing after unpacking".to_string())
}

fn download(url: &str, dest: &Path, max_bytes: u64, sha256: Option<&str>) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    runtime.block_on(async {
        let client = reqwest::Client::builder()
            .https_only(true)
            .connect_timeout(std::time::Duration::from_secs(20))
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                let allowed = attempt.url().host_str().is_some_and(|h| ALLOWED_HOSTS.contains(&h));
                if attempt.previous().len() > 5 || !allowed { attempt.stop() } else { attempt.follow() }
            }))
            .build()
            .map_err(|e| e.to_string())?;
        let mut response = client.get(url).send().await.map_err(|e| e.to_string())?;
        if !response.status().is_success() {
            return Err(format!("HTTP {}", response.status()));
        }
        if response.url().host_str().map_or(true, |h| !ALLOWED_HOSTS.contains(&h)) {
            return Err("Unexpected download host".into());
        }
        let mut file = std::fs::File::create(dest).map_err(|e| e.to_string())?;
        let mut hasher = Sha256::new();
        let mut total = 0u64;
        while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
            total += chunk.len() as u64;
            if total > max_bytes {
                return Err("Download is larger than expected".into());
            }
            hasher.update(&chunk);
            file.write_all(&chunk).map_err(|e| e.to_string())?;
        }
        file.sync_all().map_err(|e| e.to_string())?;
        if let Some(expected) = sha256 {
            let actual: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
            if actual != expected {
                let _ = std::fs::remove_file(dest);
                return Err("Checksum mismatch".into());
            }
        }
        Ok(())
    })
}
