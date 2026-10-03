use std::path::{Component, Path, PathBuf};

use crate::error::LauncherError;

#[cfg(windows)]
fn ordinary_windows_path(path: PathBuf) -> Result<PathBuf, LauncherError> {
    let raw = path.to_string_lossy();
    if raw.starts_with(r"\\?\UNC\") || raw.starts_with(r"\\.\") {
        return Err(LauncherError::Storage(
            "Сетевые и служебные пути нельзя использовать как папку игры".to_string(),
        ));
    }

    // canonicalize() returns drive paths in the `\\?\C:\...` form on Windows.
    // That form rejects forward slashes, while older launcher code and some Java
    // installers append Minecraft paths with `/`, which results in OS error 123.
    // A normal drive path accepts both separators and is portable across the
    // Windows versions supported by the launcher.
    if let Some(stripped) = raw.strip_prefix(r"\\?\") {
        return Ok(PathBuf::from(stripped));
    }
    Ok(path)
}

#[cfg(not(windows))]
fn ordinary_windows_path(path: PathBuf) -> Result<PathBuf, LauncherError> {
    Ok(path)
}

fn validate_path_text(input: &str) -> Result<(), LauncherError> {
    if input.is_empty()
        || input.trim() != input
        || input.len() > 32_767
        || input.chars().any(char::is_control)
        || input.starts_with(r"\\")
        || input.starts_with("//")
    {
        return Err(LauncherError::Storage(
            "Путь к папке игры указан неверно".to_string(),
        ));
    }

    #[cfg(windows)]
    {
        if input
            .chars()
            .any(|character| matches!(character, '<' | '>' | '"' | '|' | '?' | '*'))
            || input
                .char_indices()
                .any(|(index, character)| character == ':' && index != 1)
        {
            return Err(LauncherError::Storage(
                "Путь к папке игры содержит недопустимые символы".to_string(),
            ));
        }

        for component in input.split(['\\', '/']) {
            if component.is_empty() || component.ends_with(':') {
                continue;
            }
            if component.ends_with([' ', '.']) {
                return Err(LauncherError::Storage(
                    "Имя папки не должно заканчиваться пробелом или точкой".to_string(),
                ));
            }
            let device_name = component
                .split('.')
                .next()
                .unwrap_or_default()
                .to_ascii_uppercase();
            let is_reserved = matches!(device_name.as_str(), "CON" | "PRN" | "AUX" | "NUL")
                || device_name
                    .strip_prefix("COM")
                    .or_else(|| device_name.strip_prefix("LPT"))
                    .is_some_and(|number| {
                        number.len() == 1 && matches!(number.as_bytes()[0], b'1'..=b'9')
                    });
            if is_reserved {
                return Err(LauncherError::Storage(format!(
                    "Имя папки «{component}» зарезервировано Windows"
                )));
            }
        }
    }

    Ok(())
}

pub(crate) fn game_directory(input: &str, create: bool) -> Result<PathBuf, LauncherError> {
    validate_path_text(input)?;

    let path = Path::new(input);
    if !path.is_absolute()
        || path
            .components()
            .any(|component| matches!(component, Component::ParentDir))
        || path.file_name().is_none()
    {
        return Err(LauncherError::Storage(
            "Папка игры должна быть абсолютным путём, не корнем диска и не содержать '..'"
                .to_string(),
        ));
    }

    if create {
        std::fs::create_dir_all(path).map_err(|error| {
            LauncherError::Storage(format!(
                "Не удалось создать папку игры «{}»: {error}",
                path.display()
            ))
        })?;
    }
    let metadata = std::fs::symlink_metadata(path).map_err(|error| {
        LauncherError::Storage(format!("Failed to inspect game directory: {error}"))
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(LauncherError::Storage(
            "Game directory is not a regular directory".to_string(),
        ));
    }

    let canonical = path.canonicalize().map_err(|error| {
        LauncherError::Storage(format!("Failed to resolve game directory: {error}"))
    })?;
    let canonical = ordinary_windows_path(canonical)?;
    if !canonical.is_absolute() || canonical.file_name().is_none() {
        return Err(LauncherError::Storage(
            "Resolved game directory is unsafe".to_string(),
        ));
    }
    Ok(canonical)
}

pub(crate) fn child_directory(
    base: &Path,
    components: &[&str],
    create: bool,
) -> Result<PathBuf, LauncherError> {
    let mut current = base.to_path_buf();
    for component in components {
        let mut path_components = Path::new(component).components();
        let is_single_normal = matches!(path_components.next(), Some(Component::Normal(_)))
            && path_components.next().is_none();
        if component.is_empty() || component.chars().any(char::is_control) || !is_single_normal {
            return Err(LauncherError::Storage(
                "Child directory component is invalid".to_string(),
            ));
        }
        current.push(component);
        match std::fs::symlink_metadata(&current) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() || !metadata.file_type().is_dir() {
                    return Err(LauncherError::Storage(format!(
                        "Directory is not a regular directory: {}",
                        current.display()
                    )));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && create => {
                std::fs::create_dir(&current)?;
            }
            Err(error) => {
                return Err(LauncherError::Storage(format!(
                    "Failed to inspect directory {}: {}",
                    current.display(),
                    error
                )));
            }
        }
    }
    Ok(current)
}

#[cfg(test)]
mod tests {
    use super::{game_directory, validate_path_text};

    #[test]
    fn rejects_relative_parent_and_root_paths() {
        assert!(game_directory("relative", false).is_err());
        assert!(game_directory("C:\\", false).is_err());
        assert!(game_directory("C:\\games\\..\\other", false).is_err());
        assert!(game_directory(r"\\server\share\game", false).is_err());
    }

    #[test]
    fn accepts_unicode_paths() {
        assert!(validate_path_text(r"D:\\Игры\\Minecraft").is_ok());
    }

    #[cfg(windows)]
    #[test]
    fn rejects_windows_names_that_produce_error_123() {
        assert!(validate_path_text(r"D:\\Games\\bad?name").is_err());
        assert!(validate_path_text(r"D:\\Games\\CON").is_err());
        assert!(validate_path_text(r"D:\\Games\\trailing.").is_err());
    }

    #[cfg(windows)]
    #[test]
    fn returns_a_normal_drive_path_after_canonicalization() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!("chilllauncher-path-test-{unique}"));
        let input = directory.to_string_lossy().into_owned();
        let normalized = game_directory(&input, true).unwrap();
        assert!(!normalized.to_string_lossy().starts_with(r"\\?\"));
        std::fs::remove_dir_all(directory).unwrap();
    }
}
