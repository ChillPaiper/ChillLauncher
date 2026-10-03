/// Fetches and parses the per-version metadata JSON from Mojang.
/// This JSON contains download links for client.jar, libraries, and assets.
use crate::error::LauncherError;
use futures::StreamExt;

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
        let response = client.get(super::mirror::transport_url(parsed.as_str())?).send().await?;
        if !response.status().is_success() {
            return Err(LauncherError::Download(format!(
                "Version metadata request failed with HTTP {}",
                response.status()
            )));
        }
        let mut body = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk?;
            if body.len() as u64 + chunk.len() as u64 > MAX_VERSION_METADATA_SIZE {
                return Err(LauncherError::Download(
                    "Version metadata is too large".to_string(),
                ));
            }
            body.extend_from_slice(&chunk);
        }
        let metadata: serde_json::Value = serde_json::from_slice(&body)?;
        if metadata.get("id").and_then(|id| id.as_str()) != Some(version_id) {
            return Err(LauncherError::Download(
                "Version metadata ID does not match the requested version".to_string(),
            ));
        }
        Ok(metadata)
    }
}
