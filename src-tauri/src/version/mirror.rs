//! Route official game resources through the private rclone/Drive backend.
//! The client retains original metadata URLs and SHA1 checks. It never stores
//! Google credentials or requires the player to sign in to Google.
use crate::error::LauncherError;

pub const ORIGIN: &str = "https://download.chillpaiper.ru";
pub const UPSTREAM_HOSTS: &[&str] = &[
    "launchermeta.mojang.com",
    "piston-meta.mojang.com",
    "piston-data.mojang.com",
    "launcher.mojang.com",
    "libraries.minecraft.net",
    "resources.download.minecraft.net",
    "meta.fabricmc.net",
    "maven.fabricmc.net",
    "maven.neoforged.net",
    "maven.minecraftforge.net",
    "files.minecraftforge.net",
    "optifine.net",
];

pub fn transport_url(raw: &str) -> Result<reqwest::Url, LauncherError> {
    let source = reqwest::Url::parse(raw)
        .map_err(|_| LauncherError::Download("Invalid download URL".into()))?;
    if source.scheme() != "https"
        || !source.username().is_empty()
        || source.password().is_some()
        || source.port().is_some_and(|port| port != 443)
        || source.fragment().is_some()
        || !source
            .host_str()
            .is_some_and(|host| UPSTREAM_HOSTS.contains(&host))
    {
        return Err(LauncherError::Download("Untrusted download origin".into()));
    }
    let mut transport = reqwest::Url::parse(&format!("{ORIGIN}/mirror/v1/fast"))
        .map_err(|_| LauncherError::Download("Invalid Drive gateway URL".into()))?;
    transport.query_pairs_mut().append_pair("url", source.as_str());
    Ok(transport)
}

#[tauri::command]
pub async fn fetch_loader_availability(mc_version: String) -> Result<serde_json::Value, String> {
    super::validate_version_component(&mc_version, "Minecraft version", 64)
        .map_err(|e| e.to_string())?;
    let mut url =
        reqwest::Url::parse(&format!("{ORIGIN}/mirror/v1/loaders")).map_err(|e| e.to_string())?;
    url.query_pairs_mut().append_pair("version", &mc_version);
    let client = reqwest::Client::builder()
        .user_agent("ChillLauncher/1.7.3")
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(60))
        .build()
        .map_err(|e| e.to_string())?;
    let mut response = client.get(url).send().await.map_err(|e| e.to_string())?;
    if !response.status().is_success() || response.content_length().is_some_and(|n| n > 64 * 1024) {
        return Err("Каталог совместимых загрузчиков недоступен".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
        if bytes.len() + chunk.len() > 64 * 1024 {
            return Err("Каталог загрузчиков слишком большой".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    if value["minecraft"].as_str() != Some(&mc_version) || !value["loaders"].is_object() {
        return Err("Каталог загрузчиков относится к другой версии".into());
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn drive_route_retains_original_source_identity() {
        let original = "https://piston-data.mojang.com/v1/objects/abc/client.jar";
        let result = transport_url(original).unwrap();
        assert_eq!(result.host_str(), Some("download.chillpaiper.ru"));
        assert_eq!(result.path(), "/mirror/v1/fast");
        assert_eq!(result.query_pairs().find(|(key, _)| key == "url").unwrap().1, original);
    }
    #[test]
    fn refuses_proxy_abuse_and_insecure_sources() {
        for url in [
            "http://piston-data.mojang.com/a",
            "https://evil.test/a",
            "https://piston-data.mojang.com.evil.test/a",
            "https://user@piston-data.mojang.com/a",
            "https://piston-data.mojang.com:8443/a",
            "https://127.0.0.1/a",
            "https://piston-data.mojang.com/a#x",
        ] {
            assert!(transport_url(url).is_err(), "{url}");
        }
    }
}
