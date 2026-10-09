/// Fetches and parses the Mojang version manifest.
/// URL: https://launchermeta.mojang.com/mc/game/version_manifest_v2.json
use crate::error::LauncherError;
use serde::{Deserialize, Serialize};

use std::time::Duration;

const MANIFEST_URL: &str = "https://launchermeta.mojang.com/mc/game/version_manifest_v2.json";
const MAX_MANIFEST_SIZE: u64 = 8 * 1024 * 1024;

#[derive(Debug, Deserialize, Serialize)]
pub struct VersionEntry {
    pub id: String,
    #[serde(rename = "type")]
    pub version_type: String,
    pub url: String,
    pub time: String,
    #[serde(rename = "releaseTime")]
    pub release_time: String,
    pub sha1: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct LatestVersions {
    pub release: String,
    pub snapshot: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct VersionManifestData {
    pub latest: LatestVersions,
    pub versions: Vec<VersionEntry>,
}

pub struct VersionManifest;

fn validate(value: serde_json::Value) -> Result<serde_json::Value, LauncherError> {
    let mut manifest: VersionManifestData = serde_json::from_value(value)?;
    if manifest.versions.is_empty() || manifest.versions.len() > 20_000 {
        return Err(LauncherError::Download(
            "Version catalog is empty or too large".into(),
        ));
    }
    let mut ids = std::collections::HashSet::new();
    for entry in &mut manifest.versions {
        // Historical Mojang IDs include spaces ("1.14 Pre-Release 1").
        // Preserve those labels without letting a single one reject the catalog.
        super::validate_version_component(&entry.id.replace(' ', "_"), "Minecraft version", 64)?;
        let url = reqwest::Url::parse(&entry.url)
            .map_err(|_| LauncherError::Download("Invalid version catalog URL".into()))?;
        if url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.port().is_some_and(|p| p != 443)
            || url.fragment().is_some()
            || url.query().is_some()
            || !matches!(
                url.host_str(),
                Some("piston-meta.mojang.com" | "launchermeta.mojang.com")
            )
            || entry.sha1.len() != 40
            || !entry.sha1.bytes().all(|b| b.is_ascii_hexdigit())
            || !ids.insert(entry.id.clone())
            || !matches!(
                entry.version_type.as_str(),
                "release" | "snapshot" | "old_alpha" | "old_beta"
            )
        {
            return Err(LauncherError::Download(
                "Version catalog failed validation".into(),
            ));
        }
        entry.url = url.to_string();
    }
    if !ids.contains(&manifest.latest.release) || !ids.contains(&manifest.latest.snapshot) {
        return Err(LauncherError::Download(
            "Latest version is missing from the catalog".into(),
        ));
    }
    Ok(serde_json::to_value(manifest)?)
}

fn cached_manifest() -> Option<serde_json::Value> {
    let path = crate::storage::accounts::app_data_dir()
        .ok()?
        .join("version-manifest-cache.json");
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.file_type().is_symlink() || meta.len() > MAX_MANIFEST_SIZE {
        return None;
    }
    validate(serde_json::from_slice(&std::fs::read(path).ok()?).ok()?).ok()
}

fn cache_manifest(value: &serde_json::Value) {
    // This is an optional cache; a read-only/full disk must not prevent download.
    let result = (|| -> Result<(), LauncherError> {
        let dir = crate::storage::accounts::app_data_dir()?;
        std::fs::create_dir_all(&dir)?;
        let meta = std::fs::symlink_metadata(&dir)?;
        if !meta.is_dir() || meta.file_type().is_symlink() {
            return Ok(());
        }
        let path = dir.join("version-manifest-cache.json");
        if let Ok(meta) = std::fs::symlink_metadata(&path) {
            if !meta.is_file() || meta.file_type().is_symlink() {
                return Ok(());
            }
        }
        std::fs::write(path, serde_json::to_vec(value)?)?;
        Ok(())
    })();
    let _ = result;
}

fn with_status(mut value: serde_json::Value, source: &str) -> serde_json::Value {
    value["_catalog_source"] = source.into();
    value
}

fn fallback_manifest(cache: Option<serde_json::Value>) -> Result<serde_json::Value, LauncherError> {
    if let Some(value) = cache {
        return Ok(with_status(value, "cache"));
    }
    let bundled = validate(serde_json::from_str(include_str!(
        "../../embedded/version_manifest_v2.json"
    ))?)?;
    Ok(with_status(bundled, "bundled"))
}

impl VersionManifest {
    pub async fn fetch() -> Result<serde_json::Value, LauncherError> {
        let client = reqwest::Client::builder()
            .user_agent("ChillLauncher/1.7.3")
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(12))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        let timeout = Duration::from_secs(if super::gust::enabled() { 90 } else { 12 });
        let result = tokio::time::timeout(timeout, async {
            let response = super::transport::send(&client, MANIFEST_URL).await?;
            let bytes = super::transport::response_bytes(response, MAX_MANIFEST_SIZE).await?;
            validate(serde_json::from_slice(&bytes)?)
        }).await;
        if let Ok(Ok(value)) = result {
            cache_manifest(&value);
            return Ok(with_status(value, "network"));
        }
        fallback_manifest(cached_manifest())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bundled_catalog_contains_uninstalled_versions_with_official_download_urls() {
        let value = validate(
            serde_json::from_str(include_str!("../../embedded/version_manifest_v2.json")).unwrap(),
        )
        .unwrap();
        assert!(value["versions"].as_array().unwrap().len() > 800);
        assert!(value["versions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["id"] == "1.21.1"));
    }
    #[test]
    fn rejects_malformed_or_untrusted_catalogs() {
        let value: serde_json::Value =
            serde_json::from_str(include_str!("../../embedded/version_manifest_v2.json")).unwrap();
        for url in [
            "https://evil.test/version.json",
            "http://piston-meta.mojang.com/a",
            "https://user@piston-meta.mojang.com/a",
        ] {
            let mut bad = value.clone();
            bad["versions"][0]["url"] = url.into();
            assert!(validate(bad).is_err());
        }
        let mut bad = value.clone();
        bad["versions"][0]["sha1"] = "invalid".into();
        assert!(validate(bad).is_err());
        let mut bad = value;
        bad["latest"]["release"] = "missing".into();
        assert!(validate(bad).is_err());
    }
    #[test]
    fn a_blocked_first_boot_keeps_the_full_catalog_and_a_saved_catalog_has_priority() {
        let bundled = fallback_manifest(None).unwrap();
        assert_eq!(bundled["_catalog_source"], "bundled");
        assert!(bundled["versions"].as_array().unwrap().len() > 800);
        let cached = fallback_manifest(Some(bundled.clone())).unwrap();
        assert_eq!(cached["_catalog_source"], "cache");
        assert_eq!(cached["versions"], bundled["versions"]);
    }
}
