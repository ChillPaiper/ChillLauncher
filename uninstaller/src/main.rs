#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::collections::BTreeSet;
use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Read, Write};
use std::iter::once;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::{null, null_mut};
use std::thread;
use std::time::Duration;
use winreg::enums::*;
use winreg::RegKey;

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::Controls::{DRAWITEMSTRUCT, ODS_SELECTED};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(once(0)).collect()
}

fn from_wide(w: &[u16]) -> String {
    let len = w.iter().position(|&c| c == 0).unwrap_or(w.len());
    String::from_utf16_lossy(&w[..len])
}

const SS_LEFT: u32 = 0x00000000;
// Global control IDs
const ID_BTN_UNINSTALL: isize = 101;
const ID_BTN_CANCEL: isize = 102;
const ID_BTN_CLOSE: isize = 103;
const ID_CHK_USERDATA: isize = 104;

// Global state for window procedure
static mut HWND_MAIN: HWND = 0;
static mut HWND_TITLE: HWND = 0;
static mut HWND_SUBTITLE: HWND = 0;
static mut HWND_CHK: HWND = 0;
static mut HWND_BTN_UNINSTALL: HWND = 0;
static mut HWND_BTN_CANCEL: HWND = 0;
static mut HWND_BTN_CLOSE: HWND = 0;
static mut HWND_STATUS: HWND = 0;
static mut DELETE_USER_DATA: bool = false;
static mut APP_ICON: HICON = 0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    Confirm,
    Working,
    Complete,
    Error,
}

static mut SCREEN: Screen = Screen::Confirm;

static mut HFONT_TITLE: HFONT = 0;
static mut HFONT_NORMAL: HFONT = 0;
static mut HFONT_DETAIL: HFONT = 0;
static mut HBRUSH_BG: HBRUSH = 0;
static mut HBRUSH_CARD: HBRUSH = 0;

const fn rgb(red: u8, green: u8, blue: u8) -> COLORREF {
    red as u32 | ((green as u32) << 8) | ((blue as u32) << 16)
}

// Match the launcher palette while keeping the destructive action unmistakable.
const COLOR_BG: COLORREF = rgb(17, 23, 21);
const COLOR_CARD: COLORREF = rgb(37, 48, 40);
const COLOR_CARD_BORDER: COLORREF = rgb(79, 96, 80);
const COLOR_TEXT: COLORREF = rgb(243, 245, 237);
const COLOR_MUTED: COLORREF = rgb(184, 198, 183);
const COLOR_KHAKI: COLORREF = rgb(174, 196, 163);
const COLOR_INDIGO: COLORREF = rgb(200, 190, 249);
const COLOR_DANGER: COLORREF = rgb(215, 156, 141);

