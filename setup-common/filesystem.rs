//! Filesystem operations shared by setup and removal. Never follow a junction
//! or symlink into another directory while clearing an explicitly chosen root.
use std::fs;
use std::path::{Path, PathBuf};
use super::path_lock;
use std::ffi::OsString;
use std::os::windows::ffi::{OsStringExt, OsStrExt};
use windows_sys::Win32::{
    Storage::FileSystem::{GetFinalPathNameByHandleW, GetLongPathNameW},
    System::Com::CoTaskMemFree,
    UI::Shell::*,
};

fn known_folder(id:windows_sys::core::GUID) -> Option<PathBuf> {
    let mut name=std::ptr::null_mut();
    unsafe {
        // SHGetKnownFolderPath returns a NUL-terminated task-allocated string.
        let result=SHGetKnownFolderPath(&id, KF_FLAG_DONT_VERIFY as u32, std::ptr::null_mut(), &mut name);
        if name.is_null(){return None;}
        let path=if result==0 {
            let mut n=0;
            while *name.add(n)!=0 {n+=1;}
            Some(PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(name,n))))
        } else {None};
        CoTaskMemFree(name.cast());
        path
    }
}
pub fn program_files() -> Vec<PathBuf>{
    [FOLDERID_ProgramFiles,FOLDERID_ProgramFilesX86].into_iter().filter_map(known_folder).collect()
}

// Resolve 8.3 aliases and SUBST drives on the existing prefix, even when setup
// has yet to create one or more trailing components.
fn long_path(path:&Path) -> Result<PathBuf,String> {
    use std::os::windows::io::AsRawHandle;
    let mut tail=Vec::new();
    for ancestor in path.ancestors() {
        match path_lock::pin_dir(ancestor) {
            Ok(handle) => {
                let mut dest=vec![0u16;32768];
                // VOLUME_NAME_DOS (0) | FILE_NAME_NORMALIZED (0)
                let n=unsafe {GetFinalPathNameByHandleW(handle.as_raw_handle(),dest.as_mut_ptr(),dest.len() as u32,0)} as usize;
                if n>0 && n<dest.len() {
                    let resolved=OsString::from_wide(&dest[..n]).to_string_lossy().into_owned();
                    let normalized=if let Some(rest)=resolved.strip_prefix(r"\\?\") {
                        if rest.starts_with(r"UNC\") {
                            return Err("Сетевые пути не поддерживаются.".into());
                        }
                        PathBuf::from(rest)
                    } else {
                        PathBuf::from(resolved)
                    };
                    let mut result=normalized;
                    for child in tail.into_iter().rev() {result.push(child);}
                    return Ok(result);
                }
                let src:Vec<u16>=ancestor.as_os_str().encode_wide().chain(Some(0)).collect();
                let n=unsafe {GetLongPathNameW(src.as_ptr(),dest.as_mut_ptr(),dest.len() as u32)} as usize;
                if n>0 && n<dest.len() {
                    let mut result=PathBuf::from(OsString::from_wide(&dest[..n]));
                    for child in tail.into_iter().rev() {result.push(child);}
                    return Ok(result);
                }
                return Err(format!("{}: {}",path.display(),std::io::Error::last_os_error()));
            }
            Err(err) if err.kind()==std::io::ErrorKind::NotFound => {
                tail.push(ancestor.file_name().ok_or("Недоступный путь")?);
            }
            Err(err) => return Err(format!("{}: {err}",path.display())),
        }
    }
    Err("Не удалось проверить путь".into())
}


fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

