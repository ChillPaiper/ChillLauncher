use crate::error::LauncherError;

pub mod fabric;
pub mod forge;
pub mod forgeoptifine;
pub mod gust;
pub mod installed;
pub mod manifest;
pub mod meta;
pub mod transport;
pub mod neoforge;
pub mod optifine;

pub(crate) fn validate_version_component(
    value: &str,
    label: &str,
    max_len: usize,
) -> Result<(), LauncherError> {
    if value.is_empty() || value.len() > max_len || value.trim() != value {
        return Err(LauncherError::Download(format!("Invalid {}", label)));
    }
    if !value.is_ascii()
        || !value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'))
        || !value
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        || !value
            .chars()
            .last()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        || value.contains("..")
    {
        return Err(LauncherError::Download(format!("Invalid {}", label)));
    }
    Ok(())
}

pub(crate) async fn fetch_json_limited(
    url: &str,
    allowed_hosts: &'static [&'static str],
    max_size: u64,
) -> Result<serde_json::Value, LauncherError> {
    let parsed = reqwest::Url::parse(url)
        .map_err(|_| LauncherError::Download("Invalid metadata URL".to_string()))?;
    if parsed.scheme() != "https"
        || !parsed
            .host_str()
            .is_some_and(|host| allowed_hosts.contains(&host))
    {
        return Err(LauncherError::Download(
            "Metadata URL is not an approved HTTPS endpoint".to_string(),
        ));
    }

    let client = reqwest::Client::builder()
        .user_agent("ChillLauncher/1.6.8")
        .connect_timeout(std::time::Duration::from_secs(15))
        .timeout(std::time::Duration::from_secs(60))
        .redirect(reqwest::redirect::Policy::custom(move |attempt| {
            let target = attempt.url();
            if attempt.previous().len() < 5
                && target.scheme() == "https"
                && target
                    .host_str()
                    .is_some_and(|host| allowed_hosts.contains(&host))
            {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .build()?;

    transport::fetch_json(&client, parsed.as_str(), max_size).await
}

#[cfg(test)]
mod tests {
    use super::validate_version_component;

    #[test]
    fn validates_url_safe_version_components() {
        assert!(validate_version_component("1.21.1", "version", 64).is_ok());
        assert!(validate_version_component("21.1.0-beta+build.4", "version", 64).is_ok());
        for invalid in ["", ".", "../evil", "1.0/evil", "1.0?x", " 1.0", "1.0 "] {
            assert!(validate_version_component(invalid, "version", 64).is_err());
        }
    }
}
