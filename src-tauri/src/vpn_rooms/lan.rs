//! Minecraft Java shows LAN worlds at the source IP of each discovery packet.
//! Deliver the packet to this PC's LAN listener and accept its game connections
//! only on loopback. Nothing is announced or exposed to the physical LAN.
use serde_json::{json, Value};
use std::{
    io,
    net::{Ipv4Addr, SocketAddrV4},
    time::Duration,
};
use tokio::{
    io::copy_bidirectional,
    net::{TcpListener, TcpSocket, TcpStream, UdpSocket},
    task::{JoinHandle, JoinSet},
    time::{interval, timeout},
};

const LOCAL: Ipv4Addr = Ipv4Addr::LOCALHOST;
const DISCOVERY_PORT: u16 = 4445;
const MAX_CONNECTIONS: usize = 8;

pub(super) struct Discovery {
    profile: String,
    source: Ipv4Addr,
    address: String,
    name: String,
    task: JoinHandle<()>,
}

impl Drop for Discovery {
    fn drop(&mut self) {
        // Dropping the worker's JoinSet also terminates every active stream.
        self.task.abort();
    }
}

fn guest_ip(status: &Value) -> Option<Ipv4Addr> {
    let ip = status["virtualIp"].as_str()?.parse::<Ipv4Addr>().ok()?;
    matches!(ip.octets(), [10, 100, 10, 2..=254]).then_some(ip)
}

fn prepare(status: &Value) -> Option<Discovery> {
    let source = guest_ip(status)?;
    let server = crate::chillserver::checked(status).ok()?;
    let target = server.address.parse::<SocketAddrV4>().ok()?;
    let profile = status["signedProfile"].as_str()?.to_owned();
    let task = start(source, target, &server.name, DISCOVERY_PORT).ok()?;
    Some(Discovery {
        profile,
        source,
        address: server.address,
        name: server.name,
        task,
    })
}

pub(super) fn update(current: &mut Option<Discovery>, status: &mut Value) {
    let guest = status["directOnly"] == true && status["mode"] == "guest";
    let alive = guest
        && matches!(status["state"].as_str(), Some("connected" | "reconnecting"))
        && status["transport"] == "direct"
        && status["directPeers"].as_u64().unwrap_or(0) > 0;
    if !alive {
        *current = None;
        return;
    }
    let source = guest_ip(status);
    let unchanged = current.as_ref().is_some_and(|d| {
        !d.task.is_finished()
            && Some(d.source) == source
            && status["signedProfile"] == d.profile
            && status["localAddress"] == d.address
    });
    if !unchanged {
        *current = prepare(status);
    }
    // A local firewall can block discovery. Quick Play and the VPN address
    // remain usable even when the extra listener cannot be created.
    status["lanDiscovery"] = json!(current.is_some());
    if let Some(discovery) = current {
        status["serverName"] = json!(discovery.name);
    }
}

fn start(
    source: Ipv4Addr,
    target: SocketAddrV4,
    name: &str,
    discovery_port: u16,
) -> io::Result<JoinHandle<()>> {
    let tcp = std::net::TcpListener::bind((LOCAL, 0))?;
    tcp.set_nonblocking(true)?;
    let listener = TcpListener::from_std(tcp)?;
    let port = listener.local_addr()?.port();
    let udp = std::net::UdpSocket::bind((LOCAL, 0))?;
    udp.set_nonblocking(true)?;
    let beacon = UdpSocket::from_std(udp)?;
    let announcement = format!("[MOTD]ChillServer · {name}[/MOTD][AD]{port}[/AD]");
    Ok(tokio::spawn(async move {
        let mut tick = interval(Duration::from_millis(1500));
        let mut streams = JoinSet::new();
        loop {
            tokio::select! {
                _ = tick.tick() => {
                    // The game might not be running yet. Keep announcing.
                    let _ = beacon.send_to(announcement.as_bytes(), (LOCAL, discovery_port)).await;
                }
                result = listener.accept() => match result {
                    Ok((socket, from)) if from.ip().is_loopback() && streams.len() < MAX_CONNECTIONS => {
                        streams.spawn(forward(socket, source, target));
                    }
                    Ok(_) => {}
                    Err(_) => break,
                },
                Some(_) = streams.join_next(), if !streams.is_empty() => {}
            }
        }
    }))
}

