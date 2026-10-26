//! Native WISP v1 transport, interoperable with the relay used by GUST.
//! Independent implementation of the protocol specification by ading2210:
//! https://github.com/MercuryWorkshop/wisp-protocol/blob/v1/protocol.md
//! The relay carries encrypted TCP bytes; reqwest verifies the origin's TLS certificate.
use futures::{SinkExt, StreamExt};
use std::{io, sync::{OnceLock, RwLock}, time::Duration};
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::{TcpListener, TcpStream}, sync::OnceCell};
use tokio_tungstenite::tungstenite::{Message, protocol::WebSocketConfig};

pub const DEFAULT_ENDPOINT: &str = "wss://wisp.mercurywork.shop/";

#[derive(Clone)]
struct Settings { enabled: bool, endpoint: String }
fn settings() -> &'static RwLock<Settings> {
    static SETTINGS: OnceLock<RwLock<Settings>> = OnceLock::new();
    SETTINGS.get_or_init(|| RwLock::new(Settings { enabled: false, endpoint: DEFAULT_ENDPOINT.into() }))
}
pub fn enabled() -> bool { settings().read().unwrap().enabled }

pub fn validate_endpoint(raw: &str) -> Result<String, String> {
    let url = reqwest::Url::parse(raw.trim()).map_err(|_| "Неверный адрес WISP-сервера")?;
    if url.scheme() != "wss" || url.host_str().is_none() || !url.username().is_empty()
        || url.password().is_some() || url.fragment().is_some() || url.query().is_some()
        || url.port().is_some_and(|port| port != 443) || !url.path().ends_with('/')
        || url.host_str().is_some_and(|host| host == "localhost" || host.trim_matches(['[', ']']).parse::<std::net::IpAddr>().is_ok())
        || raw.len() > 2048
    {
        return Err("Укажи адрес WISP-сервера вида wss://example.com/wisp/".into());
    }
    Ok(url.to_string())
}

#[tauri::command]
pub fn set_gust_proxy(enabled: bool, endpoint: String) -> Result<(), String> {
    let endpoint = validate_endpoint(&endpoint)?;
    if crate::download::downloader::Downloader::is_installing() {
        return Err("Дождись окончания установки Minecraft перед сменой прокси".into());
    }
    *settings().write().unwrap() = Settings { enabled, endpoint };
    Ok(())
}

pub async fn client() -> Result<&'static reqwest::Client, crate::error::LauncherError> {
    static CLIENT: OnceCell<reqwest::Client> = OnceCell::const_new();
    CLIENT.get_or_try_init(|| async {
        // Loopback only. SOCKS requests are limited to official download hosts and port 443.
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let proxy = reqwest::Proxy::all(format!("socks5h://{address}"))?;
        let client = reqwest::Client::builder()
            .user_agent(concat!("ChillLauncher/", env!("CARGO_PKG_VERSION")))
            .proxy(proxy)
            .connect_timeout(Duration::from_secs(60))
            .read_timeout(Duration::from_secs(120))
            .timeout(Duration::from_secs(3600))
            .pool_max_idle_per_host(4)
            .pool_idle_timeout(Duration::from_secs(20))
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                if attempt.previous().len() < 5 && super::transport::official_url(attempt.url().as_str()).is_ok() {
                    attempt.follow()
                } else { attempt.stop() }
            }))
            .build()?;
        tokio::spawn(async move {
            // A hard bound also prevents other local processes exhausting the relay.
            let slots = std::sync::Arc::new(tokio::sync::Semaphore::new(16));
            while let Ok((socket, _)) = listener.accept().await {
                let slots = slots.clone();
                tokio::spawn(async move {
                    // Queue extra connections instead of dropping them: idle pooled
                    // connections release their slot within the pool idle timeout.
                    let Ok(Ok(_permit)) = tokio::time::timeout(Duration::from_secs(60), slots.acquire_owned()).await else { return };
                    let endpoint = settings().read().unwrap().endpoint.clone();
                    let _ = tokio::time::timeout(Duration::from_secs(3600), serve(socket, &endpoint)).await;
                });
            }
        });
        Ok(client)
    }).await
}

