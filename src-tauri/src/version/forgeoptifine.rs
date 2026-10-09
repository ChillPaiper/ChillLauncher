//! A pinned Forge + OptiFine profile. The managed mod is activated only for
//! this loader and removed before the ordinary per-version mod synchronization.
use crate::download::downloader::{Downloader, VersionInstallGuard};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    path::{Path, PathBuf},
};

pub(crate) const MANAGED_MOD: &str = "ChillLauncher-OptiFine.jar";
const MARKER: &str = ".chilllauncher-optifine.json";

fn digest(path: &Path) -> Result<String, String> {
    let metadata = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() > 64 * 1024 * 1024
    {
        return Err("Некорректный файл OptiFine".into());
    }
    let mut reader = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = reader.read(&mut buffer).map_err(|e| e.to_string())?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    Ok(hex::encode(hasher.finalize()))
}

pub(crate) fn source_for_profile(root: &Path, profile: &Value) -> Result<PathBuf, String> {
    let data = &profile["_forgeoptifine"];
    let relative = data["path"]
        .as_str()
        .ok_or("В профиле нет файла OptiFine")?;
    let expected = data["sha256"]
        .as_str()
        .ok_or("В профиле нет контрольной суммы OptiFine")?;
    if !relative.starts_with("optifine/forge-mod/")
        || !relative.ends_with(".jar")
        || !Downloader::is_safe_library_path_pub(relative)
        || expected.len() != 64
        || !expected.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err("Некорректный профиль ForgeOptiFine".into());
    }
    let components: Vec<_> = relative.split('/').collect();
    let mut directories = vec!["libraries"];
    directories.extend_from_slice(&components[..components.len() - 1]);
    let folder = crate::path_safety::child_directory(root, &directories, false)
        .map_err(|e| e.to_string())?;
    let source = folder.join(components[components.len() - 1]);
    if digest(&source)? != expected.to_ascii_lowercase() {
        return Err("Файл ForgeOptiFine повреждён. Переустанови эту сборку".into());
    }
    Ok(source)
}

