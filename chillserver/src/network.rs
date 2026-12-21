use anyhow::{ensure, Context, Result};
use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::process::Command;

pub fn private(ip: Ipv4Addr) -> bool {
    // Neither ordinary launcher rooms nor dedicated rooms are a home LAN.
    ip.is_private() && !matches!(ip.octets(), [10, 10, 0, _] | [10, 100, 10, _])
}

#[cfg(any(target_os = "linux", test))]
fn valid_room_interface(ifaces: &serde_json::Value) -> bool {
    let dev = &ifaces[0];
    dev["ifname"] == "chillserver0"
        && dev["mtu"] == 1280
        && dev["flags"]
            .as_array()
            .is_some_and(|flags| flags.iter().any(|flag| flag == "UP"))
        && dev["addr_info"].as_array().is_some_and(|addresses| {
            addresses
                .iter()
                .any(|a| a["local"] == crate::model::HOST && a["prefixlen"] == 24)
        })
}

pub fn rooms_ready() -> bool {
    #[cfg(target_os = "linux")]
    {
        std::path::Path::new("/sys/class/net/chillserver0").exists()
            && Command::new("/usr/sbin/ip")
                .args(["-j", "addr", "show", "dev", "chillserver0"])
                .output()
                .ok()
                .filter(|o| o.status.success())
                .and_then(|o| serde_json::from_slice(&o.stdout).ok())
                .is_some_and(|v| valid_room_interface(&v))
    }
    #[cfg(not(target_os = "linux"))]
    false
}

/// Only the dedicated systemd unit has permission to prepare the TUN device.
/// The request is an empty local connection, never data supplied by a player.
pub fn prepare_rooms() -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        use std::{io::Read, os::unix::net::UnixStream, time::Duration};
        if rooms_ready() {
            return Ok(());
        }
        let mut socket = UnixStream::connect("/run/chillserver-rooms.sock")
            .context("Не удалось связаться со службой комнат. Проверь установку ChillServer")?;
        socket.set_read_timeout(Some(Duration::from_secs(15)))?;
        let mut reply = [0; 6];
        let _ = socket.read_exact(&mut reply);
        ensure!(
            std::path::Path::new("/dev/net/tun").exists(),
            "На хосте нет устройства TUN. Для комнат нужна поддержка TUN в системе или у провайдера"
        );
        ensure!(
            rooms_ready(),
            "Не удалось создать сеть комнаты 10.100.10.0/24. Проверь, не занята ли подсеть другим VPN и доступен ли TUN"
        );
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    anyhow::bail!("Комнаты доступны на хосте с Debian")
}
fn source() -> Option<Ipv4Addr> {
    // UDP connect selects a route locally. It sends no datagram.
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if private(ip) => Some(ip),
        _ => None,
    }
}
#[cfg(any(target_os = "linux", test))]
fn lan_address(output: &str, preferred_route: Option<Ipv4Addr>) -> Option<Ipv4Addr> {
    let mut candidates = output.lines().filter_map(|line| {
        let mut fields = line.split_whitespace();
        fields.next()?;
        let name = fields.next()?;
        if [
            "tun",
            "tap",
            "wg",
            "awg",
            "br-",
            "docker",
            "veth",
            "chill",
            "tailscale",
            "zt",
            "vpn",
            "virbr",
        ]
        .iter()
        .any(|prefix| name.starts_with(prefix))
        {
            return None;
        }
        fields
            .find_map(|x| x.split_once('/')?.0.parse::<Ipv4Addr>().ok())
            .filter(|ip| private(*ip))
    });
    let first = candidates.next()?;
    Some(
        preferred_route
            .filter(|ip| candidates.any(|c| c == *ip))
            .unwrap_or(first),
    )
}

pub fn lan(preferred: Option<Ipv4Addr>) -> Result<Ipv4Addr> {
    let ip = preferred
        .or_else(|| {
            let route = source();
            // Full-tunnel VPNs own the default route even while the user is on Ethernet.
            #[cfg(target_os = "linux")]
            if let Ok(out) = Command::new("/usr/sbin/ip")
                .args(["-4", "-o", "addr", "show", "up", "scope", "global"])
                .output()
            {
                if out.status.success() {
                    return lan_address(&String::from_utf8_lossy(&out.stdout), route);
                }
            }
            route
        })
        .context(
            "Нет частного IPv4. Укажи адрес интерфейса через chillctl lan ИМЯ --ip 192.168.1.20",
        )?;
    ensure!(private(ip), "Нужен частный IPv4 интерфейса LAN");
    UdpSocket::bind((ip, 0)).with_context(|| {
        format!("На хосте нет адреса {ip}. Выбери адрес с помощью chillctl lan ИМЯ --ip АДРЕС")
    })?;
    Ok(ip)
}

