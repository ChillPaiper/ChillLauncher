//! Official origins, direct or through the GUST-compatible WISP tunnel.
use crate::error::LauncherError;
use futures::StreamExt;
use std::time::Duration;

pub const UPSTREAM_HOSTS: &[&str] = &[
    "launchermeta.mojang.com", "piston-meta.mojang.com", "piston-data.mojang.com",
    "launcher.mojang.com", "libraries.minecraft.net", "resources.download.minecraft.net",
    "meta.fabricmc.net", "maven.fabricmc.net", "maven.neoforged.net",
    "maven.minecraftforge.net", "files.minecraftforge.net", "optifine.net",
];

pub(crate) fn official_url(raw: &str) -> Result<reqwest::Url, LauncherError> {
    let url = reqwest::Url::parse(raw).map_err(|_| LauncherError::Download("Invalid download URL".into()))?;
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some()
        || url.port().is_some_and(|port| port != 443) || url.fragment().is_some()
        || !url.host_str().is_some_and(|host| UPSTREAM_HOSTS.contains(&host))
    { return Err(LauncherError::Download("Untrusted official download origin".into())); }
    Ok(url)
}

pub async fn send(client: &reqwest::Client, raw: &str) -> Result<reqwest::Response, LauncherError> {
    let url = official_url(raw)?;
    if super::gust::enabled() {
        super::gust::client().await?.get(url).send().await.map_err(|error| {
            LauncherError::Download(format!("GUST/WISP: не удалось скачать файл через прокси. Проверь адрес и доступность WISP-сервера: {error}"))
        })
    } else { Ok(client.get(url).send().await?) }
}

pub(crate) async fn response_bytes(response: reqwest::Response, limit: u64) -> Result<Vec<u8>, LauncherError> {
    let response = response.error_for_status()?;
    if response.content_length().is_some_and(|length| length > limit) {
        return Err(LauncherError::Download("Metadata response is too large".into()));
    }
    let mut bytes = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        if bytes.len() as u64 + chunk.len() as u64 > limit {
            return Err(LauncherError::Download("Metadata response is too large".into()));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

pub async fn fetch_json(client: &reqwest::Client, raw: &str, limit: u64) -> Result<serde_json::Value, LauncherError> {
    use crate::download::downloader::{is_transient, retry_delay};
    let mut attempt = 1;
    loop {
        let result = async { response_bytes(send(client, raw).await?, limit).await }.await;
        match result {
            Ok(bytes) => return Ok(serde_json::from_slice(&bytes)?),
            Err(error) if attempt < 3 && is_transient(&error) => {
                tokio::time::sleep(retry_delay(attempt)).await;
                attempt += 1;
            }
            Err(error) => return Err(error),
        }
    }
}

#[tauri::command]
pub async fn fetch_loader_availability(mc_version: String) -> Result<serde_json::Value, String> {
    super::validate_version_component(&mc_version, "Minecraft version", 64).map_err(|e| e.to_string())?;
    // Compatibility metadata is separate from download transports and never supplies mirrored files.
    if let Ok(Ok(value)) = tokio::time::timeout(Duration::from_secs(8), loader_catalog(&mc_version)).await { return Ok(value); }
    let timeout = Duration::from_secs(if super::gust::enabled() { 90 } else { 20 });
    let (fabric, forge, neo) = tokio::join!(
        tokio::time::timeout(timeout, super::fabric::fetch_fabric_versions(&mc_version)),
        tokio::time::timeout(timeout, super::forge::fetch_forge_versions(&mc_version)),
        tokio::time::timeout(timeout, super::neoforge::fetch_neoforge_versions(&mc_version)),
    );
    let mut loaders = serde_json::json!({"vanilla":{"version":mc_version}});
    for (key, result) in [("fabric", fabric), ("forge", forge), ("neoforge", neo)] {
        if key == "neoforge" && mc_version == "1.20.1" { continue; }
        if let Ok(Ok(value)) = result {
            let version = if key == "fabric" { value[0]["loader"]["version"].as_str() } else { value[0].as_str() };
            if let Some(version) = version.filter(|v| super::validate_version_component(v, "loader", 128).is_ok()) {
                loaders[key] = serde_json::json!({"version":version});
            }
        }
    }
    Ok(serde_json::json!({"minecraft":mc_version,"loaders":loaders,"_catalog_source":"official"}))
}

async fn loader_catalog(mc_version: &str) -> Result<serde_json::Value, String> {
    let mut url = reqwest::Url::parse("https://download.chillpaiper.ru/mirror/v1/loaders").map_err(|e| e.to_string())?;
    url.query_pairs_mut().append_pair("version", mc_version);
    let client = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(8)).build().map_err(|e| e.to_string())?;
    let response = client.get(url).send().await.map_err(|e| e.to_string())?;
    let bytes = response_bytes(response, 64 * 1024).await.map_err(|e| e.to_string())?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    if value["minecraft"].as_str() != Some(mc_version) || !value["loaders"].is_object() {
        return Err("Каталог загрузчиков относится к другой версии".into());
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeps_official_origins_and_rejects_old_mirrors() {
        let url = "https://piston-data.mojang.com/v1/objects/abc/client.jar";
        assert_eq!(official_url(url).unwrap().as_str(), url);
        for bad in [
            "https://bmclapi2.bangbang93.com/a", "https://download.chillpaiper.ru/mirror/v1/fast?url=x",
            "http://piston-data.mojang.com/a", "https://evil.test/a", "https://piston-data.mojang.com.evil.test/a",
            "https://user@piston-data.mojang.com/a", "https://piston-data.mojang.com:8443/a",
            "https://127.0.0.1/a", "https://piston-data.mojang.com/a#x",
        ] { assert!(official_url(bad).is_err(), "{bad}"); }
    }
}
