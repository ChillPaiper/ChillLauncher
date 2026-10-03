//! Installs into a disposable workspace directory through the actual launcher
//! downloader, then checks the installed scanner and launch profile resolver.
use craft_launcher_lib::{
    download::downloader::Downloader, launch::builder::LaunchBuilder, version,
};
use tauri::Listener;

fn main() {
    let trace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../design/_work168/install-probe-log.txt");
    std::fs::write(&trace, "Probe started\n").unwrap();
    let arguments: Vec<_> = std::env::args().collect();
    assert_eq!(
        arguments.len(),
        4,
        "usage: probe GAME_DIR MC_VERSION forge|forgeoptifine"
    );
    let game_dir = arguments[1].clone();
    let mc = arguments[2].clone();
    let loader = arguments[3].clone();
    let mut context = tauri::generate_context!();
    context.config_mut().app.windows.clear();
    let app = tauri::Builder::default()
        .setup(move |app| {
            let handle = app.handle().clone();
            handle.listen("download-status", |event| println!("{}", event.payload()));
            tauri::async_runtime::spawn(async move {
                let result = async {
                    let manifest = version::manifest::VersionManifest::fetch()
                        .await
                        .map_err(|e| e.to_string())?;
                    let entry = manifest["versions"]
                        .as_array()
                        .ok_or("No versions")?
                        .iter()
                        .find(|v| v["id"].as_str() == Some(mc.as_str()))
                        .ok_or("Missing Minecraft")?;
                    let url = entry["url"].as_str().ok_or("No URL")?;
                    if loader == "forgeoptifine" {
                        version::forgeoptifine::install_forge_optifine(
                            handle.clone(),
                            game_dir.clone(),
                            mc.clone(),
                            url.into(),
                        )
                        .await?;
                    } else {
                        let catalogue =
                            version::mirror::fetch_loader_availability(mc.clone()).await?;
                        let forge = catalogue["loaders"]["forge"]["version"]
                            .as_str()
                            .ok_or("Forge unavailable")?;
                        Downloader::download_version(
                            handle.clone(),
                            &mc,
                            url,
                            &game_dir,
                            None,
                            Some(forge),
                            None,
                        )
                        .await
                        .map_err(|e| e.to_string())?;
                    }
                    let installed = version::installed::get_installed_versions(&game_dir);
                    let status = installed
                        .get(&mc)
                        .ok_or("Scanner did not find installed version")?;
                    if !(if loader == "forgeoptifine" {
                        status.forgeoptifine
                    } else {
                        status.forge
                    }) {
                        return Err("Scanner reports incomplete loader".into());
                    }
                    let profile =
                        LaunchBuilder::resolve_version_meta(&game_dir, &mc, Some(&loader))
                            .map_err(|e| e.to_string())?;
                    println!("PASS {mc} {loader}: {}", profile["mainClass"]);
                    Ok::<(), String>(())
                }
                .await;
                match result {
                    Ok(()) => handle.exit(0),
                    Err(error) => {
                        let _ = std::fs::write(&trace, format!("FAIL: {error}\n"));
                        eprintln!("FAIL: {error}");
                        handle.exit(1);
                    }
                }
            });
            Ok(())
        })
        .build(context)
        .expect("build probe");
    app.run(|_, _| {});
}