fn invalid(message: &str) -> io::Error { io::Error::new(io::ErrorKind::InvalidData, message) }
fn packet(kind: u8, id: u32, payload: &[u8]) -> Message {
    let mut bytes = vec![kind];
    bytes.extend(id.to_le_bytes());
    bytes.extend(payload);
    Message::Binary(bytes.into())
}
fn parse_packet(data: &[u8]) -> io::Result<(u8, u32, &[u8])> {
    if data.len() < 5 { return Err(invalid("Truncated WISP packet")); }
    Ok((data[0], u32::from_le_bytes(data[1..5].try_into().unwrap()), &data[5..]))
}
fn credit(payload: &[u8]) -> io::Result<u32> {
    let bytes: [u8; 4] = payload.try_into().map_err(|_| invalid("Invalid WISP flow control"))?;
    let value = u32::from_le_bytes(bytes);
    if value > 1_000_000 { return Err(invalid("Invalid WISP buffer size")); }
    Ok(value)
}

async fn socks_destination(socket: &mut TcpStream) -> io::Result<String> {
    if socket.read_u8().await? != 5 { return Err(invalid("SOCKS5 required")); }
    let count = socket.read_u8().await?;
    if count == 0 || count > 32 { return Err(invalid("Invalid SOCKS methods")); }
    let mut methods = vec![0; count as usize];
    socket.read_exact(&mut methods).await?;
    if !methods.contains(&0) { socket.write_all(&[5, 255]).await?; return Err(invalid("Unsupported SOCKS auth")); }
    socket.write_all(&[5, 0]).await?;
    let mut header = [0; 4];
    socket.read_exact(&mut header).await?;
    if header != [5, 1, 0, 3] { return Err(invalid("Only domain SOCKS CONNECT is supported")); }
    let length = socket.read_u8().await?;
    let mut domain = vec![0; length as usize];
    socket.read_exact(&mut domain).await?;
    let host = String::from_utf8(domain).map_err(|_| invalid("Invalid SOCKS hostname"))?;
    let port = socket.read_u16().await?;
    if port != 443 || !super::transport::UPSTREAM_HOSTS.contains(&host.as_str()) {
        socket.write_all(&[5, 2, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
        return Err(invalid("Only official Minecraft download hosts are allowed"));
    }
    Ok(host)
}

async fn serve(mut socket: TcpStream, endpoint: &str) -> io::Result<()> {
    // Dependencies enable both rustls backends. Choose one before the first
    // WSS connection, independently of whether rooms have ever been opened.
    let _ = rustls::crypto::ring::default_provider().install_default();
    let host = tokio::time::timeout(Duration::from_secs(15), socks_destination(&mut socket)).await
        .map_err(|_| invalid("SOCKS handshake timed out"))??;
    socket.set_nodelay(true)?;
    let config = WebSocketConfig::default().max_message_size(Some(1024 * 1024)).max_frame_size(Some(1024 * 1024));
    let (mut ws, _) = tokio::time::timeout(Duration::from_secs(30),
        tokio_tungstenite::connect_async_with_config(endpoint, Some(config), false)).await
        .map_err(|_| invalid("WISP connection timed out"))?
        .map_err(io::Error::other)?;
    let mut remaining = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            match ws.next().await {
                Some(Ok(Message::Binary(data))) => {
                    let (kind, id, payload) = parse_packet(&data)?;
                    if kind != 3 || id != 0 { return Err(invalid("WISP v1 handshake required")); }
                    return credit(payload);
                },
                Some(Ok(Message::Ping(data))) => ws.send(Message::Pong(data)).await.map_err(io::Error::other)?,
                _ => return Err(invalid("WISP handshake failed")),
            }
        }
    }).await.map_err(|_| invalid("WISP handshake timed out"))??;
    let mut connect = vec![1]; // TCP, destination port is little-endian.
    connect.extend(443u16.to_le_bytes());
    connect.extend(host.as_bytes());
    ws.send(packet(1, 1, &connect)).await.map_err(io::Error::other)?;
    socket.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
    let mut buffer = [0; 16 * 1024];
    loop {
        tokio::select! {
            received = socket.read(&mut buffer), if remaining > 0 => {
                let length = received?;
                if length == 0 { let _ = ws.send(packet(4, 1, &[2])).await; break; }
                ws.send(packet(2, 1, &buffer[..length])).await.map_err(io::Error::other)?;
                remaining -= 1;
            },
            message = ws.next() => match message {
                Some(Ok(Message::Binary(data))) => {
                    let (kind, id, payload) = parse_packet(&data)?;
                    if kind == 4 && id == 0 { return Err(invalid("WISP relay closed the session")); }
                    if id != 1 { continue; }
                    match kind {
                        2 => socket.write_all(payload).await?,
                        3 => remaining = credit(payload)?,
                        4 => break,
                        _ => return Err(invalid("Unexpected WISP packet")),
                    }
                },
                Some(Ok(Message::Ping(data))) => ws.send(Message::Pong(data)).await.map_err(io::Error::other)?,
                Some(Ok(Message::Pong(_))) => {},
                Some(Ok(Message::Close(_))) | None => break,
                Some(Err(error)) => return Err(io::Error::other(error)),
                _ => return Err(invalid("Unexpected WISP message")),
            }
        }
    }
    socket.shutdown().await?;
    let _ = ws.close(None).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_relay_settings_and_frames() {
        assert_eq!(validate_endpoint(DEFAULT_ENDPOINT).unwrap(), DEFAULT_ENDPOINT);
        for bad in ["ws://example.com/", "wss://user@example.com/", "wss://localhost/", "wss://127.0.0.1/", "wss://example.com:8080/", "wss://example.com/wisp", "wss://example.com/?secret=x"] {
            assert!(validate_endpoint(bad).is_err(), "{bad}");
        }
        assert!(parse_packet(&[1, 2]).is_err());
        assert_eq!(credit(&127u32.to_le_bytes()).unwrap(), 127);
        assert!(credit(&[1]).is_err());
    }
    #[tokio::test]
    async fn relays_binary_data_and_waits_for_flow_control() {
        let ws_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("ws://{}/", ws_listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (tcp, _) = ws_listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            ws.send(packet(3, 0, &0u32.to_le_bytes())).await.unwrap();
            let Message::Binary(connect) = ws.next().await.unwrap().unwrap() else { panic!("Expected CONNECT") };
            let (kind, id, target) = parse_packet(&connect).unwrap();
            assert_eq!((kind, id), (1, 1));
            assert_eq!(&target[..3], &[1, 187, 1]);
            assert_eq!(&target[3..], b"piston-data.mojang.com");
            assert!(tokio::time::timeout(Duration::from_millis(100), ws.next()).await.is_err());
            ws.send(packet(3, 1, &1u32.to_le_bytes())).await.unwrap();
            let Message::Binary(data) = ws.next().await.unwrap().unwrap() else { panic!("Expected DATA") };
            assert_eq!(parse_packet(&data).unwrap(), (2, 1, &b"encrypted TLS bytes\0\xff"[..]));
            ws.send(packet(2, 1, b"binary response\0\xff")).await.unwrap();
            ws.send(packet(4, 1, &[2])).await.unwrap();
        });
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let relay = tokio::spawn(async move { let (tcp, _) = listener.accept().await.unwrap(); serve(tcp, &endpoint).await.unwrap(); });
        let mut socket = TcpStream::connect(address).await.unwrap();
        socket.write_all(&[5, 1, 0]).await.unwrap();
        let mut method = [0; 2]; socket.read_exact(&mut method).await.unwrap(); assert_eq!(method, [5, 0]);
        let host = b"piston-data.mojang.com";
        let mut request = vec![5, 1, 0, 3, host.len() as u8]; request.extend(host); request.extend(443u16.to_be_bytes());
        socket.write_all(&request).await.unwrap();
        let mut reply = [0; 10]; socket.read_exact(&mut reply).await.unwrap(); assert_eq!(reply[1], 0);
        socket.write_all(b"encrypted TLS bytes\0\xff").await.unwrap();
        let mut response = Vec::new(); socket.read_to_end(&mut response).await.unwrap();
        assert_eq!(response, b"binary response\0\xff"); server.await.unwrap(); relay.await.unwrap();
        // A first GUST connection must initialize TLS without opening a room.
        let _ = rustls::ClientConfig::builder()
            .with_root_certificates(rustls::RootCertStore::empty()).with_no_client_auth();
    }
}