unsafe fn draw_owner_button(item: &DRAWITEMSTRUCT) {
    let hdc = item.hDC;
    let mut rect = item.rcItem;
    let selected = item.itemState & ODS_SELECTED != 0;

    SetBkMode(hdc, TRANSPARENT as i32);
    SelectObject(hdc, HFONT_NORMAL as _);

    if item.CtlID as isize == ID_CHK_USERDATA {
        let background = CreateSolidBrush(COLOR_CARD);
        FillRect(hdc, &rect, background);
        DeleteObject(background);

        let box_rect = RECT { left: 10, top: 25, right: 58, bottom: 53 };
        let fill = CreateSolidBrush(if DELETE_USER_DATA { rgb(91, 73, 122) } else { rgb(27, 39, 31) });
        let border = CreatePen(
            PS_SOLID,
            1,
            if DELETE_USER_DATA {
                COLOR_INDIGO
            } else {
                rgb(117, 137, 118)
            },
        );
        let old_brush = SelectObject(hdc, fill as _);
        let old_pen = SelectObject(hdc, border as _);
        RoundRect(
            hdc,
            box_rect.left,
            box_rect.top,
            box_rect.right,
            box_rect.bottom,
            28,
            28,
        );
        SelectObject(hdc, old_brush);
        SelectObject(hdc, old_pen);
        DeleteObject(fill);
        DeleteObject(border);

        let thumb = CreateSolidBrush(if DELETE_USER_DATA { COLOR_TEXT } else { COLOR_MUTED });
        let old_thumb = SelectObject(hdc, thumb as _);
        let null_pen = GetStockObject(NULL_PEN as i32);
        let old_thumb_pen = SelectObject(hdc, null_pen);
        let thumb_left = if DELETE_USER_DATA { 34 } else { 14 };
        Ellipse(hdc, thumb_left, 29, thumb_left + 20, 49);
        SelectObject(hdc, old_thumb);
        SelectObject(hdc, old_thumb_pen);
        DeleteObject(thumb);

        let mut text_rect = RECT {
            left: 77,
            top: 7,
            right: rect.right,
            bottom: 40,
        };
        let text = to_wide("Удалить настройки и данные лаунчера");
        SetTextColor(hdc, COLOR_TEXT);
        DrawTextW(
            hdc,
            text.as_ptr(),
            -1,
            &mut text_rect,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );

        SelectObject(hdc, HFONT_DETAIL as _);
        let mut detail_rect = RECT {
            left: 77,
            top: 38,
            right: rect.right,
            bottom: rect.bottom,
        };
        let detail = to_wide("Сохранённые аккаунты и локальные настройки будут удалены.");
        SetTextColor(hdc, COLOR_MUTED);
        DrawTextW(
            hdc,
            detail.as_ptr(),
            -1,
            &mut detail_rect,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        return;
    }

    let destructive = item.CtlID as isize == ID_BTN_UNINSTALL;
    let finish = item.CtlID as isize == ID_BTN_CLOSE;
    let fill_color = if destructive {
        if selected {
            rgb(192, 130, 116)
        } else {
            COLOR_DANGER
        }
    } else if finish {
        if selected {
            rgb(181, 169, 236)
        } else {
            COLOR_INDIGO
        }
    } else if selected {
        rgb(53, 66, 55)
    } else {
        rgb(38, 49, 41)
    };
    let border_color = if destructive {
        rgb(231, 184, 171)
    } else if finish {
        rgb(222, 214, 255)
    } else {
        COLOR_CARD_BORDER
    };
    let fill = CreateSolidBrush(fill_color);
    let border = CreatePen(PS_SOLID, 1, border_color);
    let old_brush = SelectObject(hdc, fill as _);
    let old_pen = SelectObject(hdc, border as _);
    RoundRect(hdc, rect.left, rect.top, rect.right, rect.bottom, 13, 13);
    SelectObject(hdc, old_brush);
    SelectObject(hdc, old_pen);
    DeleteObject(fill);
    DeleteObject(border);

    let mut text = [0u16; 128];
    let length = GetWindowTextW(item.hwndItem, text.as_mut_ptr(), text.len() as i32);
    SetTextColor(
        hdc,
        if destructive || finish {
            COLOR_BG
        } else {
            COLOR_TEXT
        },
    );
    DrawTextW(
        hdc,
        text.as_ptr(),
        length,
        &mut rect,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
    );
}

fn same_windows_path(left: &Path, right: &Path) -> bool {
    left.to_string_lossy()
        .eq_ignore_ascii_case(&right.to_string_lossy())
}

fn terminate_launcher_processes(install_dir: &Path) {
    let expected_paths = [
        install_dir.join("ChillLauncher.exe"),
        install_dir.join("craft-launcher.exe"),
    ];
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == -1 {
            return;
        }

        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;

        if Process32FirstW(snapshot, &mut entry) != 0 {
            loop {
                let name = from_wide(&entry.szExeFile);
                if name.eq_ignore_ascii_case("ChillLauncher.exe")
                    || name.eq_ignore_ascii_case("craft-launcher.exe")
                {
                    let h_proc = OpenProcess(
                        PROCESS_TERMINATE | SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                        0,
                        entry.th32ProcessID,
                    );
                    if h_proc != 0 {
                        let mut image = vec![0u16; 32768];
                        let mut image_len = image.len() as u32;
                        let belongs_to_install = QueryFullProcessImageNameW(
                            h_proc,
                            0,
                            image.as_mut_ptr(),
                            &mut image_len,
                        ) != 0
                            && expected_paths.iter().any(|expected| {
                                same_windows_path(
                                    Path::new(&String::from_utf16_lossy(
                                        &image[..image_len as usize],
                                    )),
                                    expected,
                                )
                            });
                        if belongs_to_install {
                            let _ = TerminateProcess(h_proc, 0);
                            let _ = WaitForSingleObject(h_proc, 3000);
                        }
                        let _ = CloseHandle(h_proc);
                    }
                }

                if Process32NextW(snapshot, &mut entry) == 0 {
                    break;
                }
            }
        }
        let _ = CloseHandle(snapshot);
    }
    // Allow OS file handles to settle
    thread::sleep(Duration::from_millis(500));
}

