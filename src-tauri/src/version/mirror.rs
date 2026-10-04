//! Preferred download sources with bounded failover. Resource identity always
//! remains the official URL; existing SHA1 checks do not depend on the transport.
use crate::error::LauncherError;
use futures::{stream::FuturesUnordered, StreamExt};
use std::sync::{
    atomic::{AtomicU8, Ordering},
    Arc, OnceLock,
};
use std::time::Duration;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadSource {
    Auto,
    Official,
    Drive,
    Vps,
    Bmclapi,
}

impl DownloadSource {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "auto" => Some(Self::Auto),
            "official" => Some(Self::Official),
            "drive" => Some(Self::Drive),
            "vps" => Some(Self::Vps),
            "bmclapi" => Some(Self::Bmclapi),
            _ => None,
        }
    }
}
static PREFERRED: AtomicU8 = AtomicU8::new(0);

pub fn preferred_source() -> DownloadSource {
    match PREFERRED.load(Ordering::Relaxed) {
        1 => DownloadSource::Official,
        2 => DownloadSource::Drive,
        3 => DownloadSource::Vps,
        4 => DownloadSource::Bmclapi,
        _ => DownloadSource::Auto,
    }
}

#[tauri::command]
pub fn set_download_source(source: String) -> Result<(), String> {
    let value = DownloadSource::parse(&source).ok_or("Unknown download source")?;
    if crate::download::downloader::Downloader::is_installing() {
        return Err("Дождись окончания установки Minecraft перед сменой источника".into());
    }
    PREFERRED.store(value as u8, Ordering::Relaxed);
    Ok(())
}

fn official_url(raw: &str) -> Result<reqwest::Url, LauncherError> {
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
    Ok(source)
}

fn gateway(source: &reqwest::Url, route: &str) -> Result<reqwest::Url, LauncherError> {
    let mut transport = reqwest::Url::parse(&format!("{ORIGIN}/mirror/v1/{route}"))
        .map_err(|_| LauncherError::Download("Invalid Drive gateway URL".into()))?;
    transport
        .query_pairs_mut()
        .append_pair("url", source.as_str());
    Ok(transport)
}

fn bmcl_url(source: &reqwest::Url) -> Option<reqwest::Url> {
    let mut target = source.clone();
    target.set_host(Some("bmclapi2.bangbang93.com")).ok()?;
    let path = source.path();
    match source.host_str()? {
        "resources.download.minecraft.net" => target.set_path(&format!("/assets{path}")),
        "libraries.minecraft.net" | "maven.fabricmc.net" | "maven.minecraftforge.net" => {
            target.set_path(&format!("/maven{path}"))
        }
        "maven.neoforged.net" if path.starts_with("/releases/") => {
            target.set_path(&format!("/maven/{}", path.trim_start_matches("/releases/")))
        }
        "files.minecraftforge.net" if path.ends_with("promotions_slim.json") => {
            target.set_path("/forge/promotions_slim.json")
        }
        "files.minecraftforge.net" if path.ends_with(".jar") => target.set_path(&format!(
            "/maven/{}",
            path.trim_start_matches('/').trim_start_matches("maven/")
        )),
        "meta.fabricmc.net" => target.set_path(&format!("/fabric-meta{path}")),
        "launchermeta.mojang.com"
        | "piston-meta.mojang.com"
        | "piston-data.mojang.com"
        | "launcher.mojang.com" => {}
        _ => return None,
    }
    Some(target)
}

pub fn candidates(
    raw: &str,
    preference: DownloadSource,
) -> Result<Vec<reqwest::Url>, LauncherError> {
    let source = official_url(raw)?;
    use DownloadSource::*;
    let order = match preference {
        Official => [Official, Vps, Bmclapi, Drive],
        Drive => [Drive, Vps, Official, Bmclapi],
        Bmclapi => [Bmclapi, Vps, Official, Drive],
        Auto | Vps => [Vps, Official, Bmclapi, Drive],
    };
    let mut result = Vec::new();
    for value in order {
        let url = match value {
            Official => Some(source.clone()),
            Drive => Some(gateway(&source, "drive")?),
            Vps | Auto => Some(gateway(&source, "fast")?),
            Bmclapi => bmcl_url(&source),
        };
        if let Some(url) = url {
            if !result.contains(&url) {
                result.push(url);
            }
        }
    }
    Ok(result)
}

