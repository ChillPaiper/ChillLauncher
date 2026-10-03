/// Fabric mod loader version fetching.
/// API: https://meta.fabricmc.net/v2/versions/loader/<mc_version>
use crate::error::LauncherError;

use super::{fetch_json_limited, validate_version_component};

const FABRIC_META: &str = "https://meta.fabricmc.net/v2/versions/loader";
const FABRIC_HOSTS: &[&str] = &["meta.fabricmc.net"];
const MAX_FABRIC_METADATA_SIZE: u64 = 8 * 1024 * 1024;

pub async fn fetch_fabric_versions(mc_version: &str) -> Result<serde_json::Value, LauncherError> {
    validate_version_component(mc_version, "Minecraft version", 64)?;
    let url = format!("{}/{}", FABRIC_META, mc_version);
    fetch_json_limited(&url, FABRIC_HOSTS, MAX_FABRIC_METADATA_SIZE).await
}

pub async fn fetch_fabric_profile(
    mc_version: &str,
    loader_version: &str,
) -> Result<serde_json::Value, LauncherError> {
    validate_version_component(mc_version, "Minecraft version", 64)?;
    validate_version_component(loader_version, "Fabric loader version", 128)?;
    let url = format!(
        "{}/{}/{}/profile/json",
        FABRIC_META, mc_version, loader_version
    );
    fetch_json_limited(&url, FABRIC_HOSTS, MAX_FABRIC_METADATA_SIZE).await
}
