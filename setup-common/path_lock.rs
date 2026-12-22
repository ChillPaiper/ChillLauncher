//! Prevent path substitution while performing operations by name on Windows.
use std::{
    fs::File,
    io,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, Prefix},
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, GetDriveTypeW,
};

pub fn local_path(path: &Path) -> bool {
    let Some(Component::Prefix(prefix)) = path.components().next() else { return false };
    let Prefix::Disk(letter) = prefix.kind() else { return false };
    if !path.is_absolute() || !letter.is_ascii_alphabetic() ||
        path.components().any(|c| match c {
            Component::ParentDir | Component::CurDir => true,
            Component::Normal(n) => {
                let s = n.to_string_lossy();
                s.contains([':', '\0']) || s.ends_with([' ', '.'])
            }
            _ => false,
        }) {
        return false;
    }
    let drive = [letter as u16, b':' as u16, b'\\' as u16, 0];
    // Removable, fixed and RAM disks. Reject mapped network drives as well as UNC.
    matches!(unsafe { GetDriveTypeW(drive.as_ptr()) }, 2 | 3 | 6)
}

pub fn pin_dir(path: &Path) -> io::Result<File> {
    let file = File::options()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::other("Путь содержит ссылку или точку подключения"));
    }
    Ok(file)
}

pub fn pin_chain(path: &Path, allow_missing: bool) -> Result<Vec<File>, String> {
    if !local_path(path) {
        return Err("Нужна абсолютная локальная папка Windows".into());
    }
    let mut handles = Vec::new();
    for dir in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        match pin_dir(dir) {
            Ok(f) => handles.push(f),
            Err(e) if allow_missing && e.kind() == io::ErrorKind::NotFound => break,
            Err(e) => return Err(format!("{}: {e}",dir.display())),
        }
    }
    Ok(handles)
}

pub fn locked_read(path:&Path) -> Result<File, String> {
    if !local_path(path) { return Err("Нужен локальный файл Windows".into()); }
    let file = File::options().read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path).map_err(|e| e.to_string())?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err("Установщик должен быть обычным файлом".into());
    }
    Ok(file)
}
