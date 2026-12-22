//! Test double. It never loads a JAR or opens a non-loopback socket.
use std::{fs, io::BufRead, net::TcpListener};

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args == ["-version"] {
        eprintln!("openjdk version \"21.0.1\"");
        return;
    }
    assert!(args.contains(&"-Xmx1536M".to_string()));
    assert_eq!(args.last().unwrap(), "nogui");
    let props = fs::read_to_string("server.properties").unwrap();
    for line in [
        "online-mode=false",
        "server-ip=127.0.0.1",
        "enable-rcon=false",
        "white-list=true",
    ] {
        assert!(props.lines().any(|l| l == line));
    }
    assert!(fs::read_to_string("whitelist.json")
        .unwrap()
        .contains("Steve"));
    let port = props
        .lines()
        .find_map(|s| s.strip_prefix("server-port="))
        .unwrap();
    let _socket = TcpListener::bind(format!("127.0.0.1:{port}")).unwrap();
    println!("[00:00:00 INFO]: Done (0.1s)!");
    for l in std::io::stdin().lock().lines() {
        if l.unwrap() == "stop" {
            println!("SAVED");
            return;
        }
    }
    panic!("Missing stop command");
}
