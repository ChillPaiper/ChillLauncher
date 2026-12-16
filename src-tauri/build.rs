fn main() {
    println!("cargo:rerun-if-changed=icons/icon.ico");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap();
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap();
    if arch == "x86_64" && matches!(os.as_str(), "linux" | "windows") {
        println!("cargo:rerun-if-changed=../vpn-service");
        println!("cargo:rerun-if-env-changed=GO");
        let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
        let flags = if os == "windows" {
            "-s -w -H=windowsgui"
        } else {
            "-s -w"
        };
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
                    flags,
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
