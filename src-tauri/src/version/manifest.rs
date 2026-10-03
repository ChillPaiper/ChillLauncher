/// Fetches and parses the Mojang version manifest.
/// URL: https://launchermeta.mojang.com/mc/game/version_manifest_v2.json
use crate::error::LauncherError;
use serde::{Deserialize, Serialize};

use super::fetch_json_limited;

const MANIFEST_URL: &str = "https://launchermeta.mojang.com/mc/game/version_manifest_v2.json";
const MANIFEST_HOSTS: &[&str] = &["launchermeta.mojang.com", "piston-meta.mojang.com"];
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

impl VersionManifest {
    pub async fn fetch() -> Result<serde_json::Value, LauncherError> {
        let value = fetch_json_limited(MANIFEST_URL, MANIFEST_HOSTS, MAX_MANIFEST_SIZE).await?;
        let manifest: VersionManifestData = serde_json::from_value(value)?;

        Ok(serde_json::to_value(manifest)?)
    }
}