#[test]
fn vpn_default_route_is_not_the_home_network() {
    let vpn = Some(Ipv4Addr::new(10, 8, 0, 2));
    let home = Some(Ipv4Addr::new(192, 168, 42, 30));
    let interfaces = "4: awg0    inet 10.8.0.2/32 scope global awg0
2: eno1    inet 192.168.42.30/24 scope global eno1";
    assert_eq!(lan_address(interfaces, vpn), home);
    assert_eq!(lan_address(interfaces, home), home);
    assert_eq!(lan_address("4: awg0 inet 10.8.0.2/32", vpn), None);
}

pub struct Announcement {
    socket: UdpSocket,
    text: String,
    last: Option<std::time::Instant>,
}
impl Announcement {
    pub fn new(ip: Ipv4Addr, port: u16, name: &str) -> Result<Self> {
        let socket = UdpSocket::bind((ip, 0))?;
        socket.set_multicast_ttl_v4(1)?;
        socket.set_nonblocking(true)?;
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::AsRawFd;
            let iface = libc::in_addr {
                s_addr: u32::from_ne_bytes(ip.octets()),
            };
            // SAFETY: IP_MULTICAST_IF copies an in_addr while the borrowed socket is alive.
            if unsafe {
                libc::setsockopt(
                    socket.as_raw_fd(),
                    libc::IPPROTO_IP,
                    libc::IP_MULTICAST_IF,
                    std::ptr::from_ref(&iface).cast(),
                    std::mem::size_of_val(&iface) as libc::socklen_t,
                )
            } != 0
            {
                return Err(std::io::Error::last_os_error().into());
            }
        }
        Ok(Self {
            socket,
            text: format!("[MOTD]ChillServer · {name}[/MOTD][AD]{port}[/AD]"),
            last: None,
        })
    }
    pub fn tick(&mut self) {
        if self
            .last
            .is_none_or(|t| t.elapsed() >= std::time::Duration::from_millis(1500))
        {
            self.last = Some(std::time::Instant::now());
            let _ = self
                .socket
                .send_to(self.text.as_bytes(), (Ipv4Addr::new(224, 0, 2, 60), 4445));
        }
    }
}

pub fn cpu_count() -> usize {
    std::thread::available_parallelism().map_or(1, usize::from)
}
pub fn limit_cpu(cmd: &mut Command, count: u16) -> Result<()> {
    if count == 0 {
        return Ok(());
    }
    ensure!(
        usize::from(count) <= cpu_count(),
        "Доступно {} логических CPU, запрошено {count}",
        cpu_count()
    );
    cmd.arg(format!("-XX:ActiveProcessorCount={count}"));
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: both masks are kernel-compatible cpu_set_t values. Only the Java child changes affinity.
        unsafe {
            let mut mask: libc::cpu_set_t = std::mem::zeroed();
            let mut selected: libc::cpu_set_t = std::mem::zeroed();
            let size = std::mem::size_of_val(&mask);
            if libc::sched_getaffinity(0, size, &mut mask) != 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            let mut left = count;
            for i in 0..libc::CPU_SETSIZE as usize {
                if libc::CPU_ISSET(i, &mask) {
                    libc::CPU_SET(i, &mut selected);
                    left -= 1;
                    if left == 0 {
                        break;
                    }
                }
            }
            ensure!(left == 0, "Недостаточно CPU в разрешённой маске процесса");
            cmd.pre_exec(move || {
                if libc::sched_setaffinity(0, size, &selected) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn rooms_require_an_active_host_interface_and_current_subnet() {
        let mut dev = serde_json::json!([{
            "ifname": "chillserver0", "mtu": 1280, "flags": ["NO-CARRIER", "UP"],
            "addr_info": [{"local": "10.100.10.1", "prefixlen": 24}]
        }]);
        assert!(super::valid_room_interface(&dev));
        dev[0]["addr_info"][0]["local"] = "10.10.0.1".into();
        assert!(!super::valid_room_interface(&dev));
        dev[0]["addr_info"][0]["local"] = "10.100.10.1".into();
        dev[0]["addr_info"][0]["prefixlen"] = 28.into();
        assert!(!super::valid_room_interface(&dev));
        dev[0]["addr_info"][0]["prefixlen"] = 24.into();
        dev[0]["flags"] = serde_json::json!(["NO-CARRIER"]);
        assert!(!super::valid_room_interface(&dev));
    }
    #[test]
    fn rejects_wildcard_public_or_rooms() {
        for ip in [
            "127.0.0.1",
            "0.0.0.0",
            "203.0.113.88",
            "10.10.0.1",
            "10.10.0.14",
            "10.10.0.254",
            "10.100.10.1",
            "10.100.10.254",
        ] {
            assert!(!super::private(ip.parse().unwrap()));
        }
        for ip in ["10.0.0.2", "192.168.1.22", "172.16.0.1"] {
            assert!(super::private(ip.parse().unwrap()));
        }
    }
}