fn remove_shortcuts_and_registry(_install_dir: &Path) -> Result<(), String> {
    let mut errors = Vec::new();

    // 1. Desktop shortcut
    if let Some(user_dirs) = directories::UserDirs::new() {
        if let Some(desktop) = user_dirs.desktop_dir() {
            let lnk = desktop.join("ChillLauncher.lnk");
            if lnk.exists() {
                if let Err(error) = fs::remove_file(&lnk) {
                    errors.push(format!(
                        "Не удалось удалить ярлык {}: {error}",
                        lnk.display()
                    ));
                }
            }
        }
    }

    // 2. Start Menu shortcut
    if let Some(base_dirs) = directories::BaseDirs::new() {
        let start_menu = base_dirs
            .data_dir()
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs")
            .join("ChillLauncher.lnk");
        if start_menu.exists() {
            if let Err(error) = fs::remove_file(&start_menu) {
                errors.push(format!(
                    "Не удалось удалить ярлык {}: {error}",
                    start_menu.display()
                ));
            }
        }
    }

    // 3. Registry uninstaller entry
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let subkey_path = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
    match hkcu.open_subkey_with_flags(subkey_path, KEY_WRITE) {
        Ok(key) => {
            if let Err(error) = key.delete_subkey_all("ChillLauncher") {
                if error.kind() != io::ErrorKind::NotFound {
                    errors.push(format!("Не удалось удалить запись деинсталлятора: {error}"));
                }
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => errors.push(format!(
            "Не удалось открыть раздел реестра деинсталлятора: {error}"
        )),
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("\n"))
    }
}

fn read_account_uuids(path: &Path) -> Result<BTreeSet<String>, String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("Не удалось проверить {}: {error}", path.display()))?;
    if !metadata.file_type().is_file() || metadata.file_type().is_symlink() {
        return Err(format!("{} не является обычным файлом", path.display()));
    }
    if metadata.len() > 4 * 1024 * 1024 {
        return Err(format!("{} слишком большой", path.display()));
    }

    let mut content = String::new();
    fs::File::open(path)
        .and_then(|mut file| file.read_to_string(&mut content))
        .map_err(|error| format!("Не удалось прочитать {}: {error}", path.display()))?;
    let accounts: serde_json::Value = serde_json::from_str(&content)
        .map_err(|error| format!("Повреждён {}: {error}", path.display()))?;
    let accounts = accounts
        .as_array()
        .ok_or_else(|| format!("{} имеет неверный формат", path.display()))?;

    let mut uuids = BTreeSet::new();
    for account in accounts {
        if let Some(uuid) = account.get("uuid").and_then(|value| value.as_str()) {
            if !uuid.is_empty()
                && uuid.len() <= 64
                && uuid
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric() || character == '-')
            {
                uuids.insert(uuid.to_string());
            }
        }
    }
    Ok(uuids)
}

fn remove_account_credentials(account_data_dir: &Path) -> Result<(), String> {
    let account_files = [
        account_data_dir.join("accounts.json"),
        account_data_dir.join("accounts.bak"),
    ];
    let existing: Vec<_> = account_files.iter().filter(|path| path.exists()).collect();
    if existing.is_empty() {
        return Ok(());
    }

    let mut uuids = BTreeSet::new();
    let mut parse_errors = Vec::new();
    for path in existing {
        match read_account_uuids(path) {
            Ok(found) => uuids.extend(found),
            Err(error) => parse_errors.push(error),
        }
    }
    if uuids.is_empty() && !parse_errors.is_empty() {
        return Err(parse_errors.join("\n"));
    }

    let mut errors = Vec::new();
    for uuid in uuids {
        for field in ["access_token", "refresh_token"] {
            let key = format!("{}_{}", uuid, field);
            match keyring::Entry::new("CraftLauncher", &key) {
                Ok(entry) => match entry.delete_credential() {
                    Ok(()) | Err(keyring::Error::NoEntry) => {}
                    Err(error) => errors.push(format!(
                        "Не удалось удалить сохранённые данные аккаунта {uuid}: {error}"
                    )),
                },
                Err(error) => errors.push(format!(
                    "Не удалось открыть сохранённые данные аккаунта {uuid}: {error}"
                )),
            }
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("\n"))
    }
}