// Legacy callers/tests use the first candidate. All transfers use send() below.
#[cfg(test)]
pub fn transport_url(raw: &str) -> Result<reqwest::Url, LauncherError> {
    Ok(candidates(raw, DownloadSource::Auto)?.remove(0))
}

fn public_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(ip) => {
            let a = ip.octets();
            !ip.is_private()
                && !ip.is_loopback()
                && !ip.is_link_local()
                && !ip.is_multicast()
                && !ip.is_unspecified()
                && a[0] != 0
                && a[0] < 240
                && !(a[0] == 100 && (64..=127).contains(&a[1]))
        }
        std::net::IpAddr::V6(ip) => {
            if let Some(ip) = ip.to_ipv4_mapped() {
                return public_ip(ip.into());
            }
            !ip.is_loopback()
                && !ip.is_unspecified()
                && !ip.is_multicast()
                && ip.segments()[0] & 0xfe00 != 0xfc00
                && ip.segments()[0] & 0xffc0 != 0xfe80
        }
    }
}

struct PublicDns;
impl reqwest::dns::Resolve for PublicDns {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        Box::pin(async move {
            let addresses: Vec<_> = tokio::net::lookup_host((name.as_str(), 443))
                .await?
                .filter(|address| public_ip(address.ip()))
                .collect();
            if addresses.is_empty() {
                return Err(
                    std::io::Error::other("Mirror did not resolve to a public address").into(),
                );
            }
            Ok(Box::new(addresses.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

fn safe_redirect(url: &reqwest::Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && !url.port().is_some_and(|p| p != 443)
        && url.host_str().is_some_and(|host| {
            host != "localhost"
                && host
                    .trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .map_or(true, public_ip)
        })
}

fn community_client() -> Result<&'static reqwest::Client, LauncherError> {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    if let Some(client) = CLIENT.get() {
        return Ok(client);
    }
    let client = reqwest::Client::builder()
        .user_agent("ChillLauncher/1.7.6")
        .no_proxy()
        .dns_resolver(Arc::new(PublicDns))
        .connect_timeout(Duration::from_secs(8))
        .read_timeout(Duration::from_secs(30))
        .timeout(Duration::from_secs(300))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() < 5 && safe_redirect(attempt.url()) {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .build()?;
    let _ = CLIENT.set(client);
    Ok(CLIENT.get().unwrap())
}

pub(crate) async fn send_candidate(
    client: &reqwest::Client,
    url: reqwest::Url,
) -> Result<reqwest::Response, LauncherError> {
    let client = if url.host_str() == Some("bmclapi2.bangbang93.com") {
        community_client()?
    } else {
        client
    };
    tokio::time::timeout(Duration::from_secs(15), client.get(url).send())
        .await
        .map_err(|_| LauncherError::Download("Download source did not respond in time".into()))?
        .map_err(Into::into)
}

pub async fn send(client: &reqwest::Client, raw: &str) -> Result<reqwest::Response, LauncherError> {
    let mut rejected = None;
    for url in candidates(raw, preferred_source())? {
        if let Ok(response) = send_candidate(client, url).await {
            if response.status().is_success() {
                return Ok(response);
            }
            // Preserve a real 404 so the Forge installer can try its legacy coordinates.
            if rejected.is_none() || response.status() == reqwest::StatusCode::NOT_FOUND {
                rejected = Some(response);
            }
        }
    }
    rejected.ok_or_else(|| {
        LauncherError::Download("All download sources are currently unavailable".into())
    })
}

pub(crate) async fn response_bytes(
    response: reqwest::Response,
    limit: u64,
) -> Result<Vec<u8>, LauncherError> {
    if !response.status().is_success() || response.content_length().is_some_and(|n| n > limit) {
        return Err(LauncherError::Download(format!(
            "Metadata source returned HTTP {} or an oversized response",
            response.status()
        )));
    }
    let mut bytes = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        if bytes.len() as u64 + chunk.len() as u64 > limit {
            return Err(LauncherError::Download(
                "Metadata response is too large".into(),
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

pub async fn fetch_json(
    client: &reqwest::Client,
    raw: &str,
    limit: u64,
) -> Result<serde_json::Value, LauncherError> {
    fetch_json_candidates(client, candidates(raw, preferred_source())?, limit).await
}

async fn fetch_json_candidates(
    client: &reqwest::Client,
    urls: Vec<reqwest::Url>,
    limit: u64,
) -> Result<serde_json::Value, LauncherError> {
    let mut pending = FuturesUnordered::new();
    for (index, url) in urls.into_iter().enumerate() {
        pending.push(async move {
            tokio::time::sleep(Duration::from_millis(index as u64 * 350)).await;
            tokio::time::timeout(Duration::from_secs(20), async {
                let bytes = response_bytes(send_candidate(client, url).await?, limit).await?;
                Ok::<_, LauncherError>(serde_json::from_slice(&bytes)?)
            })
            .await
            .ok()?
            .ok()
        });
    }
    while let Some(result) = pending.next().await {
        if let Some(value) = result {
            return Ok(value);
        }
    }
    Err(LauncherError::Download(
        "All metadata sources are currently unavailable".into(),
    ))
}

#[tauri::command]
pub async fn fetch_loader_availability(mc_version: String) -> Result<serde_json::Value, String> {
    super::validate_version_component(&mc_version, "Minecraft version", 64)
        .map_err(|e| e.to_string())?;
    if let Ok(Ok(value)) =
        tokio::time::timeout(Duration::from_secs(10), gateway_loader_catalog(&mc_version)).await
    {
        return Ok(value);
    }
    // A region that cannot reach our domain can still use independent official
    // or BMCLAPI metadata. Never infer support from the Minecraft version alone.
    let (fabric, forge, neo) = tokio::join!(
        tokio::time::timeout(
            Duration::from_secs(20),
            super::fabric::fetch_fabric_versions(&mc_version)
        ),
        tokio::time::timeout(
            Duration::from_secs(20),
            super::forge::fetch_forge_versions(&mc_version)
        ),
        tokio::time::timeout(
            Duration::from_secs(20),
            super::neoforge::fetch_neoforge_versions(&mc_version)
        ),
    );
    let mut loaders = serde_json::json!({"vanilla":{"version":mc_version}});
    for (key, result) in [("fabric", fabric), ("forge", forge), ("neoforge", neo)] {
        if key == "neoforge" && mc_version == "1.20.1" {
            continue;
        }
        if let Ok(Ok(value)) = result {
            let version = if key == "fabric" {
                value[0]["loader"]["version"].as_str()
            } else {
                value[0].as_str()
            };
            if let Some(version) =
                version.filter(|v| super::validate_version_component(v, "loader", 128).is_ok())
            {
                loaders[key] = serde_json::json!({"version":version});
            }
        }
    }
    Ok(
        serde_json::json!({"minecraft":mc_version,"loaders":loaders,"_catalog_source":"independent"}),
    )
}

async fn gateway_loader_catalog(mc_version: &str) -> Result<serde_json::Value, String> {
    super::validate_version_component(&mc_version, "Minecraft version", 64)
        .map_err(|e| e.to_string())?;
    let mut url =
        reqwest::Url::parse(&format!("{ORIGIN}/mirror/v1/loaders")).map_err(|e| e.to_string())?;
    url.query_pairs_mut().append_pair("version", mc_version);
    let client = reqwest::Client::builder()
        .user_agent("ChillLauncher/1.7.6")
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
    if value["minecraft"].as_str() != Some(mc_version) || !value["loaders"].is_object() {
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
        assert_eq!(
            result
                .query_pairs()
                .find(|(key, _)| key == "url")
                .unwrap()
                .1,
            original
        );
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
    #[test]
    fn each_preference_routes_to_its_actual_first_source() {
        let raw = "https://launchermeta.mojang.com/mc/game/version_manifest_v2.json";
        for (value, host, path) in [
            (
                DownloadSource::Official,
                "launchermeta.mojang.com",
                "/mc/game/version_manifest_v2.json",
            ),
            (
                DownloadSource::Drive,
                "download.chillpaiper.ru",
                "/mirror/v1/drive",
            ),
            (
                DownloadSource::Vps,
                "download.chillpaiper.ru",
                "/mirror/v1/fast",
            ),
            (
                DownloadSource::Bmclapi,
                "bmclapi2.bangbang93.com",
                "/mc/game/version_manifest_v2.json",
            ),
        ] {
            let urls = candidates(raw, value).unwrap();
            assert_eq!(urls[0].host_str(), Some(host));
            assert_eq!(urls[0].path(), path);
            assert_eq!(urls.len(), 4);
        }
        assert!(DownloadSource::parse("https://untrusted.test/").is_none());
    }
    #[test]
    fn bmcl_maps_assets_and_maven_without_changing_official_resource_identity() {
        for (raw, path) in [
            (
                "https://resources.download.minecraft.net/ab/abcdef",
                "/assets/ab/abcdef",
            ),
            (
                "https://libraries.minecraft.net/group/file.jar",
                "/maven/group/file.jar",
            ),
            (
                "https://maven.neoforged.net/releases/net/neoforged/a.jar",
                "/maven/net/neoforged/a.jar",
            ),
        ] {
            assert_eq!(
                candidates(raw, DownloadSource::Bmclapi).unwrap()[0].path(),
                path
            );
        }
        let unsupported =
            candidates("https://optifine.net/downloads", DownloadSource::Bmclapi).unwrap();
        assert_eq!(unsupported[0].host_str(), Some("download.chillpaiper.ru"));
    }
    #[test]
    fn community_redirects_cannot_reach_private_networks_or_downgrade_https() {
        for ip in [
            "127.0.0.1",
            "192.168.1.1",
            "10.10.0.1",
            "100.64.0.1",
            "::1",
            "::ffff:127.0.0.1",
            "fd00::1",
            "fe80::1",
        ] {
            assert!(!public_ip(ip.parse().unwrap()), "{ip}");
        }
        assert!(public_ip("8.8.8.8".parse().unwrap()));
        for raw in [
            "http://cdn.test/a",
            "https://user@cdn.test/a",
            "https://127.0.0.1/a",
            "https://[::1]/a",
            "https://[::ffff:127.0.0.1]/a",
            "https://cdn.test:8443/a",
        ] {
            assert!(!safe_redirect(&reqwest::Url::parse(raw).unwrap()));
        }
    }
    #[tokio::test]
    async fn bad_json_and_oversized_bodies_fail_over_to_an_independent_source() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let task = tokio::spawn(async move {
            for body in [
                "<html>blocked</html>",
                "1234567890123456789012345678901234567890123456789012345678901234567890",
                "{\"ok\":true}",
            ] {
                let (mut socket, _) = server.accept().await.unwrap();
                let mut buffer = [0; 4096];
                let _ = socket.read(&mut buffer).await.unwrap();
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
            }
        });
        let urls = (0..3)
            .map(|n| reqwest::Url::parse(&format!("http://{address}/{n}")).unwrap())
            .collect();
        let value = fetch_json_candidates(
            &reqwest::Client::builder().no_proxy().build().unwrap(),
            urls,
            64,
        )
        .await
        .unwrap();
        assert_eq!(value["ok"], true);
        task.await.unwrap();
    }
}