/// Never remove an unmarked user file, or a file changed outside the launcher.
pub(crate) fn deactivate(root: &Path) -> Result<(), String> {
    let mods =
        crate::path_safety::child_directory(root, &["mods"], true).map_err(|e| e.to_string())?;
    let target = mods.join(MANAGED_MOD);
    let marker = mods.join(MARKER);
    if !marker.exists() {
        if target.exists() {
            return Err(format!(
                "Переименуй свой файл mods/{MANAGED_MOD}: это имя используется лаунчером"
            ));
        }
        return Ok(());
    }
    let metadata = std::fs::symlink_metadata(&marker).map_err(|e| e.to_string())?;
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() > 4096 {
        return Err("Некорректная отметка активного OptiFine".into());
    }
    let record: Value = serde_json::from_slice(&std::fs::read(&marker).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    if target.exists() {
        if record["sha256"].as_str() != Some(digest(&target)?.as_str()) {
            return Err(
                "Файл ChillLauncher-OptiFine.jar изменён вручную. Перемести его из папки mods"
                    .into(),
            );
        }
        std::fs::remove_file(target).map_err(|e| e.to_string())?;
    }
    std::fs::remove_file(marker).map_err(|e| e.to_string())
}

pub(crate) fn activate(root: &Path, profile: &Value) -> Result<(), String> {
    let source = source_for_profile(root, profile)?;
    let mods =
        crate::path_safety::child_directory(root, &["mods"], true).map_err(|e| e.to_string())?;
    for entry in std::fs::read_dir(&mods).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if name.starts_with("optifine") && name.ends_with(".jar") {
            return Err(
                "В папке mods уже есть свой OptiFine. Перемести его перед запуском ForgeOptiFine"
                    .into(),
            );
        }
    }
    let target = mods.join(MANAGED_MOD);
    if target.exists() {
        return Err("Управляемый файл OptiFine уже существует".into());
    }
    let record = json!({"sha256": digest(&source)?});
    // Write ownership before copying, so interruption is recoverable next launch.
    Downloader::write_atomic(
        &mods.join(MARKER),
        &serde_json::to_vec(&record).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    Downloader::write_atomic(&target, &std::fs::read(&source).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn install_forge_optifine(
    app: tauri::AppHandle,
    game_dir: String,
    version_id: String,
    version_url: String,
) -> Result<(), String> {
    super::installed::validate_version_id(&version_id)?;
    let root = crate::path_safety::game_directory(&game_dir, true).map_err(|e| e.to_string())?;
    let game_dir = root.to_str().ok_or("Invalid game directory")?;
    let catalog = super::transport::fetch_loader_availability(version_id.clone()).await?;
    let selection = &catalog["loaders"]["forgeoptifine"];
    let forge = selection["forge"]
        .as_str()
        .ok_or("Для этой версии пока нет совместимой сборки ForgeOptiFine")?;
    let filename = selection["filename"]
        .as_str()
        .ok_or("В каталоге нет файла OptiFine")?;
    super::validate_version_component(forge, "Forge version", 128).map_err(|e| e.to_string())?;
    Downloader::download_version(
        app.clone(),
        &version_id,
        &version_url,
        game_dir,
        None,
        Some(forge),
        None,
    )
    .await
    .map_err(|e| e.to_string())?;
    let _guard = VersionInstallGuard::acquire(game_dir, &version_id).map_err(|e| e.to_string())?;
    let versions = crate::path_safety::child_directory(&root, &["versions", &version_id], false)
        .map_err(|e| e.to_string())?;
    let downloaded =
        super::optifine::download_installer(&versions, &version_id, Some(filename)).await?;
    super::optifine::inspect_installer(&downloaded.path, &version_id)?;
    let optifine_version = super::optifine::optifine_name(&downloaded.path, &version_id)?;
    let directory = crate::path_safety::child_directory(
        &root,
        &["libraries", "optifine", "forge-mod", &optifine_version],
        true,
    )
    .map_err(|e| e.to_string())?;
    let target = directory.join("optifine.jar");
    Downloader::write_atomic(
        &target,
        &std::fs::read(&downloaded.path).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    let mut profile: Value = serde_json::from_slice(
        &std::fs::read(versions.join("forge.json")).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    if profile["_forge_version"].as_str() != Some(forge) {
        return Err("Установлена другая сборка Forge".into());
    }
    profile["_forgeoptifine"] = json!({"forge": forge, "optifine": filename, "path":format!("optifine/forge-mod/{optifine_version}/optifine.jar"), "sha256": digest(&target)?});
    Downloader::write_atomic(
        &versions.join("forgeoptifine.json"),
        &serde_json::to_vec_pretty(&profile).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn managed_mod_is_removed_without_touching_user_mods() {
        let root =
            std::env::temp_dir().join(format!("chill-forgeoptifine-{}", uuid::Uuid::new_v4()));
        let source_dir = root.join("libraries/optifine/forge-mod/1.21.1_HD_U_J1");
        std::fs::create_dir_all(&source_dir).unwrap();
        let source = source_dir.join("optifine.jar");
        std::fs::write(&source, b"test optifine").unwrap();
        let profile = json!({"_forgeoptifine":{"path":"optifine/forge-mod/1.21.1_HD_U_J1/optifine.jar","sha256":digest(&source).unwrap()}});
        deactivate(&root).unwrap();
        std::fs::write(root.join("mods/UserMod.jar"), b"user").unwrap();
        activate(&root, &profile).unwrap();
        assert!(root.join("mods").join(MANAGED_MOD).exists());
        deactivate(&root).unwrap();
        assert!(!root.join("mods").join(MANAGED_MOD).exists());
        assert_eq!(
            std::fs::read(root.join("mods/UserMod.jar")).unwrap(),
            b"user"
        );
        // A manually changed file is preserved, even with our ownership marker.
        activate(&root, &profile).unwrap();
        std::fs::write(root.join("mods").join(MANAGED_MOD), b"manual").unwrap();
        assert!(deactivate(&root).is_err());
        assert_eq!(
            std::fs::read(root.join("mods").join(MANAGED_MOD)).unwrap(),
            b"manual"
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}