fn perform_actual_uninstall(delete_user_data: bool) -> Result<(), String> {
    // 1. Get current installation folder
    let current_exe = env::current_exe().map_err(|e| format!("{e}"))?;
    let install_dir = current_exe
        .parent()
        .ok_or_else(|| "Failed to get install dir".to_string())?;
    if !current_exe
        .file_name()
        .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("Uninstall.exe"))
        || !install_dir
            .file_name()
            .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("ChillLauncher"))
    {
        return Err("Деинсталлятор запущен не из папки установки ChillLauncher".to_string());
    }

    // 2. Terminate only launcher processes running from this installation.
    terminate_launcher_processes(install_dir);

    // 3. Remove ChillLauncher.exe (retry up to 5 times if locked)
    let launcher_exe = install_dir.join("ChillLauncher.exe");
    if launcher_exe.exists() {
        let mut removed = false;
        for _ in 0..5 {
            if fs::remove_file(&launcher_exe).is_ok() {
                removed = true;
                break;
            }
            terminate_launcher_processes(install_dir);
            thread::sleep(Duration::from_millis(300));
        }
        if !removed {
            return Err(
                "Не удалось удалить ChillLauncher.exe — файл заблокирован другой программой."
                    .to_string(),
            );
        }
    }

    // 4. Safely remove ONLY launcher-specific logs/temp files in install dir (NEVER delete user/game files or subfolders!)
    let mut cleanup_errors = Vec::new();
    let known_launcher_files = ["launcher_debug.log", "crash.log"];
    for name in &known_launcher_files {
        let f = install_dir.join(name);
        if f.exists() {
            if let Err(error) = fs::remove_file(&f) {
                cleanup_errors.push(format!("Не удалось удалить {}: {error}", f.display()));
            }
        }
    }

    // 5. Remove shortcuts and registry keys
    if let Err(error) = remove_shortcuts_and_registry(install_dir) {
        cleanup_errors.push(error);
    }

    // 6. User data deletion (only if explicitly requested!)
    if delete_user_data {
        if let Some(base_dirs) = directories::BaseDirs::new() {
            let craft_data = base_dirs.data_dir().join(".craft-launcher");
            if craft_data.exists() {
                if let Err(error) = fs::remove_dir_all(&craft_data) {
                    cleanup_errors.push(format!(
                        "Не удалось удалить {}: {error}",
                        craft_data.display()
                    ));
                }
            }
            let craft_launcher_data = base_dirs.data_dir().join("CraftLauncher");
            if let Err(error) = remove_account_credentials(&craft_launcher_data) {
                cleanup_errors.push(error);
            }
            if craft_launcher_data.exists() {
                if let Err(error) = fs::remove_dir_all(&craft_launcher_data) {
                    cleanup_errors.push(format!(
                        "Не удалось удалить {}: {error}",
                        craft_launcher_data.display()
                    ));
                }
            }
            // Remove the legacy name used by early installer builds too.
            let legacy_data = base_dirs.data_dir().join("ChillLauncher");
            if legacy_data.exists() {
                if let Err(error) = fs::remove_dir_all(&legacy_data) {
                    cleanup_errors.push(format!(
                        "Не удалось удалить {}: {error}",
                        legacy_data.display()
                    ));
                }
            }
        } else {
            cleanup_errors.push("Не удалось определить папку данных пользователя".to_string());
        }
    }

    if cleanup_errors.is_empty() {
        Ok(())
    } else {
        Err(cleanup_errors.join("\n"))
    }
}

fn schedule_self_delete() -> Result<(), String> {
    let current_exe = env::current_exe()
        .map_err(|error| format!("Не удалось определить путь деинсталлятора: {error}"))?;
    let install_dir = current_exe
        .parent()
        .ok_or_else(|| "Не удалось определить папку деинсталлятора".to_string())?
        .to_path_buf();

    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let temp_cleanup_exe = env::temp_dir().join(format!(
        "chill_uninstall_cleanup_{}_{}.exe",
        unsafe { GetCurrentProcessId() },
        unique
    ));

    // Copy our binary to a new temp file so it can run while current_exe is deleted.
    let copy_result = (|| -> Result<(), io::Error> {
        let mut source = fs::File::open(&current_exe)?;
        let mut destination = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_cleanup_exe)?;
        io::copy(&mut source, &mut destination)?;
        destination.flush()?;
        destination.sync_all()?;
        Ok(())
    })();
    if let Err(error) = copy_result {
        let _ = fs::remove_file(&temp_cleanup_exe);
        return Err(format!(
            "Не удалось подготовить завершение удаления: {error}"
        ));
    }

    let pid = unsafe { GetCurrentProcessId() }.to_string();
    let current_exe_arg = current_exe.to_string_lossy().into_owned();
    let install_dir_arg = install_dir.to_string_lossy().into_owned();
    let mut cmd = Command::new(&temp_cleanup_exe);
    cmd.args([
        "--cleanup",
        pid.as_str(),
        current_exe_arg.as_str(),
        install_dir_arg.as_str(),
    ]);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    if let Err(error) = cmd.spawn() {
        let _ = fs::remove_file(&temp_cleanup_exe);
        return Err(format!("Не удалось запустить завершающую очистку: {error}"));
    }

    Ok(())
}

unsafe fn finish_uninstall_or_report() {
    match schedule_self_delete() {
        Ok(()) => std::process::exit(0),
        Err(error) => show_error_screen("Ошибка завершения удаления", &error),
    }
}

