//! Filesystem operations shared by setup and removal. Never follow a junction
//! or symlink into another directory while clearing an explicitly chosen root.
use std::fs;
use std::path::{Component, Path, PathBuf};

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

pub fn same_path(a: &Path, b: &Path) -> bool {
    a.to_string_lossy()
        .eq_ignore_ascii_case(&b.to_string_lossy())
}

pub fn checked_directory(path: &Path) -> Result<PathBuf, String> {
    if !path.is_absolute()
        || path.file_name().is_none()
        || path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
        || path.to_string_lossy().starts_with(r"\\")
        || path.to_string_lossy().starts_with("//")
    {
        return Err("Выбери отдельную локальную папку, а не корень диска или сетевой путь.".into());
    }
    for name in [
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "WINDIR",
        "PROGRAMFILES",
        "PROGRAMFILES(X86)",
        "PROGRAMDATA",
    ] {
        if let Some(value) = std::env::var_os(name) {
            let protected = PathBuf::from(value);
            if same_path(path, &protected) || (name == "WINDIR" && path.starts_with(&protected)) {
                return Err("Нельзя очищать системную или общую папку пользователя.".into());
            }
        }
    }
    for ancestor in path.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(meta) if is_link(&meta) || !meta.is_dir() => {
                return Err(format!(
                    "Папка содержит ссылку или точку подключения: {}",
                    ancestor.display()
                ))
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("Не удалось проверить {}: {e}", ancestor.display())),
        }
    }
    Ok(path.to_path_buf())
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
        for child in fs::read_dir(path).map_err(|e| format!("{}: {e}", path.display()))? {
            remove_entry(&child.map_err(|e| e.to_string())?.path())?;
        }
        fs::remove_dir(path)
    } else {
        if meta.permissions().readonly() {
            let mut permissions = meta.permissions();
            permissions.set_readonly(false);
            fs::set_permissions(path, permissions).map_err(|e| e.to_string())?;
        }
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
    let root = checked_directory(path)?;
    if !root.exists() {
        return Ok(());
    }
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
    clear_directory(path, None)?;
    if path.exists() {
        fs::remove_dir(path).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(())
}

pub fn directory_size(path: &Path) -> Result<u64, String> {
    if !path.exists() {
        return Ok(0);
    }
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
        let root = std::env::temp_dir().join(format!(
            "chill-clean-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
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
        let status = std::process::Command::new("cmd")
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