async fn forward(mut local: TcpStream, source: Ipv4Addr, target: SocketAddrV4) -> io::Result<()> {
    // Never let an incoming connection choose a destination. Bind to the
    // guest adapter explicitly and use only the verified room's game port.
    let socket = TcpSocket::new_v4()?;
    socket.bind(SocketAddrV4::new(source, 0).into())?;
    let mut game = timeout(Duration::from_secs(8), socket.connect(target.into())).await??;
    game.set_nodelay(true)?;
    local.set_nodelay(true)?;
    copy_bidirectional(&mut local, &mut game).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn only_guest_tun_addresses_are_accepted() {
        for ip in [
            "10.100.10.0",
            "10.100.10.1",
            "10.100.10.255",
            "10.100.11.2",
            "10.10.0.2",
            "127.0.0.1",
        ] {
            assert!(guest_ip(&json!({"virtualIp": ip})).is_none());
        }
        for ip in ["10.100.10.2", "10.100.10.254"] {
            assert_eq!(guest_ip(&json!({"virtualIp": ip})).unwrap().to_string(), ip);
        }
    }

    #[tokio::test]
    async fn signed_direct_sessions_only_and_revocation_on_leave() {
        let profile = chill_core::profile::Profile {
            schema: 1,
            server_id: "1".repeat(32),
            name: "test1".into(),
            minecraft: "1.21.11".into(),
            port: 25565,
            engine: chill_core::Engine::Paper,
            online_mode: true,
            mods: vec![],
        }
        .sign(&[5; 32])
        .unwrap();
        let mut status = json!({
            "mode":"guest", "directOnly":true, "state":"connected", "transport":"probing",
            "directPeers":1, "virtualIp":"10.100.10.9", "localAddress":"10.100.10.1:25565",
            "signedProfile": serde_json::to_string(&profile).unwrap()
        });
        let mut live = None;
        update(&mut live, &mut status);
        assert!(live.is_none());
        status["transport"] = json!("direct");
        update(&mut live, &mut status);
        let task = live.as_ref().unwrap().task.id();
        update(&mut live, &mut status);
        assert_eq!(live.as_ref().unwrap().task.id(), task);
        update(&mut live, &mut json!({"state":"idle"}));
        assert!(live.is_none());
        status["localAddress"] = json!("10.100.10.1:12345");
        update(&mut live, &mut status);
        assert!(live.is_none());
        status["localAddress"] = json!("10.100.10.1:25565");
        status["signedProfile"] = json!("{invalid}");
        update(&mut live, &mut status);
        assert!(live.is_none());
    }

    #[tokio::test]
    async fn local_beacon_reaches_game_and_closes_with_session() {
        timeout(Duration::from_secs(5), async {
            let server = TcpListener::bind((LOCAL, 0)).await.unwrap();
            let target = SocketAddrV4::new(LOCAL, server.local_addr().unwrap().port());
            let java = UdpSocket::bind((LOCAL, 0)).await.unwrap();
            let task = start(LOCAL, target, "test1", java.local_addr().unwrap().port()).unwrap();
            let mut data = [0; 128];
            let (n, from) = java.recv_from(&mut data).await.unwrap();
            assert!(from.ip().is_loopback());
            let port = std::str::from_utf8(&data[..n])
                .unwrap()
                .strip_prefix("[MOTD]ChillServer · test1[/MOTD][AD]")
                .unwrap()
                .strip_suffix("[/AD]")
                .unwrap()
                .parse::<u16>()
                .unwrap();
            let mut client = TcpStream::connect((LOCAL, port)).await.unwrap();
            let (mut game, _) = server.accept().await.unwrap();
            client.write_all(b"ping").await.unwrap();
            game.read_exact(&mut data[..4]).await.unwrap();
            assert_eq!(&data[..4], b"ping");
            game.write_all(b"pong").await.unwrap();
            client.read_exact(&mut data[..4]).await.unwrap();
            assert_eq!(&data[..4], b"pong");
            task.abort();
            let _ = task.await;
            assert!(matches!(client.read(&mut data).await, Ok(0) | Err(_)));
            assert!(TcpStream::connect((LOCAL, port)).await.is_err());
        })
        .await
        .unwrap();
    }
}