unsafe fn show_completed_screen(delete_user_data: bool) {
    SCREEN = Screen::Complete;
    SetWindowTextW(HWND_TITLE, to_wide("Удаление завершено").as_ptr());
    SetWindowTextW(
        HWND_SUBTITLE,
        to_wide("ChillLauncher и его ярлыки удалены с компьютера.").as_ptr(),
    );
    SetWindowTextW(
        HWND_STATUS,
        to_wide(if delete_user_data {
            "Настройки и данные лаунчера тоже удалены."
        } else {
            "Настройки и данные лаунчера сохранены."
        })
        .as_ptr(),
    );
    ShowWindow(HWND_SUBTITLE, SW_SHOW);
    ShowWindow(HWND_STATUS, SW_SHOW);
    ShowWindow(HWND_BTN_CLOSE, SW_SHOW);
    InvalidateRect(HWND_MAIN, null(), 1);
}

unsafe fn show_error_screen(title: &str, message: &str) {
    SCREEN = Screen::Error;
    SetWindowTextW(HWND_TITLE, to_wide(title).as_ptr());
    SetWindowTextW(
        HWND_SUBTITLE,
        to_wide("Не удалось завершить удаление. Подробности ниже.").as_ptr(),
    );
    SetWindowTextW(HWND_STATUS, to_wide(message).as_ptr());
    ShowWindow(HWND_SUBTITLE, SW_SHOW);
    ShowWindow(HWND_STATUS, SW_SHOW);
    ShowWindow(HWND_BTN_CLOSE, SW_SHOW);
    InvalidateRect(HWND_MAIN, null(), 1);
}

