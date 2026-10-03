use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

use crate::download::downloader::Downloader;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct InstalledStatus {
    pub installed: bool,
    pub vanilla: bool,
    pub fabric: bool,
    pub forge: bool,
    pub neoforge: bool,
    pub optifine: bool,
    pub forgeoptifine: bool,
}

fn read_version_profile(path: &Path) -> Option<serde_json::Value> {
    let Ok(content) = std::fs::read_to_string(path) else {
        return None;
    };
    let Ok(profile) = serde_json::from_str::<serde_json::Value>(&content) else {
        return None;
    };
    profile["mainClass"]
        .as_str()
        .filter(|value| !value.is_empty())?;
    Some(profile)
}

pub(crate) fn profile_loader(profile: &serde_json::Value) -> Option<&'static str> {
    if profile["_forgeoptifine"].is_object() && profile.get("_forge_version").is_some() {
        return Some("forgeoptifine");
    }
    if profile["mainClass"].as_str() == Some("net.minecraft.launchwrapper.Launch")
        && profile.to_string().contains("optifine.OptiFineTweaker")
    {
        return Some("optifine");
    }
    if profile.get("_neoforge_version").is_some() {
        return Some("neoforge");
    }
    if profile.get("_forge_version").is_some() {
        return Some("forge");
    }

    let main_class = profile["mainClass"].as_str()?.to_ascii_lowercase();
    let arguments = profile
        .get("arguments")
        .map(|value| value.to_string().to_ascii_lowercase())
        .unwrap_or_default();

    if main_class.contains("fabric") || main_class.contains("knot") {
        return Some("fabric");
    }
    if main_class.contains("neoforge")
        || main_class.contains("net.neoforged")
        || arguments.contains("neoforgeclient")
        || arguments.contains("neoforge_client")
    {
        return Some("neoforge");
    }
    if main_class.contains("minecraftforge")
        || arguments.contains("forge_client")
        || arguments.contains("\"forgeclient\"")
        || arguments.contains("\"fmlclient\"")
        || profile["minecraftArguments"].as_str().is_some_and(|args| {
            let args = args.to_ascii_lowercase();
            args.contains("cpw.mods.fml.common.launcher.fmltweaker")
                || args.contains("net.minecraftforge.fml.common.launcher.fmltweaker")
        })
    {
        return Some("forge");
    }
    if main_class.starts_with("net.minecraft.client.") {
        return Some("vanilla");
    }

    // Mojang's vanilla metadata for early releases (for example 1.2.2)
    // starts through LaunchWrapper. A modded LaunchWrapper profile carries a
    // tweak class, so only recognize the untweaked official client profile.
    if main_class == "net.minecraft.launchwrapper.launch"
        && profile["downloads"]["client"]["url"].as_str().is_some()
        && profile["minecraftArguments"]
            .as_str()
            .is_some_and(|args| !args.to_ascii_lowercase().contains("--tweakclass"))
        && !arguments.contains("--tweakclass")
    {
        return Some("vanilla");
    }

    None
}

pub(crate) fn profile_matches_loader(profile: &serde_json::Value, loader: &str) -> bool {
    profile_loader(profile) == Some(loader)
}

fn valid_profile_for_loader(path: &Path, loader: &str, game_dir: &Path) -> bool {
    read_version_profile(path).as_ref().is_some_and(|profile| {
        profile_matches_loader(profile, loader) && profile_files_ready(profile, game_dir)
    })
}

fn legacy_assets_ready(profile: &serde_json::Value, game_dir: &Path) -> bool {
    let Some(index_id @ ("legacy" | "pre-1.6")) = profile["assetIndex"]["id"].as_str() else {
        return true;
    };
    let marker = game_dir
        .join("assets")
        .join("virtual")
        .join(index_id)
        .join(".chilllauncher-assets-complete");
    let expected = profile["assetIndex"]["sha1"].as_str().unwrap_or_default();
    std::fs::read_to_string(marker).is_ok_and(|contents| contents == expected)
}

fn regular_nonempty_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|metadata| {
        metadata.file_type().is_file() && !metadata.file_type().is_symlink() && metadata.len() > 0
    })
}

