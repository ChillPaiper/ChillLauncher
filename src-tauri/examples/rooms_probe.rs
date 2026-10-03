use futures::{SinkExt, StreamExt};
use std::time::{Duration, Instant};
use tokio::time::timeout;
use tokio_tungstenite::{
    connect_async_with_config,
    tungstenite::{protocol::WebSocketConfig, Message},
};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let start = Instant::now();
    let config = WebSocketConfig::default()
        .max_message_size(Some(32 * 1024))
        .max_frame_size(Some(32 * 1024))
        .max_write_buffer_size(1024 * 1024);
    let (mut ws, _) = timeout(
        Duration::from_secs(12),
        connect_async_with_config("wss://rooms.chillpaiper.ru/rooms", Some(config), false),
    )
    .await??;
    println!("connected in {:.1}s", start.elapsed().as_secs_f32());
    ws.send(Message::Text(r#"{"type":"create"}"#.into()))
        .await?;
    let response = timeout(Duration::from_secs(12), ws.next())
        .await?
        .ok_or("server closed websocket")??
        .into_text()?;
    let parsed: serde_json::Value = serde_json::from_str(&response)?;
    println!(
        "response type: {}; code length: {}; elapsed: {:.1}s",
        parsed["type"].as_str().unwrap_or("missing"),
        parsed["code"].as_str().unwrap_or("").len(),
        start.elapsed().as_secs_f32()
    );
    ws.close(None).await?;
    Ok(())
}
