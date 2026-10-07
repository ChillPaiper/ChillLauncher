fn main() {
    // Reuse the installer's actual styles, font and title icon, with no copied
    // style source to drift away between setup and removal.
    for name in [
        "style.css",
        "v130.css",
        "Monocraft-Regular.ttf",
        "Monocraft-SemiBold.ttf",
        "Monocraft-Bold.ttf",
        "icon.png",
    ] {
        let source = format!("../installer/src/{name}");
        println!("cargo:rerun-if-changed={source}");
        std::fs::copy(source, format!("ui/{name}")).expect("Unable to stage shared setup UI asset");
    }
    println!("cargo:rerun-if-changed=../setup-common/filesystem.rs");
    tauri_build::build();
}
