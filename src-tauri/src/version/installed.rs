use std::collections::HashMap;
use std::path::Path;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct InstalledStatus {
    pub installed: bool,
    pub vanilla: bool,
    pub fabric: bool,
    pub forge: bool,
    pub neoforge: bool,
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
        let jar_exists = jar_path.exists() && std::fs::metadata(&jar_path).map(|m| m.len()).unwrap_or(0) > 100_000;

        let vanilla_json = path.join("vanilla.json");
        let fabric_json = path.join("fabric.json");
        let forge_json = path.join("forge.json");
        let neoforge_json = path.join("neoforge.json");
        let main_json = path.join(format!("{}.json", dir_name));

        // Check explicit loader JSONs
        if vanilla_json.exists() || fabric_json.exists() || forge_json.exists() || neoforge_json.exists() || jar_exists {
            let status = result.entry(dir_name.clone()).or_default();
            if jar_exists {
                status.vanilla = true;
            }
            if vanilla_json.exists() {
                status.vanilla = true;
            }
            if fabric_json.exists() {
                status.fabric = true;
            }
            if forge_json.exists() {
                status.forge = true;
            }
            if neoforge_json.exists() {
                status.neoforge = true;
            }
        }

        // Check main version JSON if present
        if main_json.exists() {
            if let Ok(content) = std::fs::read_to_string(&main_json) {
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(&content) {
                    let main_class = val["mainClass"].as_str().unwrap_or("");
                    let inherits = val["inheritsFrom"].as_str().unwrap_or(&dir_name);
                    let target_mc = inherits.to_string();

                    let status = result.entry(target_mc).or_default();

                    if main_class.contains("fabric") || main_class.contains("knot") {
                        status.fabric = true;
                    } else if main_class.contains("neoforge") || main_class.contains("net.neoforged") {
                        status.neoforge = true;
                    } else if main_class.contains("minecraftforge") || main_class.contains("ForgeBootstrap") {
                        status.forge = true;
                    } else if jar_exists {
                        status.vanilla = true;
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
                                if let Some(inherits) = val["inheritsFrom"].as_str() {
                                    let status = result.entry(inherits.to_string()).or_default();
                                    status.forge = true;
                                } else if let Some(mc_part) = dir_name.split("-forge").next() {
                                    if !mc_part.is_empty() {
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
                                if let Some(inherits) = val["inheritsFrom"].as_str() {
                                    let status = result.entry(inherits.to_string()).or_default();
                                    status.neoforge = true;
                                } else {
                                    if let Some(mc) = parse_neoforge_mc_version(&dir_name) {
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

    // Set overall `installed = true` if any loader or jar exists
    for (_mc, status) in result.iter_mut() {
        status.installed = status.vanilla || status.fabric || status.forge || status.neoforge;
    }

    result
}

/// Convert NeoForge folder/version like "neoforge-21.11.45" or "neoforge-47.1.84" into MC version.
fn parse_neoforge_mc_version(name: &str) -> Option<String> {
    let clean = name.strip_prefix("neoforge-").unwrap_or(name);
    let parts: Vec<&str> = clean.split('.').collect();
    if parts.len() >= 2 {
        let major = parts[0];
        let minor = parts[1].split('-').next().unwrap_or(parts[1]);
        if major.chars().all(|c| c.is_ascii_digit()) && minor.chars().all(|c| c.is_ascii_digit()) {
            // NeoForge 47.x is for Minecraft 1.20.1
            if major == "47" {
                return Some(format!("1.20.{}", minor));
            }
            if let Ok(m_num) = major.parse::<u32>() {
                // MC 26+ uses year/calendar versioning (e.g. 26.1)
                if m_num >= 26 {
                    return Some(format!("{}.{}", major, minor));
                }
            }
            return Some(format!("1.{}.{}", major, minor));
        }
    }
    None
}

/// Recursively compute the size of a directory in bytes.
pub fn get_dir_size(path: &Path) -> u64 {
    let mut total = 0;
    if let Ok(entries) = std::fs::read_dir(path) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file() {
                total += std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
            } else if p.is_dir() {
                total += get_dir_size(&p);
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
        let target_mc = if dir_name.contains("-forge") || dir_name.starts_with("forge-") {
            dir_name.split("-forge").next().unwrap_or(&dir_name).to_string()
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
    if trimmed.len() > 64 {
        return Err("Version ID is too long".to_string());
    }
    if trimmed.contains("..") || trimmed.contains('/') || trimmed.contains('\\') || trimmed.contains(':') {
        return Err("Version ID contains invalid path characters".to_string());
    }
    for c in trimmed.chars() {
        if !c.is_ascii_alphanumeric() && c != '.' && c != '-' && c != '_' && c != ' ' {
            return Err(format!("Version ID contains invalid character: '{}'", c));
        }
    }
    Ok(())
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
            return Err("Path traversal components (..) are not allowed in game directory".to_string());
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
            } else if name.starts_with(&format!("{}-forge", version_id))
                || name.starts_with(&format!("forge-{}", version_id))
            {
                true
            } else if name.starts_with("neoforge-") || name.contains("-neoforge") {
                parse_neoforge_mc_version(&name).as_deref() == Some(version_id)
            } else if name.starts_with("fabric-loader-") && name.ends_with(&format!("-{}", version_id)) {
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
    fn test_parse_neoforge_mc_version() {
        assert_eq!(parse_neoforge_mc_version("neoforge-21.11.45"), Some("1.21.11".to_string()));
        assert_eq!(parse_neoforge_mc_version("neoforge-21.6.20-beta"), Some("1.21.6".to_string()));
        assert_eq!(parse_neoforge_mc_version("neoforge-20.4.80"), Some("1.20.4".to_string()));
        assert_eq!(parse_neoforge_mc_version("neoforge-47.1.84"), Some("1.20.1".to_string()));
        assert_eq!(parse_neoforge_mc_version("neoforge-26.1.0"), Some("26.1".to_string()));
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
    }
}