fn library_file_ready(libraries_dir: &Path, path: &str) -> bool {
    if !Downloader::is_safe_library_path_pub(path) {
        return false;
    }
    let mut location = libraries_dir.to_path_buf();
    if !std::fs::symlink_metadata(&location)
        .is_ok_and(|metadata| metadata.file_type().is_dir() && !metadata.file_type().is_symlink())
    {
        return false;
    }
    let components: Vec<_> = path.split('/').collect();
    if components
        .iter()
        .any(|part| part.is_empty() || *part == "." || *part == "..")
    {
        return false;
    }
    for component in &components[..components.len() - 1] {
        location.push(component);
        if !std::fs::symlink_metadata(&location).is_ok_and(|metadata| {
            metadata.file_type().is_dir() && !metadata.file_type().is_symlink()
        }) {
            return false;
        }
    }
    regular_nonempty_file(&location.join(components[components.len() - 1]))
}

fn required_library_artifact_ready(artifact: &serde_json::Value, libraries_dir: &Path) -> bool {
    let Some(path) = artifact["path"].as_str() else {
        return false;
    };
    // Empty URLs are installer-generated artifacts (Forge's patched client,
    // OptiFine, bundled launchwrapper), which still must exist to launch.
    library_file_ready(libraries_dir, path)
}

fn required_libraries_ready(profile: &serde_json::Value, game_dir: &Path) -> bool {
    let Some(libraries) = profile["libraries"].as_array() else {
        return true;
    };
    let libraries_dir = game_dir.join("libraries");
    libraries.iter().all(|library| {
        if !Downloader::check_rules_pub(library) {
            return true;
        }
        if library["downloads"]["artifact"].is_object()
            && !required_library_artifact_ready(&library["downloads"]["artifact"], &libraries_dir)
        {
            return false;
        }
        if !library["downloads"].is_object() {
            let Some(path) = library["name"]
                .as_str()
                .and_then(Downloader::maven_name_to_path)
            else {
                return false;
            };
            if !library_file_ready(&libraries_dir, &path) {
                return false;
            }
        }
        let Some(classifiers) = library["downloads"]["classifiers"].as_object() else {
            return true;
        };
        let Some(key) = Downloader::native_classifier_key_pub(library, classifiers) else {
            return true;
        };
        classifiers
            .get(&key)
            .is_some_and(|native| required_library_artifact_ready(native, &libraries_dir))
    })
}

fn asset_index_ready(profile: &serde_json::Value, game_dir: &Path) -> bool {
    let Some(index) = profile["assetIndex"].as_object() else {
        return true;
    };
    if index
        .get("url")
        .and_then(|url| url.as_str())
        .is_none_or(str::is_empty)
    {
        return true;
    }
    let Some(id) = index.get("id").and_then(|id| id.as_str()) else {
        return false;
    };
    if id.is_empty()
        || id.contains(['/', '\\', ':'])
        || id == "."
        || id == ".."
        || id.chars().any(char::is_control)
    {
        return false;
    }
    regular_nonempty_file(
        &game_dir
            .join("assets")
            .join("indexes")
            .join(format!("{id}.json")),
    )
}

fn vanilla_files_ready(profile: &serde_json::Value, game_dir: &Path) -> bool {
    required_libraries_ready(profile, game_dir)
        && asset_index_ready(profile, game_dir)
        && legacy_assets_ready(profile, game_dir)
}

fn profile_files_ready(profile: &serde_json::Value, game_dir: &Path) -> bool {
    vanilla_files_ready(profile, game_dir)
        && (!profile["_forgeoptifine"].is_object()
            || super::forgeoptifine::source_for_profile(game_dir, profile).is_ok())
}

fn valid_vanilla_profile(path: &Path, game_dir: &Path) -> bool {
    read_version_profile(path).as_ref().is_some_and(|profile| {
        profile_matches_loader(profile, "vanilla") && vanilla_files_ready(profile, game_dir)
    })
}

fn client_jar_exists(versions_path: &Path, version_id: &str) -> bool {
    let jar = versions_path
        .join(version_id)
        .join(format!("{}.jar", version_id));
    jar.is_file() && std::fs::metadata(jar).is_ok_and(|metadata| metadata.len() > 100_000)
}

