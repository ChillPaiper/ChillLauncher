/// NeoForge mod loader version fetching.
/// API: https://maven.neoforged.net/api/maven/versions/releases/net/neoforged/neoforge
use crate::error::LauncherError;

use super::{fetch_json_limited, validate_version_component};

const NEOFORGE_API: &str =
    "https://maven.neoforged.net/api/maven/versions/releases/net/neoforged/neoforge";

pub const NEOFORGE_MAVEN: &str = "https://maven.neoforged.net/releases";
const NEOFORGE_HOSTS: &[&str] = &["maven.neoforged.net"];
const MAX_NEOFORGE_METADATA_SIZE: u64 = 8 * 1024 * 1024;

/// Helper to determine NeoForge version prefix from Minecraft version.
/// Handles:
/// - 1.20.1 -> "47.1." (NeoForge for 1.20.1 was versioned 47.1.x)
/// - 1.21   -> "21.0." (2-part MC version for 1.21 release, prevents matching 21.1.x/21.2.x)
/// - 1.21.1 -> "21.1."
/// - 1.20.4 -> "20.4."
/// - 26.2   -> "26.2." (New scheme / calendar versions)
pub fn get_neoforge_version_prefix(mc_version: &str) -> String {
    let clean = mc_version.trim();
    if clean == "1.20.1" {
        return "47.1.".to_string();
    }
    if let Some(stripped) = clean.strip_prefix("1.") {
        if stripped.contains('.') {
            format!("{}.", stripped)
        } else {
            // 2-part MC version e.g. "1.21" -> "21.0."
            format!("{}.0.", stripped)
        }
    } else {
        format!("{}.", clean)
    }
}

/// Fetch NeoForge versions compatible with the given Minecraft version.
///
/// NeoForge versioning (old scheme): MC "1.21.1" → NeoForge prefix "21.1."
///                                   MC "1.20.4" → prefix "20.4."
/// NeoForge versioning (new scheme): MC "26.2"   → NeoForge prefix "26.2."
///                                   MC "26.1"   → prefix "26.1."
pub async fn fetch_neoforge_versions(mc_version: &str) -> Result<serde_json::Value, LauncherError> {
    validate_version_component(mc_version, "Minecraft version", 64)?;
    let prefix = get_neoforge_version_prefix(mc_version);
    let resp = fetch_json_limited(NEOFORGE_API, NEOFORGE_HOSTS, MAX_NEOFORGE_METADATA_SIZE).await?;

    let mut versions: Vec<String> = resp["versions"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str())
                .filter(|s| s.starts_with(&prefix))
                .map(|s| s.to_string())
                .collect()
        })
        .unwrap_or_default();

    // Reverse so the newest version is first
    versions.reverse();

    Ok(serde_json::json!(versions))
}

/// Returns the installer JAR URL for a given NeoForge version string.
pub fn installer_url(neoforge_version: &str) -> String {
    format!(
        "{}/net/neoforged/neoforge/{}/neoforge-{}-installer.jar",
        NEOFORGE_MAVEN, neoforge_version, neoforge_version
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_get_neoforge_version_prefix() {
        assert_eq!(get_neoforge_version_prefix("1.20.1"), "47.1.");
        assert_eq!(get_neoforge_version_prefix("1.21"), "21.0.");
        assert_eq!(get_neoforge_version_prefix("1.21.1"), "21.1.");
        assert_eq!(get_neoforge_version_prefix("1.20.4"), "20.4.");
        assert_eq!(get_neoforge_version_prefix("1.21.4"), "21.4.");
        assert_eq!(get_neoforge_version_prefix("26.2"), "26.2.");
    }
}