fn normalized_components(path:&Path) -> Vec<String> {
    path.components().filter_map(|c| match c {
        std::path::Component::CurDir => None,
        _ => Some(c.as_os_str().to_string_lossy().to_lowercase().replace('/',r"\")),
    }).collect()
}
pub fn same_path(a:&Path,b:&Path) -> bool {
    normalized_components(a)==normalized_components(b)
}
pub fn within(path:&Path,root:&Path) -> bool {
    let p=normalized_components(path);
    let r=normalized_components(root);
    !r.is_empty() && p.len()>=r.len() && p[..r.len()]==r[..]
}

pub fn checked_directory(path: &Path) -> Result<PathBuf, String> {
    if path.file_name().is_none() {
        return Err("Выбери отдельную локальную папку.".into());
    }
    let _locks=path_lock::pin_chain(path,true)?;
    let path=long_path(path)?;
    let windows=super::windows_support::windows_dir()?;
    let mut protected=program_files();
    protected.push(windows.clone());
    protected.extend([
        FOLDERID_ProgramData,FOLDERID_UsersFiles,FOLDERID_Profile,FOLDERID_Public,
        FOLDERID_LocalAppData,FOLDERID_RoamingAppData,FOLDERID_Desktop,
        FOLDERID_Documents,FOLDERID_Downloads,FOLDERID_Music,FOLDERID_Pictures,
        FOLDERID_Videos,FOLDERID_UserProfiles,
    ].into_iter().filter_map(known_folder));
    if within(&path,&windows) || protected.iter().any(|root|within(root,&path)) {
        return Err("Нельзя очищать системную или общую папку пользователя.".into());
    }
    Ok(path)
}

fn remove_entry(path: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    // Directory junctions are removed as links, with no traversal of their target.
    if is_link(&meta) {
        #[cfg(windows)]
        let directory_link = {
            use std::os::windows::fs::MetadataExt;
            meta.file_attributes() & 0x10 != 0
        };
        #[cfg(not(windows))]
        let directory_link = meta.is_dir();
        let result = if directory_link {
            fs::remove_dir(path)
        } else {
            fs::remove_file(path)
        };
        return result.map_err(|e| format!("Не удалось удалить ссылку {}: {e}", path.display()));
    }
    if meta.is_dir() {
        let guard=path_lock::pin_dir(path).map_err(|e|e.to_string())?;
        for child in fs::read_dir(path).map_err(|e| format!("{}: {e}", path.display()))? {
            remove_entry(&child.map_err(|e| e.to_string())?.path())?;
        }
        drop(guard);
        fs::remove_dir(path)
    } else {
        // Never follow a swapped link or change permissions of another hard link.
        // On systems without POSIX delete semantics, a read-only file can require
        // manual intervention.

        fs::remove_file(path)
    }
    .map_err(|e| {
        format!(
            "Не удалось удалить {}: {e}. Закрой игру и приложения, использующие эту папку.",
            path.display()
        )
    })
}

pub fn clear_directory(path: &Path, keep: Option<&Path>) -> Result<(), String> {
    let _pins=path_lock::pin_chain(path,true)?;
    let root = checked_directory(path)?;
    if !root.try_exists().map_err(|e|e.to_string())? {
        return Ok(());
    }
    let _root=path_lock::pin_dir(&root).map_err(|e|e.to_string())?;
    for entry in fs::read_dir(&root).map_err(|e| e.to_string())? {
        let child = entry.map_err(|e| e.to_string())?.path();
        if keep.is_some_and(|keep| same_path(&child, keep)) {
            continue;
        }
        remove_entry(&child)?;
    }
    Ok(())
}

pub fn remove_directory(path: &Path) -> Result<(), String> {
    let _parents=path_lock::pin_chain(path.parent().ok_or("Не найдена папка")?,true)?;
    let path=checked_directory(path)?;
    clear_directory(&path, None)?;
    if path.try_exists().map_err(|e|e.to_string())? {
        fs::remove_dir(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(())
}

pub fn directory_size(path: &Path) -> Result<u64, String> {
    if !path.exists() {
        return Ok(0);
    }
    let _guard=path_lock::pin_dir(path).map_err(|e|e.to_string())?;
    let mut total = 0u64;
    for entry in fs::read_dir(path).map_err(|e| e.to_string())? {
        let path = entry.map_err(|e| e.to_string())?.path();
        let meta = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
        if is_link(&meta) {
            continue;
        }
        total = total.saturating_add(if meta.is_dir() {
            directory_size(&path)?
        } else {
            meta.len()
        });
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn root() -> PathBuf {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "chill-clean-test-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        root
    }
    #[test]
    fn rejects_ambiguous_roots() {
        assert!(checked_directory(Path::new("relative/ChillLauncher")).is_err());
        let root = root();
        assert!(checked_directory(&root.join("..").join("elsewhere")).is_err());
        fs::remove_dir(root).unwrap();
    }
    #[cfg(windows)]
    #[test]
    fn trailing_and_duplicate_separators_match_protected_roots() {
        assert!(same_path(Path::new(r"C:\Windows\"), Path::new(r"c:/windows")));
        assert!(within(Path::new(r"C:\Windows\\System32\"), Path::new(r"C:\Windows")));
        assert!(checked_directory(Path::new(r"C:\Windows\")).is_err());
        assert!(checked_directory(Path::new(r"C:\Program Files\\")).is_err());
    }
    #[test]
    fn removes_nested_data_and_keeps_self() {
        let root = root();
        fs::create_dir_all(root.join("profiles/test/versions")).unwrap();
        fs::write(root.join("profiles/test/versions/game.jar"), b"game").unwrap();
        let keep = root.join("Uninstall.exe");
        fs::write(&keep, b"self").unwrap();
        assert_eq!(directory_size(&root).unwrap(), 8);
        clear_directory(&root, Some(&keep)).unwrap();
        assert_eq!(directory_size(&root).unwrap(), 4);
        assert!(keep.exists());
        remove_directory(&root).unwrap();
    }
    #[cfg(windows)]
    #[test]
    fn junction_target_is_preserved() {
        use std::os::windows::process::CommandExt;
        let outside = root();
        let root = root();
        fs::write(outside.join("keep.txt"), b"keep").unwrap();
        let junction = root.join("linked-data");
        let status = std::process::Command::new(crate::windows_support::system_dir().unwrap().join("cmd.exe"))
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(&outside)
            .creation_flags(0x08000000)
            .output()
            .unwrap();
        assert!(status.status.success());
        assert!(checked_directory(&junction).is_err());
        remove_directory(&root).unwrap();
        assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"keep");
        remove_directory(&outside).unwrap();
    }
}