fn run_cleanup_helper(args: &[String]) {
    // args: [exe, "--cleanup", pid, uninstall_exe, install_dir]
    if args.len() < 5 {
        return;
    }

    let pid: u32 = match args[2].parse() {
        Ok(p) => p,
        Err(_) => return,
    };
    let uninstall_exe = PathBuf::from(&args[3]);
    let install_dir = PathBuf::from(&args[4]);
    if !uninstall_exe.is_absolute()
        || !install_dir.is_absolute()
        || uninstall_exe
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
        || install_dir
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
        || !install_dir
            .file_name()
            .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("ChillLauncher"))
        || !uninstall_exe
            .file_name()
            .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("Uninstall.exe"))
        || uninstall_exe
            .parent()
            .is_none_or(|parent| !same_windows_path(parent, &install_dir))
    {
        return;
    }

    unsafe {
        let h_parent = OpenProcess(SYNCHRONIZE, 0, pid);
        if h_parent != 0 {
            let _ = WaitForSingleObject(h_parent, 8000);
            let _ = CloseHandle(h_parent);
        }
    }

    // Try deleting Uninstall.exe in a loop for up to 5 seconds
    for _ in 0..25 {
        if !uninstall_exe.exists() || fs::remove_file(&uninstall_exe).is_ok() {
            break;
        }
        thread::sleep(Duration::from_millis(200));
    }

    // ONLY remove install_dir if its folder name is explicitly "ChillLauncher" (case-insensitive)
    // NEVER remove arbitrary folders like "D:\TTT", "D:\Games", or user root directories!
    if let Some(folder_name) = install_dir.file_name() {
        if folder_name
            .to_string_lossy()
            .eq_ignore_ascii_case("ChillLauncher")
        {
            let _ = fs::remove_dir(&install_dir);
        }
    }

    // Self-delete cleanup helper via Win32 FileDispositionInfo / DeleteFile on reboot
    let current_exe = env::current_exe().unwrap_or_default();
    unsafe {
        let wide = to_wide(&current_exe.to_string_lossy());
        let _ = MoveFileExW(wide.as_ptr(), null(), MOVEFILE_DELAY_UNTIL_REBOOT);
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CREATE => {
            HWND_MAIN = hwnd;

            // Segoe UI keeps longer Russian labels crisp at Windows scaling levels.
            HBRUSH_BG = CreateSolidBrush(COLOR_BG);
            HBRUSH_CARD = CreateSolidBrush(COLOR_CARD);

            let font_name = to_wide("Segoe UI");
            HFONT_TITLE = CreateFontW(
                30,
                0,
                0,
                0,
                FW_BOLD as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                OUT_DEFAULT_PRECIS as u32,
                CLIP_DEFAULT_PRECIS as u32,
                CLEARTYPE_QUALITY as u32,
                (DEFAULT_PITCH | FF_DONTCARE) as u32,
                font_name.as_ptr(),
            );
            HFONT_NORMAL = CreateFontW(
                21,
                0,
                0,
                0,
                FW_NORMAL as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                OUT_DEFAULT_PRECIS as u32,
                CLIP_DEFAULT_PRECIS as u32,
                CLEARTYPE_QUALITY as u32,
                (DEFAULT_PITCH | FF_DONTCARE) as u32,
                font_name.as_ptr(),
            );
            HFONT_DETAIL = CreateFontW(
                18,
                0,
                0,
                0,
                FW_NORMAL as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                OUT_DEFAULT_PRECIS as u32,
                CLIP_DEFAULT_PRECIS as u32,
                CLEARTYPE_QUALITY as u32,
                (DEFAULT_PITCH | FF_DONTCARE) as u32,
                font_name.as_ptr(),
            );

            // Title Label
            let w_title = to_wide("Удалить ChillLauncher?");
            let cls_static = to_wide("STATIC");
            HWND_TITLE = CreateWindowExW(
                0,
                cls_static.as_ptr(),
                w_title.as_ptr(),
                WS_CHILD | WS_VISIBLE | SS_LEFT as u32,
                90,
                49,
                570,
                42,
                hwnd,
                0,
                GetModuleHandleW(null()),
                null(),
            );
            SendMessageW(HWND_TITLE, WM_SETFONT, HFONT_TITLE as usize, 1);

            // Subtitle Label
            let w_sub = to_wide("Лаунчер и созданные им ярлыки будут удалены с компьютера.");
            HWND_SUBTITLE = CreateWindowExW(
                0,
                cls_static.as_ptr(),
                w_sub.as_ptr(),
                WS_CHILD | WS_VISIBLE | SS_LEFT as u32,
                90,
                94,
                570,
                42,
                hwnd,
                0,
                GetModuleHandleW(null()),
                null(),
            );
            SendMessageW(HWND_SUBTITLE, WM_SETFONT, HFONT_NORMAL as usize, 1);

            // Checkbox: delete user data
            let w_chk = to_wide("");
            let cls_button = to_wide("BUTTON");
            HWND_CHK = CreateWindowExW(
                0,
                cls_button.as_ptr(),
                w_chk.as_ptr(),
                WS_CHILD | WS_VISIBLE | BS_OWNERDRAW as u32,
                42,
                159,
                620,
                82,
                hwnd,
                ID_CHK_USERDATA,
                GetModuleHandleW(null()),
                null(),
            );
            SendMessageW(HWND_CHK, WM_SETFONT, HFONT_NORMAL as usize, 1);

            // Status label (hidden initially)
            let w_empty = to_wide("");
            HWND_STATUS = CreateWindowExW(
                0,
                cls_static.as_ptr(),
                w_empty.as_ptr(),
                WS_CHILD | SS_LEFT as u32,
                104,
                200,
                540,
                51,
                hwnd,
                0,
                GetModuleHandleW(null()),
                null(),
            );
            SendMessageW(HWND_STATUS, WM_SETFONT, HFONT_NORMAL as usize, 1);

            // Uninstall Button
            let w_btn_uninstall = to_wide("Удалить");
            HWND_BTN_UNINSTALL = CreateWindowExW(
                0,
                cls_button.as_ptr(),
                w_btn_uninstall.as_ptr(),
                WS_CHILD | WS_VISIBLE | BS_OWNERDRAW as u32,
                344,
                309,
                150,
                51,
                hwnd,
                ID_BTN_UNINSTALL,
                GetModuleHandleW(null()),
                null(),
            );
            SendMessageW(HWND_BTN_UNINSTALL, WM_SETFONT, HFONT_NORMAL as usize, 1);

            // Cancel Button
            let w_btn_cancel = to_wide("Отмена");
            HWND_BTN_CANCEL = CreateWindowExW(
                0,
                cls_button.as_ptr(),
                w_btn_cancel.as_ptr(),
                WS_CHILD | WS_VISIBLE | BS_OWNERDRAW as u32,
                510,
                309,
                150,
                51,
                hwnd,
                ID_BTN_CANCEL,
                GetModuleHandleW(null()),
                null(),
            );
            SendMessageW(HWND_BTN_CANCEL, WM_SETFONT, HFONT_NORMAL as usize, 1);

            // Finish/Close Button (hidden initially)
            let w_btn_close = to_wide("Закрыть");
            HWND_BTN_CLOSE = CreateWindowExW(
                0,
                cls_button.as_ptr(),
                w_btn_close.as_ptr(),
                WS_CHILD | BS_OWNERDRAW as u32,
                510,
                309,
                150,
                51,
                hwnd,
                ID_BTN_CLOSE,
                GetModuleHandleW(null()),
                null(),
            );
            SendMessageW(HWND_BTN_CLOSE, WM_SETFONT, HFONT_NORMAL as usize, 1);

            0
        }

        WM_PAINT => {
            let mut paint: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut paint);
            let mut client: RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut client);

            FillRect(hdc, &client, HBRUSH_BG);

            let card_border = CreatePen(PS_SOLID, 1, COLOR_CARD_BORDER);
            let old_brush = SelectObject(hdc, HBRUSH_CARD as _);
            let old_pen = SelectObject(hdc, card_border as _);
            RoundRect(hdc, 28, 145, client.right - 28, 266, 18, 18);
            SelectObject(hdc, old_brush);
            SelectObject(hdc, old_pen);
            DeleteObject(card_border);

            if SCREEN != Screen::Confirm {
                let badge_color = if SCREEN == Screen::Error {
                    COLOR_DANGER
                } else if SCREEN == Screen::Working {
                    COLOR_INDIGO
                } else {
                    COLOR_KHAKI
                };
                let badge_fill = CreateSolidBrush(rgb(31, 42, 34));
                let badge_border = CreatePen(PS_SOLID, 1, badge_color);
                let old_badge_fill = SelectObject(hdc, badge_fill as _);
                let old_badge_border = SelectObject(hdc, badge_border as _);
                Ellipse(hdc, 49, 185, 83, 219);
                SelectObject(hdc, old_badge_fill);
                SelectObject(hdc, old_badge_border);
                DeleteObject(badge_fill);
                DeleteObject(badge_border);

                SetBkMode(hdc, TRANSPARENT as i32);
                SelectObject(hdc, HFONT_DETAIL as _);
                SetTextColor(hdc, badge_color);
                let badge = to_wide(match SCREEN {
                    Screen::Complete => "✓",
                    Screen::Error => "!",
                    _ => "•",
                });
                let mut badge_rect = RECT {
                    left: 49,
                    top: 185,
                    right: 83,
                    bottom: 219,
                };
                DrawTextW(
                    hdc,
                    badge.as_ptr(),
                    -1,
                    &mut badge_rect,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );

                let label = to_wide(match SCREEN {
                    Screen::Complete => "ДАННЫЕ ЛАУНЧЕРА",
                    Screen::Error => "ТРЕБУЕТСЯ ВНИМАНИЕ",
                    _ => "УДАЛЕНИЕ",
                });
                let mut label_rect = RECT {
                    left: 104,
                    top: 166,
                    right: client.right - 46,
                    bottom: 196,
                };
                DrawTextW(
                    hdc,
                    label.as_ptr(),
                    -1,
                    &mut label_rect,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                );
            }

            let separator = CreatePen(PS_SOLID, 1, rgb(57, 70, 59));
            let old_separator = SelectObject(hdc, separator as _);
            MoveToEx(hdc, 28, 286, null_mut());
            LineTo(hdc, client.right - 28, 286);
            SelectObject(hdc, old_separator);
            DeleteObject(separator);

            SetBkMode(hdc, TRANSPARENT as i32);
            SelectObject(hdc, HFONT_DETAIL as _);
            SetTextColor(hdc, COLOR_KHAKI);
            let eyebrow = to_wide("CHILLLAUNCHER  ·  УДАЛЕНИЕ");
            let mut eyebrow_rect = RECT { left: 32, top: 13, right: client.right - 32, bottom: 37 };
            DrawTextW(hdc, eyebrow.as_ptr(), -1, &mut eyebrow_rect, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

            if APP_ICON != 0 {
                DrawIconEx(hdc, 37, 52, APP_ICON, 36, 36, 0, 0, DI_NORMAL);
            }

            EndPaint(hwnd, &paint);
            0
        }

        WM_ERASEBKGND => 1,

        WM_DRAWITEM => {
            let item = &*(lparam as *const DRAWITEMSTRUCT);
            draw_owner_button(item);
            1
        }

        WM_CTLCOLORSTATIC => {
            let hdc = wparam as HDC;
            let control = lparam as HWND;
            SetTextColor(
                hdc,
                if control == HWND_TITLE || control == HWND_STATUS {
                    COLOR_TEXT
                } else {
                    COLOR_MUTED
                },
            );
            SetBkMode(hdc, TRANSPARENT as i32);
            if control == HWND_STATUS {
                HBRUSH_CARD as LRESULT
            } else {
                HBRUSH_BG as LRESULT
            }
        }

        WM_CTLCOLORBTN => {
            let hdc = wparam as HDC;
            SetTextColor(hdc, COLOR_TEXT);
            SetBkColor(hdc, COLOR_BG);
            HBRUSH_BG as LRESULT
        }

        WM_COMMAND => {
            let id = loword(wparam as u32) as isize;
            match id {
                ID_CHK_USERDATA => {
                    DELETE_USER_DATA = !DELETE_USER_DATA;
                    InvalidateRect(HWND_CHK, null(), 1);
                }
                ID_BTN_CANCEL => {
                    PostMessageW(hwnd, WM_CLOSE, 0, 0);
                }
                ID_BTN_CLOSE => {
                    if SCREEN == Screen::Complete {
                        finish_uninstall_or_report();
                    } else {
                        DestroyWindow(hwnd);
                    }
                }
                ID_BTN_UNINSTALL => {
                    let delete_data = DELETE_USER_DATA;

                    // Update UI state to "in progress"
                    SCREEN = Screen::Working;
                    ShowWindow(HWND_SUBTITLE, SW_HIDE);
                    ShowWindow(HWND_CHK, SW_HIDE);
                    ShowWindow(HWND_BTN_UNINSTALL, SW_HIDE);
                    ShowWindow(HWND_BTN_CANCEL, SW_HIDE);

                    let w_inprogress = to_wide("Удаление ChillLauncher...");
                    SetWindowTextW(HWND_TITLE, w_inprogress.as_ptr());

                    let w_status_text = to_wide("Завершение процессов и очистка файлов...");
                    SetWindowTextW(HWND_STATUS, w_status_text.as_ptr());
                    ShowWindow(HWND_STATUS, SW_SHOW);
                    InvalidateRect(hwnd, null(), 1);
                    UpdateWindow(hwnd);

                    // Perform uninstallation
                    let result = perform_actual_uninstall(delete_data);

                    match result {
                        Ok(_) => show_completed_screen(delete_data),
                        Err(err) => show_error_screen("Ошибка удаления", &err),
                    }
                }
                _ => {}
            }
            0
        }

        WM_CLOSE => {
            if SCREEN == Screen::Complete {
                finish_uninstall_or_report();
            } else {
                DestroyWindow(hwnd);
            }
            0
        }

        WM_DESTROY => {
            if HBRUSH_BG != 0 {
                DeleteObject(HBRUSH_BG);
            }
            if HBRUSH_CARD != 0 {
                DeleteObject(HBRUSH_CARD);
            }
            if HFONT_TITLE != 0 {
                DeleteObject(HFONT_TITLE);
            }
            if HFONT_NORMAL != 0 {
                DeleteObject(HFONT_NORMAL);
            }
            if HFONT_DETAIL != 0 {
                DeleteObject(HFONT_DETAIL);
            }
            PostQuitMessage(0);
            0
        }

        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn loword(l: u32) -> u16 {
    (l & 0xffff) as u16
}

