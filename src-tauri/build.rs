fn main() {
    println!("cargo:rerun-if-env-changed=CHILL_UPDATE_PUBLIC_KEY");
    println!("cargo:rerun-if-env-changed=CHILL_UPDATE_SIGNER_SHA256");
    println!("cargo:rerun-if-env-changed=CHILL_DEB_PATH");
    let deb = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("chillserver.deb");
    if let Some(path) = std::env::var_os("CHILL_DEB_PATH") {
        let path = std::path::PathBuf::from(path);
        println!("cargo:rerun-if-changed={}", path.display());
        let data = std::fs::read(path).expect("Cannot read CHILL_DEB_PATH");
        assert!(data.starts_with(b"!<arch>\n") && data.len() <= 64 << 20);
        let hash = std::env::var("CHILL_DEB_SHA256").expect("Missing CHILL_DEB_SHA256");
        assert!(hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()));
        std::fs::write(deb, data).unwrap();
    } else {
        std::fs::write(deb, b"").unwrap();
    }
    println!("cargo:rerun-if-env-changed=CHILL_DEB_SHA256");
    println!("cargo:rerun-if-changed=icons/icon.ico");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap();
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap();
    if arch == "x86_64" && matches!(os.as_str(), "linux" | "windows") {
        println!("cargo:rerun-if-changed=../vpn-service");
        println!("cargo:rerun-if-env-changed=GO");
        let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
        println!("cargo:rerun-if-env-changed=CHILLSERVER_DIRECT_ENDPOINT");
        let mut flags = String::from(if os == "windows" {
            "-s -w -H=windowsgui"
        } else {
            "-s -w"
        });
        if let Ok(url) = std::env::var("CHILLSERVER_DIRECT_ENDPOINT") {
            assert!(
                url.starts_with("wss://")
                    && url.ends_with("/vpn/v1/rooms")
                    && url.len() < 512
                    && url.bytes().all(|c| c.is_ascii_alphanumeric() || b"-.:/".contains(&c)),
                "Expected wss://host[:port]/vpn/v1/rooms"
            );
            flags.push_str(" -X chilllauncher/vpn/client.DirectEndpoint=");
            flags.push_str(&url);
        }
        let status =
            std::process::Command::new(std::env::var_os("GO").unwrap_or_else(|| "go".into()))
                .current_dir("../vpn-service")
                .env("GOOS", os)
                .env("GOARCH", "amd64")
                .env("CGO_ENABLED", "0")
                .args([
                    "build",
                    "-trimpath",
                    "-buildvcs=false",
                    "-ldflags",
                    &flags,
                    "-o",
                ])
                .arg(out.join("chill-vpn-helper.bin"))
                .arg("./cmd/chill-vpn-helper")
                .status()
                .expect("Install Go 1.24+ to build the room helper");
        assert!(status.success(), "Go room helper build failed");
    }
    tauri_build::build()
}
