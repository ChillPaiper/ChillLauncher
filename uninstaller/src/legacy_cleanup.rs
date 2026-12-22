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
        if snapshot == INVALID_HANDLE_VALUE {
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
                    if !h_proc.is_null() {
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

fn schedule_self_delete() -> Result<(), String> {
    let current_exe = env::current_exe()
        .map_err(|error| format!("Не удалось определить путь деинсталлятора: {error}"))?;
    let install_dir = current_exe
        .parent()
        .ok_or_else(|| "Не удалось определить папку деинсталлятора".to_string())?
        .to_path_buf();

    let _locked_parents=path_lock::pin_chain(&install_dir,false)?;
    let temp=windows_support::PrivateDir::new(&env::temp_dir(),false)?;
    let temp_cleanup_exe = temp.path().join("chill_cleanup.exe");
    let mut source=path_lock::locked_read(&current_exe)?;
    let mut dest=windows_support::create_new(&temp_cleanup_exe)?;
    io::copy(&mut source,&mut dest).map_err(|e|e.to_string())?;
    dest.flush().and_then(|_|dest.sync_all()).map_err(|e|e.to_string())?;
    drop(dest);
    let mut locked=path_lock::locked_read(&temp_cleanup_exe)?;
    // Verify that the sealed file is exactly our running image.
    use std::io::{Read,Seek};
    source.rewind().map_err(|e|e.to_string())?;
    let mut original=[0u8;65536];
    let mut copy=[0u8;65536];
    loop {
        let n=source.read(&mut original).map_err(|e|e.to_string())?;
        if n==0 {break;}
        locked.read_exact(&mut copy[..n]).map_err(|e|e.to_string())?;
        if original[..n]!=copy[..n] {return Err("Изменился файл завершения удаления".into());}
    }
    if locked.read(&mut copy[..1]).map_err(|e|e.to_string())?!=0 {return Err("Неверный размер файла очистки".into());}

    let pid = unsafe { GetCurrentProcessId() }.to_string();
    let current_exe_arg = current_exe.to_string_lossy().into_owned();
    let install_dir_arg = install_dir.to_string_lossy().into_owned();
    let mut cmd = Command::new(&temp_cleanup_exe);
    cmd.current_dir(windows_support::system_dir()?).args([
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
        return Err(format!("Не удалось запустить завершающую очистку: {error}"));
    }

    temp.keep();
    Ok(())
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
    let Ok(_parents)=path_lock::pin_chain(&install_dir,false) else {return;};
    if filesystem::checked_directory(&install_dir).is_err() || !uninstall_exe.is_absolute()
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
        if !h_parent.is_null() {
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

    drop(_parents);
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

    // Only schedule our own cleanup copy, never the main executable.
    let Ok(current_exe)=env::current_exe() else {return;};
    let Some(parent)=current_exe.parent() else {return;};
    if current_exe.file_name().is_none_or(|n|n!="chill_cleanup.exe") ||
        !parent.file_name().is_some_and(|n|n.to_string_lossy().starts_with("chill-")) {return;}
    unsafe {
        for p in [current_exe.as_path(),parent] {
            let wide = to_wide(&p.to_string_lossy());
            let _ = MoveFileExW(wide.as_ptr(), null(), MOVEFILE_DELAY_UNTIL_REBOOT);
        }
    }
}