fn main() {
    let args: Vec<String> = env::args().collect();

    // Check for helper cleanup mode
    if args.len() >= 3 && args[1] == "--cleanup" {
        run_cleanup_helper(&args);
        return;
    }

    // Silent uninstall support
    if args.iter().any(|a| a == "--silent" || a == "/S") {
        if perform_actual_uninstall(false).is_ok() && schedule_self_delete().is_ok() {
            std::process::exit(0);
        }
        std::process::exit(1);
    }

    unsafe {
        let h_inst = GetModuleHandleW(null());
        let icon_res = LoadIconW(h_inst, 1 as _);
        let app_icon = if icon_res != 0 {
            icon_res
        } else {
            LoadIconW(0, IDI_APPLICATION)
        };
        APP_ICON = app_icon;

        let class_name = to_wide("ChillLauncherUninstallerClass");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(window_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: h_inst,
            hIcon: app_icon,
            hCursor: LoadCursorW(0, IDC_ARROW),
            hbrBackground: CreateSolidBrush(COLOR_BG),
            lpszMenuName: null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: app_icon,
        };

        RegisterClassExW(&wc);

        let window_title = to_wide("ChillLauncher — Удаление");
        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            window_title.as_ptr(),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            704,
            414,
            0,
            0,
            h_inst,
            null(),
        );

        if hwnd == 0 {
            return;
        }

        let dark_mode: BOOL = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            20,
            (&dark_mode as *const BOOL).cast(),
            std::mem::size_of::<BOOL>() as u32,
        );
        let border_color = COLOR_CARD_BORDER;
        let _ = DwmSetWindowAttribute(
            hwnd,
            34,
            (&border_color as *const COLORREF).cast(),
            std::mem::size_of::<COLORREF>() as u32,
        );
        let caption_color = COLOR_BG;
        let _ = DwmSetWindowAttribute(
            hwnd,
            35,
            (&caption_color as *const COLORREF).cast(),
            std::mem::size_of::<COLORREF>() as u32,
        );
        let caption_text_color = COLOR_TEXT;
        let _ = DwmSetWindowAttribute(
            hwnd,
            36,
            (&caption_text_color as *const COLORREF).cast(),
            std::mem::size_of::<COLORREF>() as u32,
        );
        let corner_preference: u32 = 2;
        let _ = DwmSetWindowAttribute(
            hwnd,
            33,
            (&corner_preference as *const u32).cast(),
            std::mem::size_of::<u32>() as u32,
        );

        SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, app_icon as isize);
        SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, app_icon as isize);

        // Center window on screen
        let screen_w = GetSystemMetrics(SM_CXSCREEN);
        let screen_h = GetSystemMetrics(SM_CYSCREEN);
        let x = (screen_w - 704) / 2;
        let y = (screen_h - 414) / 2;
        SetWindowPos(hwnd, 0, x, y, 704, 414, SWP_NOZORDER | SWP_SHOWWINDOW);

        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, 0, 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
