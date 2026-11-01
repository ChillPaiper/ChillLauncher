//! Builds: named sets of a Minecraft version, a loader and the player's own mods.
//! The list lives in `builds.json`; each build's mods live in the game folder under
//! `version_mods/build-<id>` and are swapped in at launch by the per-version mod isolation.

use crate::storage::accounts::app_data_dir;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;

const MAX_BUILDS: usize = 100;
const MAX_NAME_CHARS: usize = 48;
const MAX_FILE_BYTES: u64 = 512 * 1024;
// Builds hold mods, so only mod loaders (vanilla and plain OptiFine take no mods).
const LOADERS: [&str; 3] = ["fabric", "forge", "neoforge"];

static LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Build {
    pub id: String,
    pub name: String,
    pub version: String,
    pub loader: String,
    /// Unix seconds.
    pub created: u64,
}

#[derive(Debug, Deserialize)]
pub struct BuildInput {
    pub id: Option<String>,
    pub name: String,
    pub version: String,
    pub loader: String,
}

/// The folder name under `version_mods` that holds a build's mods.
pub fn mods_key(id: &str) -> Result<String, String> {
    validate_id(id)?;
    Ok(format!("build-{id}"))
}

fn validate_id(id: &str) -> Result<(), String> {
    if id.len() == 12 && id.bytes().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()) {
        Ok(())
    } else {
        Err("Invalid build id".into())
    }
}

fn clean_name(name: &str) -> Result<String, String> {
    let name: String = name.trim().split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        return Err("Назови сборку".into());
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(format!("Название длиннее {MAX_NAME_CHARS} символов"));
    }
    if name.chars().any(char::is_control) {
        return Err("Название содержит недопустимые символы".into());
    }
    Ok(name)
}

fn validate(input: &BuildInput) -> Result<(String, String, String), String> {
    let name = clean_name(&input.name)?;
    crate::version::installed::validate_version_id(&input.version)?;
    if !LOADERS.contains(&input.loader.as_str()) {
        return Err("Unknown loader".into());
    }
    Ok((name, input.version.clone(), input.loader.clone()))
}

fn builds_path() -> Result<PathBuf, String> {
    Ok(app_data_dir().map_err(|e| e.to_string())?.join("builds.json"))
}

fn read(path: &PathBuf) -> Vec<Build> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && meta.len() <= MAX_FILE_BYTES => std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Vec<Build>>(&bytes).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|b| validate_id(&b.id).is_ok())
            .collect(),
        _ => Vec::new(),
    }
}

fn write(path: &PathBuf, builds: &[Build]) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(builds).map_err(|e| e.to_string())?;
    crate::storage::skins::atomic_write_regular(path, &bytes)
}

fn upsert(builds: &mut Vec<Build>, input: BuildInput, created: u64) -> Result<Build, String> {
    let (name, version, loader) = validate(&input)?;
    if let Some(id) = input.id.as_deref() {
        validate_id(id)?;
        let build = builds
            .iter_mut()
            .find(|b| b.id == id)
            .ok_or("Сборка не найдена")?;
        build.name = name;
        build.version = version;
        build.loader = loader;
        return Ok(build.clone());
    }
    if builds.len() >= MAX_BUILDS {
        return Err(format!("Можно создать не больше {MAX_BUILDS} сборок"));
    }
    let id = uuid::Uuid::new_v4().simple().to_string()[..12].to_string();
    let build = Build { id, name, version, loader, created };
    builds.push(build.clone());
    Ok(build)
}

#[tauri::command]
pub fn list_builds() -> Result<Vec<Build>, String> {
    let _guard = LOCK.lock().map_err(|_| "Builds are busy".to_string())?;
    Ok(read(&builds_path()?))
}

/// Creates a build (no `id`) or renames / retargets an existing one.
#[tauri::command]
pub fn save_build(build: BuildInput) -> Result<Build, String> {
    let _guard = LOCK.lock().map_err(|_| "Builds are busy".to_string())?;
    let path = builds_path()?;
    let mut builds = read(&path);
    let created = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let saved = upsert(&mut builds, build, created)?;
    write(&path, &builds)?;
    Ok(saved)
}

/// Removes a build and its mods folder. While the build's mods are the active set in
/// `mods/`, the folder is left alone: the next launch of another version restores it there.
#[tauri::command]
pub fn delete_build(game_dir: String, id: String) -> Result<(), String> {
    let key = mods_key(&id)?;
    let _guard = LOCK.lock().map_err(|_| "Builds are busy".to_string())?;
    let path = builds_path()?;
    let mut builds = read(&path);
    builds.retain(|b| b.id != id);
    write(&path, &builds)?;

    let Ok(root) = crate::path_safety::game_directory(&game_dir, false) else {
        return Ok(());
    };
    let active = std::fs::read_to_string(root.join("mods").join(".active_version"))
        .map(|v| v.trim() == key)
        .unwrap_or(false);
    let folder = root.join("version_mods").join(&key);
    match std::fs::symlink_metadata(&folder) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() && !active => {
            std::fs::remove_dir_all(&folder)
                .map_err(|e| format!("Не удалось удалить папку сборки: {e}"))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(id: Option<&str>, name: &str) -> BuildInput {
        BuildInput {
            id: id.map(str::to_string),
            name: name.into(),
            version: "1.21.1".into(),
            loader: "fabric".into(),
        }
    }

    #[test]
    fn creates_and_renames() {
        let mut builds = Vec::new();
        let made = upsert(&mut builds, input(None, "  Выживание   с  друзьями "), 7).unwrap();
        assert_eq!(made.name, "Выживание с друзьями");
        assert_eq!(made.created, 7);
        assert!(validate_id(&made.id).is_ok());
        let renamed = upsert(&mut builds, input(Some(&made.id), "Хардкор"), 99).unwrap();
        assert_eq!(renamed.name, "Хардкор");
        assert_eq!(renamed.created, 7);
        assert_eq!(builds.len(), 1);
    }

    #[test]
    fn rejects_bad_input() {
        let mut builds = Vec::new();
        assert!(upsert(&mut builds, input(None, "   "), 0).is_err());
        assert!(upsert(&mut builds, input(None, &"x".repeat(49)), 0).is_err());
        assert!(upsert(&mut builds, input(Some("../../evil00"), "a"), 0).is_err());
        assert!(upsert(&mut builds, input(Some("0123456789ab"), "a"), 0).is_err());
        let mut bad = input(None, "a");
        bad.version = "../1.21".into();
        assert!(upsert(&mut builds, bad, 0).is_err());
        let mut bad = input(None, "a");
        bad.loader = "rift".into();
        assert!(upsert(&mut builds, bad, 0).is_err());
        for loader in ["vanilla", "optifine"] {
            let mut no_mods = input(None, "a");
            no_mods.loader = loader.into();
            assert!(upsert(&mut builds, no_mods, 0).is_err());
        }
    }

    #[test]
    fn mods_key_is_a_valid_version_folder() {
        let key = mods_key("0123456789ab").unwrap();
        assert!(crate::version::installed::validate_version_id(&key).is_ok());
        assert!(mods_key("0123456789AB").is_err());
        assert!(mods_key("build").is_err());
    }
}
