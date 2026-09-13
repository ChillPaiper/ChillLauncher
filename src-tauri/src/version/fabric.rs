/// Fabric mod loader version fetching.
/// API: https://meta.fabricmc.net/v2/versions/loader/<mc_version>

use crate::error::LauncherError;

const FABRIC_META: &str = "https://meta.fabricmc.net/v2/versions/loader";

pub async fn fetch_fabric_versions(mc_version: &str) -> Result<serde_json::Value, LauncherError> {
    let client = reqwest::Client::new();
    let url = format!("{}/{}", FABRIC_META, mc_version);
    let resp: serde_json::Value = client.get(&url).send().await?.json().await?;
    Ok(resp)
}

pub async fn fetch_fabric_profile(mc_version: &str, loader_version: &str) -> Result<serde_json::Value, LauncherError> {
    let client = reqwest::Client::new();
    let url = format!(
        "{}/{}/{}/profile/json",
        FABRIC_META, mc_version, loader_version
    );
    let resp: serde_json::Value = client.get(&url).send().await?.json().await?;
    Ok(resp)
}