/// Scan `game_dir/versions` and return a map of `mc_version` -> `InstalledStatus`.
pub fn get_installed_versions(game_dir: &str) -> HashMap<String, InstalledStatus> {
    let mut result: HashMap<String, InstalledStatus> = HashMap::new();
    let versions_dir = format!("{}/versions", game_dir);
    let versions_path = Path::new(&versions_dir);

    if !versions_path.exists() || !versions_path.is_dir() {
        return result;
    }

    let read_dir = match std::fs::read_dir(versions_path) {
        Ok(rd) => rd,
        Err(_) => return result,
    };

    // Inspect each folder in `versions/`
    for entry in read_dir.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }

        let dir_name = entry.file_name().to_string_lossy().to_string();

        // 1. Direct MC version candidate: e.g. "1.14", "1.21.11", "26.2"
        let jar_path = path.join(format!("{}.jar", dir_name));
        let jar_exists = jar_path.exists()
            && std::fs::metadata(&jar_path).map(|m| m.len()).unwrap_or(0) > 100_000;

        let vanilla_json = path.join("vanilla.json");
        let fabric_json = path.join("fabric.json");
        let forge_json = path.join("forge.json");
        let neoforge_json = path.join("neoforge.json");
        let optifine_json = path.join("optifine.json");
        let forgeoptifine_json = path.join("forgeoptifine.json");
        let main_json = path.join(format!("{}.json", dir_name));

        let vanilla_complete = jar_exists
            && (valid_vanilla_profile(&vanilla_json, Path::new(game_dir))
                || valid_vanilla_profile(&main_json, Path::new(game_dir)));
        let fabric_complete =
            jar_exists && valid_profile_for_loader(&fabric_json, "fabric", Path::new(game_dir));
        let forge_complete =
            jar_exists && valid_profile_for_loader(&forge_json, "forge", Path::new(game_dir));
        let neoforge_complete =
            jar_exists && valid_profile_for_loader(&neoforge_json, "neoforge", Path::new(game_dir));
        let optifine_complete =
            jar_exists && valid_profile_for_loader(&optifine_json, "optifine", Path::new(game_dir));
        let forgeoptifine_complete = jar_exists
            && valid_profile_for_loader(&forgeoptifine_json, "forgeoptifine", Path::new(game_dir));

        // Check explicit loader JSONs only when the base client and profile are valid.
        if vanilla_complete
            || fabric_complete
            || forge_complete
            || neoforge_complete
            || optifine_complete
            || forgeoptifine_complete
        {
            let status = result.entry(dir_name.clone()).or_default();
            status.vanilla = vanilla_complete;
            status.fabric = fabric_complete;
            status.forge = forge_complete;
            status.neoforge = neoforge_complete;
            status.optifine = optifine_complete;
            status.forgeoptifine = forgeoptifine_complete;
        }

        // Check main version JSON if present
        if main_json.exists() {
            if let Ok(content) = std::fs::read_to_string(&main_json) {
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(&content) {
                    let inherits = val["inheritsFrom"].as_str().unwrap_or(&dir_name);
                    let target_mc = inherits.to_string();

                    let has_base_client = if inherits == dir_name {
                        jar_exists
                    } else {
                        client_jar_exists(versions_path, inherits)
                    };
                    if has_base_client && profile_files_ready(&val, Path::new(game_dir)) {
                        let status = result.entry(target_mc).or_default();
                        match profile_loader(&val) {
                            Some("fabric") => status.fabric = true,
                            Some("neoforge") => status.neoforge = true,
                            Some("forge") => status.forge = true,
                            Some("optifine") => status.optifine = true,
                            Some("forgeoptifine") => status.forgeoptifine = true,
                            Some("vanilla")
                                if jar_exists && vanilla_files_ready(&val, Path::new(game_dir)) =>
                            {
                                status.vanilla = true
                            }
                            _ => {}
                        }
                    }
                }
            }
        }

        // 2. Check installer-created Forge folders: e.g. "1.21.11-forge-61.2.1"
        if dir_name.contains("-forge") || dir_name.starts_with("forge-") {
            if let Ok(sub_entries) = std::fs::read_dir(&path) {
                for sub in sub_entries.flatten() {
                    let sub_path = sub.path();
                    if sub_path.extension().and_then(|e| e.to_str()) == Some("json") {
                        if let Ok(content) = std::fs::read_to_string(&sub_path) {
                            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&content) {
                                if !profile_matches_loader(&val, "forge")
                                    || !profile_files_ready(&val, Path::new(game_dir))
                                {
                                    continue;
                                }
                                if let Some(inherits) = val["inheritsFrom"].as_str() {
                                    if client_jar_exists(versions_path, inherits) {
                                        let status =
                                            result.entry(inherits.to_string()).or_default();
                                        status.forge = true;
                                    }
                                } else if let Some(mc_part) = dir_name.split("-forge").next() {
                                    if !mc_part.is_empty()
                                        && client_jar_exists(versions_path, mc_part)
                                    {
                                        let status = result.entry(mc_part.to_string()).or_default();
                                        status.forge = true;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // 3. Check installer-created NeoForge folders: e.g. "neoforge-21.11.45"
        if dir_name.starts_with("neoforge-") || dir_name.contains("-neoforge") {
            if let Ok(sub_entries) = std::fs::read_dir(&path) {
                for sub in sub_entries.flatten() {
                    let sub_path = sub.path();
                    if sub_path.extension().and_then(|e| e.to_str()) == Some("json") {
                        if let Ok(content) = std::fs::read_to_string(&sub_path) {
                            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&content) {
                                if !profile_matches_loader(&val, "neoforge")
                                    || !profile_files_ready(&val, Path::new(game_dir))
                                {
                                    continue;
                                }
                                if let Some(inherits) = val["inheritsFrom"].as_str() {
                                    if client_jar_exists(versions_path, inherits) {
                                        let status =
                                            result.entry(inherits.to_string()).or_default();
                                        status.neoforge = true;
                                    }
                                } else {
                                    if let Some(mc) = parse_neoforge_mc_version(&dir_name) {
                                        if client_jar_exists(versions_path, &mc) {
                                            let status = result.entry(mc).or_default();
                                            status.neoforge = true;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // Set overall `installed = true` if any loader or jar exists
    for (_mc, status) in result.iter_mut() {
        status.installed = status.vanilla
            || status.fabric
            || status.forge
            || status.neoforge
            || status.optifine
            || status.forgeoptifine;
    }

    result
}

/// Convert NeoForge folder/version like "neoforge-21.11.45" or "neoforge-47.1.84" into MC version.
pub fn parse_neoforge_mc_version(name: &str) -> Option<String> {
    let clean = name.strip_prefix("neoforge-").unwrap_or(name);
    let parts: Vec<&str> = clean.split('.').collect();
    if parts.len() >= 2 {
        let major = parts[0];
        let minor = parts[1].split('-').next().unwrap_or(parts[1]);
        if major.chars().all(|c| c.is_ascii_digit()) && minor.chars().all(|c| c.is_ascii_digit()) {
            // NeoForge 47.x is for Minecraft 1.20.1 (or 1.20 if minor is 0)
            if major == "47" {
                if minor == "0" {
                    return Some("1.20".to_string());
                } else {
                    return Some(format!("1.20.{}", minor));
                }
            }
            if let Ok(m_num) = major.parse::<u32>() {
                // MC 26+ uses year/calendar versioning (e.g. 26.1)
                if m_num >= 26 {
                    return Some(format!("{}.{}", major, minor));
                }
            }
            // For 21.0.x -> Minecraft 1.21, for 21.1.x -> Minecraft 1.21.1
            if minor == "0" {
                return Some(format!("1.{}", major));
            } else {
                return Some(format!("1.{}.{}", major, minor));
            }
        }
    }
    None
}

/// Recursively compute the size of a directory in bytes.
pub fn get_dir_size(path: &Path) -> u64 {
    get_dir_size_bounded(path, 0)
}

fn get_dir_size_bounded(path: &Path, depth: usize) -> u64 {
    if depth > 64 {
        return 0;
    }
    let mut total: u64 = 0;
    if let Ok(entries) = std::fs::read_dir(path) {
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_symlink() {
                continue;
            }
            if file_type.is_file() {
                total = total.saturating_add(entry.metadata().map(|m| m.len()).unwrap_or(0));
            } else if file_type.is_dir() {
                total = total.saturating_add(get_dir_size_bounded(&entry.path(), depth + 1));
            }
        }
    }
    total
}

/// Compute total disk space used by each installed MC version in `versions/`.
pub fn get_installed_version_sizes(game_dir: &str) -> HashMap<String, u64> {
    let mut sizes: HashMap<String, u64> = HashMap::new();
    let versions_dir = format!("{}/versions", game_dir);
    let versions_path = Path::new(&versions_dir);

    if !versions_path.exists() || !versions_path.is_dir() {
        return sizes;
    }

    let read_dir = match std::fs::read_dir(versions_path) {
        Ok(rd) => rd,
        Err(_) => return sizes,
    };

    for entry in read_dir.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }

        let dir_name = entry.file_name().to_string_lossy().to_string();
        let folder_size = get_dir_size(&path);

        // Map folder to MC version
        let target_mc = if let Some(rest) = dir_name.strip_prefix("forge-") {
            rest.split('-').next().unwrap_or(rest).to_string()
        } else if dir_name.contains("-forge") {
            dir_name
                .split("-forge")
                .next()
                .unwrap_or(&dir_name)
                .to_string()
        } else if dir_name.starts_with("neoforge-") || dir_name.contains("-neoforge") {
            parse_neoforge_mc_version(&dir_name).unwrap_or(dir_name)
        } else if dir_name.starts_with("fabric-loader-") {
            // E.g. fabric-loader-0.16.10-1.21.1
            dir_name.rsplit('-').next().unwrap_or(&dir_name).to_string()
        } else {
            dir_name
        };

        *sizes.entry(target_mc).or_insert(0) += folder_size;
    }

    sizes
}

/// Validate that a version ID contains only safe characters and is not a traversal attack.
pub fn validate_version_id(version_id: &str) -> Result<(), String> {
    let trimmed = version_id.trim();
    if trimmed.is_empty() {
        return Err("Version ID cannot be empty".to_string());
    }
    if trimmed != version_id || trimmed == "." {
        return Err("Version ID contains an unsafe path component".to_string());
    }
    if trimmed.len() > 64 {
        return Err("Version ID is too long".to_string());
    }
    if trimmed.contains("..")
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains(':')
    {
        return Err("Version ID contains invalid path characters".to_string());
    }
    for c in trimmed.chars() {
        if !c.is_ascii_alphanumeric() && c != '.' && c != '-' && c != '_' && c != ' ' {
            return Err(format!("Version ID contains invalid character: '{}'", c));
        }
    }
    Ok(())
}

/// Check if a version folder name belongs to a Forge installation of the target MC version.
/// Ensures we do not match unrelated versions (e.g. 1.20 matching 1.20.1 or 1.20.4).
pub fn matches_forge_version(folder_name: &str, version_id: &str) -> bool {
    let lower = folder_name.to_ascii_lowercase();
    let lower_vid = version_id.to_ascii_lowercase();

    if lower == format!("forge-{}", lower_vid) || lower == format!("{}-forge", lower_vid) {
        return true;
    }

    let p1 = format!("forge-{}-", lower_vid);
    let p2 = format!("forge-{}_", lower_vid);
    let p3 = format!("{}-forge-", lower_vid);
    let p4 = format!("{}-forge_", lower_vid);

    if lower
        .strip_prefix(&format!("{}-forge", lower_vid))
        .and_then(|tail| tail.chars().next())
        .is_some_and(|c| c.is_ascii_digit())
    {
        return true;
    }

    lower.starts_with(&p1)
        || lower.starts_with(&p2)
        || lower.starts_with(&p3)
        || lower.starts_with(&p4)
}

/// Safely delete an installed Minecraft version and associated loader folders from `game_dir/versions/`.
pub fn delete_installed_version(game_dir: &str, version_id: &str) -> Result<(), String> {
    let trimmed_dir = game_dir.trim();
    if trimmed_dir.is_empty() {
        return Err("Game directory cannot be empty".to_string());
    }
    if trimmed_dir.starts_with(r"\\") || trimmed_dir.starts_with("//") {
        return Err("Network and UNC paths are not allowed".to_string());
    }
    let base_dir = Path::new(trimmed_dir);
    if !base_dir.is_absolute() {
        return Err("Game directory path must be absolute".to_string());
    }
    for comp in base_dir.components() {
        if let std::path::Component::ParentDir = comp {
            return Err(
                "Path traversal components (..) are not allowed in game directory".to_string(),
            );
        }
    }

    validate_version_id(version_id)?;

    let versions_dir = base_dir.join("versions");
    if !versions_dir.exists() || !versions_dir.is_dir() {
        return Err("Versions directory does not exist".to_string());
    }

    let mut deleted_any = false;

    // 1. Delete main version folder `versions/<version_id>`
    let main_folder = versions_dir.join(version_id);
    if main_folder.exists() && main_folder.is_dir() {
        std::fs::remove_dir_all(&main_folder)
            .map_err(|e| format!("Failed to delete version directory '{}': {}", version_id, e))?;
        deleted_any = true;
    }

    // 2. Scan and delete any related loader folders (Forge, NeoForge, Fabric)
    if let Ok(entries) = std::fs::read_dir(&versions_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if !p.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();

            let should_delete = if name == version_id {
                false // already processed above
            } else if matches_forge_version(&name, version_id) {
                true
            } else if name.starts_with("neoforge-") || name.contains("-neoforge") {
                parse_neoforge_mc_version(&name).as_deref() == Some(version_id)
            } else if name.starts_with("fabric-loader-")
                && name.ends_with(&format!("-{}", version_id))
            {
                true
            } else {
                false
            };

            if should_delete {
                let _ = std::fs::remove_dir_all(&p);
                deleted_any = true;
            }
        }
    }

    if !deleted_any {
        return Err(format!("Version '{}' was not found on disk", version_id));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_forge_and_combined_profiles_are_distinct_and_need_generated_files() {
        let legacy = serde_json::json!({"mainClass":"net.minecraft.launchwrapper.Launch","minecraftArguments":"--tweakClass cpw.mods.fml.common.launcher.FMLTweaker"});
        assert_eq!(profile_loader(&legacy), Some("forge"));
        assert!(matches_forge_version(
            "1.7.10-Forge10.13.4.1614-1.7.10",
            "1.7.10"
        ));
        assert!(!matches_forge_version(
            "1.7.10-Forge10.13.4.1614-1.7.10",
            "1.7"
        ));
        let combined = serde_json::json!({"mainClass":"net.minecraftforge.bootstrap.ForgeBootstrap","_forge_version":"52.0.16","_forgeoptifine":{}});
        assert_eq!(profile_loader(&combined), Some("forgeoptifine"));
        assert!(!profile_matches_loader(&combined, "forge"));
        let root =
            std::env::temp_dir().join(format!("chill-generated-library-{}", uuid::Uuid::new_v4()));
        let libraries = root.join("libraries/example/client/1");
        std::fs::create_dir_all(&libraries).unwrap();
        let profile = serde_json::json!({"libraries":[{"name":"example:client:1","downloads":{"artifact":{"path":"example/client/1/client-1.jar","url":""}}}]});
        assert!(!required_libraries_ready(&profile, &root));
        std::fs::write(libraries.join("client-1.jar"), b"generated").unwrap();
        assert!(required_libraries_ready(&profile, &root));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn test_parse_neoforge_mc_version() {
        assert_eq!(
            parse_neoforge_mc_version("neoforge-21.0.167"),
            Some("1.21".to_string())
        );
        assert_eq!(
            parse_neoforge_mc_version("neoforge-21.11.45"),
            Some("1.21.11".to_string())
        );
        assert_eq!(
            parse_neoforge_mc_version("neoforge-21.6.20-beta"),
            Some("1.21.6".to_string())
        );
        assert_eq!(
            parse_neoforge_mc_version("neoforge-20.4.80"),
            Some("1.20.4".to_string())
        );
        assert_eq!(
            parse_neoforge_mc_version("neoforge-47.1.84"),
            Some("1.20.1".to_string())
        );
        assert_eq!(
            parse_neoforge_mc_version("neoforge-26.1.0"),
            Some("26.1".to_string())
        );
    }

    #[test]
    fn test_matches_forge_version() {
        // Target version 1.20
        assert!(matches_forge_version("forge-1.20", "1.20"));
        assert!(matches_forge_version("1.20-forge", "1.20"));
        assert!(matches_forge_version("forge-1.20-46.0.1", "1.20"));
        assert!(matches_forge_version("1.20-forge-46.0.1", "1.20"));
        assert!(matches_forge_version("forge-1.20_46.0.1", "1.20"));

        // Must NOT match other versions when target is 1.20
        assert!(!matches_forge_version("forge-1.20.1-47.3.0", "1.20"));
        assert!(!matches_forge_version("1.20.1-forge-47.3.0", "1.20"));
        assert!(!matches_forge_version("forge-1.20.4-49.0.38", "1.20"));
        assert!(!matches_forge_version("forge-1.20.1", "1.20"));

        // Target version 1.20.1
        assert!(matches_forge_version("forge-1.20.1-47.3.0", "1.20.1"));
        assert!(matches_forge_version("1.20.1-forge-47.3.0", "1.20.1"));
        assert!(!matches_forge_version("forge-1.20-46.0.1", "1.20.1"));
    }

    #[test]
    fn test_validate_version_id() {
        assert!(validate_version_id("1.21.11").is_ok());
        assert!(validate_version_id("1.20.4-fabric").is_ok());
        assert!(validate_version_id("24w14a").is_ok());
        assert!(validate_version_id("").is_err());
        assert!(validate_version_id("../1.21.11").is_err());
        assert!(validate_version_id("1.21.11/foo").is_err());
        assert!(validate_version_id("1.21.11\\foo").is_err());
        assert!(validate_version_id("1.21.11:bad").is_err());
        assert!(validate_version_id(".").is_err());
        assert!(validate_version_id(" 1.21.11").is_err());
    }

    #[test]
    fn test_profile_loader_never_treats_loader_profile_as_vanilla() {
        let vanilla = serde_json::json!({
            "mainClass": "net.minecraft.client.main.Main"
        });
        let fabric = serde_json::json!({
            "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient"
        });
        let forge = serde_json::json!({
            "mainClass": "cpw.mods.bootstraplauncher.BootstrapLauncher",
            "arguments": { "game": ["--launchTarget", "forge_client"] }
        });
        let neoforge = serde_json::json!({
            "mainClass": "cpw.mods.bootstraplauncher.BootstrapLauncher",
            "arguments": { "game": ["--launchTarget", "neoforgeclient"] }
        });
        let optifine = serde_json::json!({
            "mainClass": "net.minecraft.launchwrapper.Launch",
            "arguments": { "game": ["--tweakClass", "optifine.OptiFineTweaker"] }
        });

        assert_eq!(profile_loader(&vanilla), Some("vanilla"));
        assert_eq!(profile_loader(&fabric), Some("fabric"));
        assert_eq!(profile_loader(&forge), Some("forge"));
        assert_eq!(profile_loader(&neoforge), Some("neoforge"));
        assert_eq!(profile_loader(&optifine), Some("optifine"));
        assert!(!profile_matches_loader(&neoforge, "vanilla"));
    }

    #[test]
    fn downloaded_legacy_vanilla_is_reported_as_installed() {
        let root = std::env::temp_dir().join(format!(
            "chilllauncher-legacy-installed-test-{}",
            uuid::Uuid::new_v4()
        ));
        let version_dir = root.join("versions").join("1.2.2");
        std::fs::create_dir_all(&version_dir).unwrap();
        std::fs::write(version_dir.join("1.2.2.jar"), vec![0_u8; 100_001]).unwrap();
        let vanilla = serde_json::json!({
            "id": "1.2.2",
            "mainClass": "net.minecraft.launchwrapper.Launch",
            "minecraftArguments": "${auth_player_name} ${auth_session} --gameDir ${game_directory} --assetsDir ${game_assets}",
            "assetIndex": { "id": "pre-1.6", "sha1": "example-index-sha1" },
            "downloads": { "client": { "url": "https://launcher.mojang.com/v1/objects/example/client.jar" } }
        });
        std::fs::write(version_dir.join("1.2.2.json"), vanilla.to_string()).unwrap();

        assert!(!get_installed_versions(root.to_str().unwrap())
            .get("1.2.2")
            .is_some_and(|status| status.vanilla));
        let virtual_dir = root.join("assets").join("virtual").join("pre-1.6");
        std::fs::create_dir_all(&virtual_dir).unwrap();
        std::fs::write(
            virtual_dir.join(".chilllauncher-assets-complete"),
            "example-index-sha1",
        )
        .unwrap();
        let installed = get_installed_versions(root.to_str().unwrap());
        assert_eq!(
            installed.get("1.2.2").map(|status| status.vanilla),
            Some(true)
        );
        assert_eq!(
            installed.get("1.2.2").map(|status| status.installed),
            Some(true)
        );

        let mut modded = vanilla;
        modded["minecraftArguments"] = serde_json::json!("--tweakClass example.ModTweaker");
        assert!(!profile_matches_loader(&modded, "vanilla"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn vanilla_requires_downloaded_libraries_native_jar_and_asset_index() {
        let root = std::env::temp_dir().join(format!(
            "chilllauncher-vanilla-files-test-{}",
            uuid::Uuid::new_v4()
        ));
        let version_dir = root.join("versions").join("1.7.10");
        std::fs::create_dir_all(&version_dir).unwrap();
        std::fs::write(version_dir.join("1.7.10.jar"), vec![0_u8; 100_001]).unwrap();
        let profile = serde_json::json!({
            "id": "1.7.10",
            "mainClass": "net.minecraft.client.main.Main",
            "assetIndex": {
                "id": "1.7.10",
                "url": "https://launchermeta.mojang.com/v1/packages/example/1.7.10.json"
            },
            "libraries": [
                {
                    "name": "com.example:core:1",
                    "downloads": {"artifact": {
                        "path": "com/example/core/1/core-1.jar",
                        "url": "https://libraries.minecraft.net/com/example/core/1/core-1.jar"
                    }}
                },
                {
                    "name": "org.example:platform:1",
                    "natives": {
                        "windows": "natives-windows",
                        "osx": "natives-osx",
                        "linux": "natives-linux"
                    },
                    "downloads": {"classifiers": {
                        "natives-windows": {
                            "path": "org/example/platform/1/platform-1-natives-windows.jar",
                            "url": "https://libraries.minecraft.net/org/example/platform/1/platform-1-natives-windows.jar"
                        },
                        "natives-osx": {
                            "path": "org/example/platform/1/platform-1-natives-osx.jar",
                            "url": "https://libraries.minecraft.net/org/example/platform/1/platform-1-natives-osx.jar"
                        },
                        "natives-linux": {
                            "path": "org/example/platform/1/platform-1-natives-linux.jar",
                            "url": "https://libraries.minecraft.net/org/example/platform/1/platform-1-natives-linux.jar"
                        }
                    }}
                }
            ]
        });
        std::fs::write(version_dir.join("1.7.10.json"), profile.to_string()).unwrap();
        let vanilla = || {
            get_installed_versions(root.to_str().unwrap())
                .get("1.7.10")
                .is_some_and(|status| status.vanilla)
        };
        assert!(!vanilla());

        let main_library = root.join("libraries/com/example/core/1/core-1.jar");
        std::fs::create_dir_all(main_library.parent().unwrap()).unwrap();
        std::fs::write(&main_library, b"library").unwrap();
        assert!(!vanilla());

        let native_library = &profile["libraries"][1];
        let classifiers = native_library["downloads"]["classifiers"]
            .as_object()
            .unwrap();
        let selected = Downloader::native_classifier_key_pub(native_library, classifiers).unwrap();
        let native_path = classifiers[&selected]["path"].as_str().unwrap();
        let native_jar = root.join("libraries").join(native_path);
        std::fs::create_dir_all(native_jar.parent().unwrap()).unwrap();
        std::fs::write(&native_jar, b"native").unwrap();
        assert!(!vanilla());

        let index = root.join("assets/indexes/1.7.10.json");
        std::fs::create_dir_all(index.parent().unwrap()).unwrap();
        std::fs::write(index, b"{}").unwrap();
        assert!(vanilla());

        std::fs::remove_file(&native_jar).unwrap();
        assert!(!vanilla());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn completed_optifine_profile_is_reported_as_installed() {
        let root = std::env::temp_dir().join(format!(
            "chilllauncher-installed-test-{}",
            uuid::Uuid::new_v4()
        ));
        let version_dir = root.join("versions").join("26.2");
        std::fs::create_dir_all(&version_dir).unwrap();
        std::fs::write(version_dir.join("26.2.jar"), vec![0_u8; 100_001]).unwrap();
        std::fs::write(
            version_dir.join("optifine.json"),
            serde_json::json!({
                "id": "26.2-OptiFine",
                "mainClass": "net.minecraft.launchwrapper.Launch",
                "arguments": { "game": ["--tweakClass", "optifine.OptiFineTweaker"] }
            })
            .to_string(),
        )
        .unwrap();

        let installed = get_installed_versions(root.to_str().unwrap());
        assert_eq!(
            installed.get("26.2").map(|status| status.optifine),
            Some(true)
        );
        assert_eq!(
            installed.get("26.2").map(|status| status.installed),
            Some(true)
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}
