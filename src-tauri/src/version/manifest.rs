/// Fetches and parses the Mojang version manifest.
/// URL: https://launchermeta.mojang.com/mc/game/version_manifest_v2.json

use serde::{Deserialize, Serialize};
use crate::error::LauncherError;

const MANIFEST_URL: &str = "https://launchermeta.mojang.com/mc/game/version_manifest_v2.json";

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
        let client = reqwest::Client::new();
        let manifest: VersionManifestData = client
            .get(MANIFEST_URL)
            .send()
            .await?
            .json()
            .await?;

        Ok(serde_json::to_value(manifest)?)
    }
}
