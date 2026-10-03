use flate2::write::GzEncoder;
use flate2::Compression;
use std::env;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter};
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-env-changed=CHILL_INSTALLER_CHECK_ONLY");
    println!("cargo:rerun-if-env-changed=CHILL_INSTALLER_LAUNCHER_PATH");
    println!("cargo:rerun-if-env-changed=CHILL_INSTALLER_UNINSTALLER_PATH");
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());

    // `cargo check` still evaluates include_bytes!, but the real release
    // payloads are intentionally produced by separate build steps. Permit a
    // clearly opt-in source check without creating fake artifacts in the repo.
    if env::var_os("CHILL_INSTALLER_CHECK_ONLY").is_some() {
        fs::write(out_dir.join("Uninstall.exe"), b"check-only")
            .expect("Failed to create check-only uninstaller payload");
        fs::write(out_dir.join("payload.gz"), b"check-only")
            .expect("Failed to create check-only launcher payload");
        tauri_build::build();
        return;
    }

    // 1. Copy uninstaller binary into OUT_DIR for include_bytes!
    let uninstaller_bin = env::var_os("CHILL_INSTALLER_UNINSTALLER_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            manifest_dir
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("uninstaller")
                .join("target")
                .join("release")
                .join("uninstaller.exe")
        });

    let target_uninstaller = out_dir.join("Uninstall.exe");
    println!("cargo:rerun-if-changed={}", uninstaller_bin.display());

    if uninstaller_bin.exists() {
        fs::copy(&uninstaller_bin, &target_uninstaller)
            .expect("Failed to copy uninstaller.exe to OUT_DIR");
    } else {
        panic!(
            "uninstaller.exe not found at {:?}. Please build the uninstaller crate first!",
            uninstaller_bin
        );
    }

    // 2. Compress ChillLauncher.exe from project root into payload.gz
    let launcher_bin = env::var_os("CHILL_INSTALLER_LAUNCHER_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            manifest_dir
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("ChillLauncher.exe")
        });
    println!("cargo:rerun-if-changed={}", launcher_bin.display());

    if !launcher_bin.exists() {
        panic!("ChillLauncher.exe not found at {:?}", launcher_bin);
    }

    let payload_gz = out_dir.join("payload.gz");
    let input_file = File::open(&launcher_bin).expect("Failed to open ChillLauncher.exe");
    let mut reader = BufReader::new(input_file);
    let output_file = File::create(&payload_gz).expect("Failed to create payload.gz");
    let writer = BufWriter::new(output_file);
    let mut encoder = GzEncoder::new(writer, Compression::best());
    std::io::copy(&mut reader, &mut encoder).expect("Compression failed");
    encoder.finish().expect("Failed to finish gzip compression");

    tauri_build::build();
}
