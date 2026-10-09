/// Fetches and parses the per-version metadata JSON from Mojang.
/// This JSON contains download links for client.jar, libraries, and assets.
use crate::error::LauncherError;

const MAX_VERSION_METADATA_SIZE: u64 = 16 * 1024 * 1024;

pub struct VersionMeta;

impl VersionMeta {
    pub async fn fetch(version_id: &str, url: &str) -> Result<serde_json::Value, LauncherError> {
        super::validate_version_component(version_id, "Minecraft version", 64)?;
        let parsed = reqwest::Url::parse(url)
            .map_err(|_| LauncherError::Download("Invalid version metadata URL".to_string()))?;
        if parsed.scheme() != "https"
            || !matches!(
                parsed.host_str(),
                Some("piston-meta.mojang.com" | "launchermeta.mojang.com")
            )
        {
            return Err(LauncherError::Download(
                "Version metadata must use an official Mojang HTTPS URL".to_string(),
            ));
        }

        let client = reqwest::Client::builder()
            .user_agent("ChillLauncher/1.6.8")
            .connect_timeout(std::time::Duration::from_secs(15))
            .timeout(std::time::Duration::from_secs(60))
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                let url = attempt.url();
                if url.scheme() == "https"
                    && matches!(
                        url.host_str(),
                        Some("piston-meta.mojang.com" | "launchermeta.mojang.com")
                    )
                {
                    attempt.follow()
                } else {
                    attempt.stop()
                }
            }))
            .build()?;
        let metadata =
            super::transport::fetch_json(&client, parsed.as_str(), MAX_VERSION_METADATA_SIZE).await?;
        if metadata.get("id").and_then(|id| id.as_str()) != Some(version_id) {
            return Err(LauncherError::Download(
                "Version metadata ID does not match the requested version".to_string(),
            ));
        }
        Ok(metadata)
    }
}
