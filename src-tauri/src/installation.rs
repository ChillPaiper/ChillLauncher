//! Remember chosen game roots outside WebView storage, so full uninstall can
//! show and remove them after the launcher has been closed.
use std::path::Path;

pub fn remember_game_directory(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        use winreg::{enums::HKEY_CURRENT_USER, RegKey};
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let (key, _) = hkcu
            .create_subkey(r"Software\ChillLauncher\Data")
            .map_err(|e| e.to_string())?;
        let mut paths: Vec<String> = key.get_value("GameDirectories").unwrap_or_default();
        let path = path.to_string_lossy().into_owned();
        if !paths.iter().any(|saved| saved.eq_ignore_ascii_case(&path)) {
            paths.push(path);
            key.set_value("GameDirectories", &paths)
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}
