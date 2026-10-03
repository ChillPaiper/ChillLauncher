/// Minecraft Forge mod loader version fetching.
/// API: https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json
/// Maven: https://maven.minecraftforge.net/net/minecraftforge/forge
use crate::error::LauncherError;

use super::{fetch_json_limited, validate_version_component};

pub const FORGE_PROMOTIONS_API: &str =
    "https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json";

pub const FORGE_MAVEN: &str = "https://maven.minecraftforge.net/net/minecraftforge/forge";
const FORGE_HOSTS: &[&str] = &["files.minecraftforge.net"];
const MAX_FORGE_METADATA_SIZE: u64 = 4 * 1024 * 1024;

/// Parse promotions JSON and extract versions for a given Minecraft version.
pub fn parse_promotions(resp: &serde_json::Value, mc_version: &str) -> Vec<String> {
    let promos = match resp.get("promos").and_then(|p| p.as_object()) {
        Some(p) => p,
        None => return Vec::new(),
    };

    let latest_key = format!("{}-latest", mc_version);
    let recommended_key = format!("{}-recommended", mc_version);

    let latest_val = promos.get(&latest_key).and_then(|v| v.as_str());
    let recommended_val = promos.get(&recommended_key).and_then(|v| v.as_str());

    let mut versions: Vec<String> = Vec::new();

    if let Some(l) = latest_val {
        versions.push(l.to_string());
    }
    if let Some(r) = recommended_val {
        if !versions.contains(&r.to_string()) {
            versions.push(r.to_string());
        }
    }

    // If neither "-latest" nor "-recommended" was found directly, check any promo keys matching "{mc_version}-"
    if versions.is_empty() {
        let prefix = format!("{}-", mc_version);
        for (k, v) in promos {
            if k.starts_with(&prefix) {
                if let Some(s) = v.as_str() {
                    let s_str = s.to_string();
                    if !versions.contains(&s_str) {
                        versions.push(s_str);
                    }
                }
            }
        }
    }

    versions
}

/// Fetch Forge versions compatible with the given Minecraft version.
/// Returns array of versions with latest first, followed by recommended (if distinct).
pub async fn fetch_forge_versions(mc_version: &str) -> Result<serde_json::Value, LauncherError> {
    validate_version_component(mc_version, "Minecraft version", 64)?;
    let resp =
        fetch_json_limited(FORGE_PROMOTIONS_API, FORGE_HOSTS, MAX_FORGE_METADATA_SIZE).await?;

    let versions = parse_promotions(&resp, mc_version);
    Ok(serde_json::json!(versions))
}

/// Returns the installer JAR URL for a given Minecraft and Forge version.
/// E.g. MC "1.20.1", Forge "47.4.23" ->
/// "https://maven.minecraftforge.net/net/minecraftforge/forge/1.20.1-47.4.23/forge-1.20.1-47.4.23-installer.jar"
pub fn installer_url(mc_version: &str, forge_version: &str) -> String {
    format!(
        "{}/{}-{}/forge-{}-{}-installer.jar",
        FORGE_MAVEN, mc_version, forge_version, mc_version, forge_version
    )
}

/// Older Maven publications sometimes repeat the Minecraft version in the
/// coordinate (1.7.10 and 1.8.9). Try the exact catalogue value first.
pub fn installer_candidates(mc_version: &str, forge_version: &str) -> Vec<String> {
    let mut urls = vec![installer_url(mc_version, forge_version)];
    if !forge_version.ends_with(&format!("-{mc_version}")) {
        urls.push(installer_url(
            mc_version,
            &format!("{forge_version}-{mc_version}"),
        ));
    }
    urls
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_forge_installer_url() {
        let url = installer_url("1.20.1", "47.4.23");
        assert_eq!(
            url,
            "https://maven.minecraftforge.net/net/minecraftforge/forge/1.20.1-47.4.23/forge-1.20.1-47.4.23-installer.jar"
        );
        let url_legacy = installer_url("1.12.2", "14.23.5.2860");
        assert_eq!(
            url_legacy,
            "https://maven.minecraftforge.net/net/minecraftforge/forge/1.12.2-14.23.5.2860/forge-1.12.2-14.23.5.2860-installer.jar"
        );
    }

    #[test]
    fn legacy_installer_candidates_keep_the_maven_suffix() {
        let candidates = installer_candidates("1.7.10", "10.13.4.1614");
        assert_eq!(candidates.len(), 2);
        assert!(candidates[1].ends_with("/forge-1.7.10-10.13.4.1614-1.7.10-installer.jar"));
        let exact = installer_candidates("1.7.10", "10.13.4.1614-1.7.10");
        assert_eq!(exact, vec![candidates[1].clone()]);
    }

    #[test]
    fn test_parse_promotions_latest_and_recommended() {
        let json = serde_json::json!({
            "promos": {
                "1.20.1-latest": "47.4.23",
                "1.20.1-recommended": "47.4.0",
                "1.12.2-latest": "14.23.5.2860",
                "1.12.2-recommended": "14.23.5.2860"
            }
        });

        let v_1_20_1 = parse_promotions(&json, "1.20.1");
        assert_eq!(v_1_20_1, vec!["47.4.23", "47.4.0"]);

        // When recommended is equal to latest, deduplicate
        let v_1_12_2 = parse_promotions(&json, "1.12.2");
        assert_eq!(v_1_12_2, vec!["14.23.5.2860"]);

        // Unknown version
        let unknown = parse_promotions(&json, "1.99.9");
        assert!(unknown.is_empty());
    }
}
