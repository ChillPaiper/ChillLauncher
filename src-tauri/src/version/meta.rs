/// Fetches and parses the per-version metadata JSON from Mojang.
/// This JSON contains download links for client.jar, libraries, and assets.

use crate::error::LauncherError;

pub struct VersionMeta;

impl VersionMeta {
    pub async fn fetch(version_id: &str, url: &str) -> Result<serde_json::Value, LauncherError> {
        let _ = version_id; // Reserved for future caching
        let client = reqwest::Client::new();
        let meta: serde_json::Value = client.get(url).send().await?.json().await?;
        Ok(meta)
    }
}
