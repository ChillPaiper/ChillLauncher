fn main() {
    // Reuse the installer's actual styles, font and title icon, with no copied
    // style source to drift away between setup and removal.
    std::fs::create_dir_all("ui/fonts").expect("Unable to create the shared font folder");
    for name in [
        "setup.css",
        "icon.png",
        "fonts/onest-cyrillic.woff2",
        "fonts/onest-latin.woff2",
        "fonts/onest-latin-ext.woff2",
        "fonts/monocraft-bold.woff2",
    ] {
        let source = format!("../installer/src/{name}");
        println!("cargo:rerun-if-changed={source}");
        std::fs::copy(source, format!("ui/{name}")).expect("Unable to stage shared setup UI asset");
    }
    println!("cargo:rerun-if-changed=../setup-common/filesystem.rs");
    tauri_build::build();
}
