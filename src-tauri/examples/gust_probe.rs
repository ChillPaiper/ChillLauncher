//! Downloads real Minecraft files through the GUST/WISP relay the way the launcher does.
//! cargo run --example gust_probe -- [wss://relay/] [asset-count]
use craft_launcher_lib::version::{gust, transport};
use futures::StreamExt;
use std::time::Instant;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let endpoint = args.get(1).cloned().unwrap_or_else(|| gust::DEFAULT_ENDPOINT.into());
    let count: usize = args.get(2).and_then(|n| n.parse().ok()).unwrap_or(200);
    gust::set_gust_proxy(true, endpoint.clone())?;
    let client = reqwest::Client::new();
    let start = Instant::now();

    let manifest = transport::fetch_json(&client, "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json", 8 << 20).await?;
    println!("{:>6.1}s manifest: {} versions", start.elapsed().as_secs_f32(), manifest["versions"].as_array().map_or(0, Vec::len));
    let url = manifest["versions"].as_array().unwrap().iter()
        .find(|v| v["id"] == "1.21.1").unwrap()["url"].as_str().unwrap().to_string();
    let meta = transport::fetch_json(&client, &url, 16 << 20).await?;
    let index = transport::fetch_json(&client, meta["assetIndex"]["url"].as_str().unwrap(), 16 << 20).await?;
    let objects: Vec<String> = index["objects"].as_object().unwrap().values()
        .map(|o| o["hash"].as_str().unwrap().to_string()).take(count).collect();
    println!("{:>6.1}s version meta + asset index, fetching {} assets with 8 in parallel", start.elapsed().as_secs_f32(), objects.len());

    let results: Vec<Result<usize, String>> = futures::stream::iter(objects.into_iter().map(|hash| {
        let client = client.clone();
        async move {
            let url = format!("https://resources.download.minecraft.net/{}/{}", &hash[..2], hash);
            let response = transport::send(&client, &url).await.map_err(|e| e.to_string())?;
            let status = response.status();
            let bytes = response.bytes().await.map_err(|e| format!("body: {e}"))?;
            if !status.is_success() { return Err(format!("HTTP {status}")); }
            Ok(bytes.len())
        }
    })).buffer_unordered(8).collect().await;
    let ok = results.iter().filter(|r| r.is_ok()).count();
    let bytes: usize = results.iter().filter_map(|r| r.as_ref().ok()).sum();
    println!("{:>6.1}s assets ok {}/{} ({} KB)", start.elapsed().as_secs_f32(), ok, results.len(), bytes / 1024);
    for error in results.iter().filter_map(|r| r.as_ref().err()).take(5) { println!("  error: {error}"); }

    let jar = meta["downloads"]["client"]["url"].as_str().unwrap();
    let response = transport::send(&client, jar).await?;
    let size = response.bytes().await?.len();
    println!("{:>6.1}s client.jar {} MB", start.elapsed().as_secs_f32(), size >> 20);
    Ok(())
}
