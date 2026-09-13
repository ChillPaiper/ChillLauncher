/// Parallel file downloader with SHA1 verification and progress reporting.

use std::path::Path;
use std::io::Write;
use sha1::{Sha1, Digest};
use hex;
use tauri::AppHandle;
use futures::stream::{self, StreamExt};
use crate::error::LauncherError;
use crate::download::progress::{emit_progress, emit_status, DownloadProgress};
use crate::version::fabric;
use crate::version::neoforge;
use crate::version::forge;

const ASSETS_BASE: &str = "https://resources.download.minecraft.net";
const PARALLEL_DOWNLOADS: usize = 8;

pub struct Downloader;

impl Downloader {
    /// Downloads all required files for a Minecraft version:
    /// client.jar, libraries, native libraries, and assets.
    pub async fn download_version(
        app: AppHandle,
        version_id: &str,
        version_url: &str,
        game_dir: &str,
        fabric_loader: Option<&str>,
        forge_version: Option<&str>,
        neoforge_version: Option<&str>,
    ) -> Result<(), LauncherError> {
        crate::version::installed::validate_version_id(version_id)
            .map_err(|e| LauncherError::Download(format!("Invalid version ID: {}", e)))?;

        emit_status(&app, "Fetching version metadata...");
        let client = reqwest::Client::builder()
            .user_agent("CraftLauncher/1.0")
            .build()?;

        // 1. Fetch version JSON
        let meta: serde_json::Value = client.get(version_url).send().await?.json().await?;

        let version_dir = format!("{}/versions/{}", game_dir, version_id);
        std::fs::create_dir_all(&version_dir)?;

        // 2. Collect all files to download
        let mut files: Vec<(String, String, Option<String>)> = Vec::new(); // (url, local_path, expected_sha1)

        // 2a. Client JAR
        if let Some(client_url) = meta["downloads"]["client"]["url"].as_str() {
            let sha1 = meta["downloads"]["client"]["sha1"].as_str().map(|s| s.to_string());
            files.push((
                client_url.to_string(),
                format!("{}/{}.jar", version_dir, version_id),
                sha1,
            ));
        }

        // 2b. Libraries
        if let Some(libs) = meta["libraries"].as_array() {
            let libs_dir = format!("{}/libraries", game_dir);
            for lib in libs {
                // Check OS rules
                if !Self::check_rules(lib) {
                    continue;
                }

                // Main artifact
                if let Some(artifact) = lib["downloads"]["artifact"].as_object() {
                    if let (Some(url), Some(path)) = (
                        artifact.get("url").and_then(|u| u.as_str()),
                        artifact.get("path").and_then(|p| p.as_str()),
                    ) {
                        if !url.is_empty() {
                            // Path traversal prevention: reject paths with ".." components
                            if path.contains("..") || path.starts_with('/') || path.starts_with('\\') {
                                continue;
                            }
                            let sha1 = artifact.get("sha1").and_then(|s| s.as_str()).map(|s| s.to_string());
                            let local = format!("{}/{}", libs_dir, path);
                            files.push((url.to_string(), local, sha1));
                        }
                    }
                }

                // Native classifiers
                let classifier_keys: &[&str] = if cfg!(target_os = "windows") {
                    &["natives-windows", "natives-windows-64", "natives-windows-32"]
                } else if cfg!(target_os = "macos") {
                    &["natives-macos", "natives-osx"]
                } else {
                    &["natives-linux"]
                };

                if let Some(classifiers) = lib.get("downloads").and_then(|d| d.get("classifiers")).and_then(|c| c.as_object()) {
                    for key in classifier_keys {
                        if let Some(native) = classifiers.get(*key).and_then(|n| n.as_object()) {
                            if let (Some(url), Some(path)) = (
                                native.get("url").and_then(|u| u.as_str()),
                                native.get("path").and_then(|p| p.as_str()),
                            ) {
                                if !url.is_empty() {
                                    // Path traversal prevention: reject paths with ".." components
                                    if path.contains("..") || path.starts_with('/') || path.starts_with('\\') {
                                        continue;
                                    }
                                    let sha1 = native.get("sha1").and_then(|s| s.as_str()).map(|s| s.to_string());
                                    let local = format!("{}/{}", libs_dir, path);
                                    files.push((url.to_string(), local, sha1));
                                }
                            }
                        }
                    }
                }
            }
        }

        // 2c. If Fabric loader requested, fetch Fabric profile and add its libs
        let mut meta = meta.clone();
        if let Some(loader_ver) = fabric_loader {
            emit_status(&app, "Fetching Fabric metadata...");
            let mc_ver = meta["id"].as_str().unwrap_or(version_id);
            let fabric_profile = fabric::fetch_fabric_profile(mc_ver, loader_ver).await?;
            let libs_dir = format!("{}/libraries", game_dir);

            if let Some(libs) = fabric_profile["libraries"].as_array() {
                // Add to files list for downloading
                for lib in libs {
                    if let (Some(url), Some(name)) = (
                        lib["url"].as_str(),
                        lib["name"].as_str(),
                    ) {
                        let path = Self::maven_name_to_path(name);
                        let full_url = format!("{}{}", url, path);
                        let local = format!("{}/{}", libs_dir, path);
                        files.push((full_url, local, None));
                    }
                }
                // Merge libraries into meta
                if let Some(meta_libs) = meta["libraries"].as_array_mut() {
                    meta_libs.extend(libs.clone());
                }
            }

            // Merge mainClass
            if let Some(main_class) = fabric_profile["mainClass"].as_str() {
                meta["mainClass"] = serde_json::json!(main_class);
            }

            // Merge arguments
            if let Some(args) = fabric_profile["arguments"].as_object() {
                if let Some(meta_args) = meta["arguments"].as_object_mut() {
                    if let Some(game_args) = args.get("game").and_then(|a| a.as_array()) {
                        if let Some(meta_game) = meta_args.get_mut("game").and_then(|a| a.as_array_mut()) {
                            for arg in game_args {
                                meta_game.push(arg.clone());
                            }
                        }
                    }
                    if let Some(jvm_args) = args.get("jvm").and_then(|a| a.as_array()) {
                        if let Some(meta_jvm) = meta_args.get_mut("jvm").and_then(|a| a.as_array_mut()) {
                            for arg in jvm_args {
                                meta_jvm.push(arg.clone());
                            }
                        }
                    }
                }
            }
        }

        // 2d. If NeoForge loader requested, fetch profile from installer JAR and merge
        let mut neoforge_installer_info: Option<(Vec<u8>, serde_json::Value)> = None;
        if let Some(nf_ver) = neoforge_version {
            emit_status(&app, "Fetching NeoForge metadata...");
            let (nf_profile, nf_install_profile, installer_bytes) =
                Self::fetch_neoforge_profile(&client, nf_ver).await?;
            let libs_dir = format!("{}/libraries", game_dir);

            // Download version.json libraries (runtime classpath — all have real URLs)
            if let Some(libs) = nf_profile["libraries"].as_array() {
                for lib in libs {
                    if let Some(artifact) = lib["downloads"]["artifact"].as_object() {
                        if let (Some(url), Some(path)) = (
                            artifact.get("url").and_then(|u| u.as_str()),
                            artifact.get("path").and_then(|p| p.as_str()),
                        ) {
                            if !url.is_empty() && !path.contains("..") {
                                let sha1 = artifact.get("sha1").and_then(|s| s.as_str()).map(|s| s.to_string());
                                files.push((url.to_string(), format!("{}/{}", libs_dir, path), sha1));
                            }
                        }
                    } else if let (Some(url_base), Some(name)) = (
                        lib["url"].as_str(),
                        lib["name"].as_str(),
                    ) {
                        let path = Self::maven_name_to_path(name);
                        let full_url = format!("{}{}", url_base, path);
                        files.push((full_url, format!("{}/{}", libs_dir, path), None));
                    }
                }
                // Merge libraries into meta for classpath builder
                if let Some(meta_libs) = meta["libraries"].as_array_mut() {
                    meta_libs.extend(libs.clone());
                }
            }

            // Download install_profile.json libraries — these include the NeoForge universal jar
            // (net.neoforged:neoforge:{ver}:universal) which FML looks for on disk via
            // --fml.neoForgeVersion. Without it FML throws "The NeoForge jar is missing".
            if let Some(ip_libs) = nf_install_profile["libraries"].as_array() {
                for lib in ip_libs {
                    if let Some(artifact) = lib["downloads"]["artifact"].as_object() {
                        if let (Some(url), Some(path)) = (
                            artifact.get("url").and_then(|u| u.as_str()),
                            artifact.get("path").and_then(|p| p.as_str()),
                        ) {
                            if !url.is_empty() && !path.contains("..") {
                                let sha1 = artifact.get("sha1").and_then(|s| s.as_str()).map(|s| s.to_string());
                                let local = format!("{}/{}", libs_dir, path);
                                // Skip if already exists and has content (install-only libs don't change)
                                if Path::new(&local).exists() { continue; }
                                files.push((url.to_string(), local, sha1));
                            }
                        }
                    }
                }
            }

            // Replace mainClass with NeoForge's bootstrapper
            if let Some(main_class) = nf_profile["mainClass"].as_str() {
                meta["mainClass"] = serde_json::json!(main_class);
            }

            // Merge arguments
            if let Some(args) = nf_profile["arguments"].as_object() {
                if let Some(meta_args) = meta["arguments"].as_object_mut() {
                    if let Some(game_args) = args.get("game").and_then(|a| a.as_array()) {
                        if let Some(meta_game) = meta_args.get_mut("game").and_then(|a| a.as_array_mut()) {
                            for arg in game_args { meta_game.push(arg.clone()); }
                        }
                    }
                    if let Some(jvm_args) = args.get("jvm").and_then(|a| a.as_array()) {
                        if let Some(meta_jvm) = meta_args.get_mut("jvm").and_then(|a| a.as_array_mut()) {
                            for arg in jvm_args { meta_jvm.push(arg.clone()); }
                        }
                    }
                }
            }

            // Store neoforge version tag in meta so builder.rs can find it
            meta["_neoforge_version"] = serde_json::json!(nf_ver);

            neoforge_installer_info = Some((installer_bytes, nf_install_profile));
        }

        // 2e. If Forge loader requested, fetch profile from installer JAR and merge
        let mut forge_installer_info: Option<(Vec<u8>, serde_json::Value)> = None;
        if let Some(f_ver) = forge_version {
            emit_status(&app, "Fetching Forge metadata...");
            let mc_ver = meta["id"].as_str().unwrap_or(version_id);
            let (f_profile, f_install_profile, installer_bytes) =
                Self::fetch_forge_profile(&client, mc_ver, f_ver).await?;
            let libs_dir = format!("{}/libraries", game_dir);

            // Download version.json libraries (runtime classpath)
            if let Some(libs) = f_profile["libraries"].as_array() {
                for lib in libs {
                    if let Some(artifact) = lib["downloads"]["artifact"].as_object() {
                        if let (Some(url), Some(path)) = (
                            artifact.get("url").and_then(|u| u.as_str()),
                            artifact.get("path").and_then(|p| p.as_str()),
                        ) {
                            if !url.is_empty() && !path.contains("..") {
                                let sha1 = artifact.get("sha1").and_then(|s| s.as_str()).map(|s| s.to_string());
                                files.push((url.to_string(), format!("{}/{}", libs_dir, path), sha1));
                            }
                        }
                    } else if let (Some(url_base), Some(name)) = (
                        lib["url"].as_str(),
                        lib["name"].as_str(),
                    ) {
                        let path = Self::maven_name_to_path(name);
                        let full_url = format!("{}{}", url_base, path);
                        files.push((full_url, format!("{}/{}", libs_dir, path), None));
                    }
                }
                // Merge libraries into meta for classpath builder
                if let Some(meta_libs) = meta["libraries"].as_array_mut() {
                    meta_libs.extend(libs.clone());
                }
            }

            // Download install_profile.json libraries
            if let Some(ip_libs) = f_install_profile["libraries"].as_array() {
                for lib in ip_libs {
                    if let Some(artifact) = lib["downloads"]["artifact"].as_object() {
                        if let (Some(url), Some(path)) = (
                            artifact.get("url").and_then(|u| u.as_str()),
                            artifact.get("path").and_then(|p| p.as_str()),
                        ) {
                            if !url.is_empty() && !path.contains("..") {
                                let sha1 = artifact.get("sha1").and_then(|s| s.as_str()).map(|s| s.to_string());
                                let local = format!("{}/{}", libs_dir, path);
                                if Path::new(&local).exists() { continue; }
                                files.push((url.to_string(), local, sha1));
                            }
                        }
                    }
                }
            }

            // Replace mainClass with Forge's mainClass
            if let Some(main_class) = f_profile["mainClass"].as_str() {
                meta["mainClass"] = serde_json::json!(main_class);
            }

            // Merge minecraftArguments (legacy Forge 1.12.2)
            if let Some(mc_args) = f_profile["minecraftArguments"].as_str() {
                meta["minecraftArguments"] = serde_json::json!(mc_args);
            }

            // Merge arguments (modern Forge 1.13+)
            if let Some(args) = f_profile["arguments"].as_object() {
                if let Some(meta_args) = meta["arguments"].as_object_mut() {
                    if let Some(game_args) = args.get("game").and_then(|a| a.as_array()) {
                        if let Some(meta_game) = meta_args.get_mut("game").and_then(|a| a.as_array_mut()) {
                            for arg in game_args { meta_game.push(arg.clone()); }
                        }
                    }
                    if let Some(jvm_args) = args.get("jvm").and_then(|a| a.as_array()) {
                        if let Some(meta_jvm) = meta_args.get_mut("jvm").and_then(|a| a.as_array_mut()) {
                            for arg in jvm_args { meta_jvm.push(arg.clone()); }
                        }
                    }
                }
            }

            meta["_forge_version"] = serde_json::json!(f_ver);
            forge_installer_info = Some((installer_bytes, f_install_profile));
        }

        // Save version JSON locally
        let version_dir = format!("{}/versions/{}", game_dir, version_id);
        std::fs::create_dir_all(&version_dir)?;
        let version_json_path = format!("{}/{}.json", version_dir, version_id);
        let pretty_meta = serde_json::to_string_pretty(&meta)?;
        std::fs::write(&version_json_path, &pretty_meta)?;

        // Also save loader-specific profile so different loaders never overwrite each other
        if fabric_loader.is_some() {
            let _ = std::fs::write(format!("{}/fabric.json", version_dir), &pretty_meta);
        } else if forge_version.is_some() {
            let _ = std::fs::write(format!("{}/forge.json", version_dir), &pretty_meta);
        } else if neoforge_version.is_some() {
            let _ = std::fs::write(format!("{}/neoforge.json", version_dir), &pretty_meta);
        } else {
            let _ = std::fs::write(format!("{}/vanilla.json", version_dir), &pretty_meta);
        }

        // 2d. Asset index
        let assets_dir = format!("{}/assets", game_dir);
        let asset_index_id = meta["assetIndex"]["id"].as_str().unwrap_or("legacy");
        let asset_index_url = meta["assetIndex"]["url"].as_str().unwrap_or("");

        if !asset_index_url.is_empty() {
            let index_path = format!("{}/indexes/{}.json", assets_dir, asset_index_id);
            std::fs::create_dir_all(format!("{}/indexes", assets_dir))?;

            let index: serde_json::Value = client.get(asset_index_url).send().await?.json().await?;
            std::fs::write(&index_path, serde_json::to_string_pretty(&index)?)?;

            // Collect asset objects
            if let Some(objects) = index["objects"].as_object() {
                for (_name, obj) in objects {
                    if let Some(hash) = obj["hash"].as_str() {
                        let prefix = &hash[..2];
                        let url = format!("{}/{}/{}", ASSETS_BASE, prefix, hash);
                        let local = format!("{}/objects/{}/{}", assets_dir, prefix, hash);
                        files.push((url, local, Some(hash.to_string())));
                    }
                }
            }
        }

        // 3. Download all files in parallel, skipping already verified ones
        let total = files.len();
        emit_status(&app, &format!("Downloading {} files...", total));

        let app_clone = app.clone();
        let client_clone = client.clone();
        let files_done = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));

        let results: Vec<Result<(), LauncherError>> = stream::iter(files)
            .map(|(url, local_path, sha1)| {
                let client = client_clone.clone();
                let app = app_clone.clone();
                let done = files_done.clone();
                async move {
                    // Skip if already exists and hash matches
                    if let Some(ref expected_sha1) = sha1 {
                        if Path::new(&local_path).exists() {
                            let data = std::fs::read(&local_path).unwrap_or_default();
                            let actual = hex::encode(Sha1::digest(&data));
                            if &actual == expected_sha1 {
                                let files_done_val = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                                let file_name = Path::new(&local_path).file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
                                emit_progress(&app, DownloadProgress {
                                    file: file_name,
                                    downloaded: data.len() as u64,
                                    total: data.len() as u64,
                                    speed_kbps: 0.0,
                                    files_done: files_done_val,
                                    files_total: total,
                                    status: "verified".to_string(),
                                });
                                return Ok(());
                            }
                        }
                    } else if Path::new(&local_path).exists() {
                        // If no sha1 provided (common for Fabric/Forge custom libs), check if file already exists with size > 0
                        if let Ok(meta) = std::fs::metadata(&local_path) {
                            if meta.len() > 0 {
                                let files_done_val = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                                let file_name = Path::new(&local_path).file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
                                emit_progress(&app, DownloadProgress {
                                    file: file_name,
                                    downloaded: meta.len(),
                                    total: meta.len(),
                                    speed_kbps: 0.0,
                                    files_done: files_done_val,
                                    files_total: total,
                                    status: "verified".to_string(),
                                });
                                return Ok(());
                            }
                        }
                    }

                    Self::download_file(&client, &url, &local_path, &sha1, &app, done.clone(), total).await
                }
            })
            .buffer_unordered(PARALLEL_DOWNLOADS)
            .collect()
            .await;

        // Check for errors
        for result in results {
            if let Err(e) = result {
                return Err(e);
            }
        }

        emit_status(&app, "Download complete!");

        let required_java = meta["javaVersion"]["majorVersion"]
            .as_u64()
            .map(|v| v as u32)
            .unwrap_or_else(|| crate::java::runtime::mc_version_to_java_major(version_id));

        // 4. NeoForge post-processing: run installer --installClient (handles all versions)
        if let Some((installer_bytes, install_profile)) = neoforge_installer_info {
            Self::run_neoforge_postprocess(&installer_bytes, &install_profile, game_dir, &app, required_java).await?;
        }

        // 5. Forge post-processing: run installer --installClient
        if let Some((installer_bytes, install_profile)) = forge_installer_info {
            Self::run_forge_postprocess(&installer_bytes, &install_profile, game_dir, &app, required_java).await?;
        }

        Ok(())
    }

    async fn download_file(
        client: &reqwest::Client,
        url: &str,
        local_path: &str,
        expected_sha1: &Option<String>,
        app: &AppHandle,
        done: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        total: usize,
    ) -> Result<(), LauncherError> {
        if let Some(parent) = Path::new(local_path).parent() {
            std::fs::create_dir_all(parent)?;
        }

        let resp = client.get(url).send().await?;
        let file_name = Path::new(local_path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_string();

        if !resp.status().is_success() {
            return Err(LauncherError::Download(format!(
                "HTTP {} error downloading {}: {}",
                resp.status(),
                file_name,
                url
            )));
        }

        let content_length = resp.content_length().unwrap_or(0);

        let bytes = resp.bytes().await?;

        // Verify SHA1 if provided
        if let Some(expected) = expected_sha1 {
            let actual = hex::encode(Sha1::digest(&bytes));
            if &actual != expected {
                return Err(LauncherError::Download(format!(
                    "SHA1 mismatch for {}: expected {}, got {}",
                    file_name, expected, actual
                )));
            }
        }

        // Write to disk atomically using a temporary file
        let tmp_path = format!("{}.tmp", local_path);
        {
            let mut file = std::fs::File::create(&tmp_path)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
        }
        if Path::new(local_path).exists() {
            let _ = std::fs::remove_file(local_path);
        }
        std::fs::rename(&tmp_path, local_path)?;

        let files_done = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        emit_progress(app, DownloadProgress {
            file: file_name,
            downloaded: bytes.len() as u64,
            total: content_length,
            speed_kbps: 0.0,
            files_done,
            files_total: total,
            status: "downloading".to_string(),
        });

        Ok(())
    }

    /// Download NeoForge installer JAR, extract version.json AND install_profile.json.
    ///
    /// Returns (version_profile, install_profile, installer_bytes).
    ///
    /// - `version_profile`  → merged into vanilla meta (mainClass, libraries, args)
    /// - `install_profile`  → contains installer-only libraries (e.g. universal jar) to download
    /// - `installer_bytes`  → raw installer needed for BINPATCH post-processing
    async fn fetch_neoforge_profile(
        client: &reqwest::Client,
        nf_version: &str,
    ) -> Result<(serde_json::Value, serde_json::Value, Vec<u8>), LauncherError> {
        use std::io::Read;

        let url = neoforge::installer_url(nf_version);
        let bytes = client.get(&url).send().await?.bytes().await?;
        let bytes_vec = bytes.to_vec();

        let cursor = std::io::Cursor::new(bytes_vec.clone());
        let mut archive = zip::ZipArchive::new(cursor)
            .map_err(|e| LauncherError::Download(format!("Failed to open NeoForge installer ZIP: {}", e)))?;

        let mut version_content = String::new();
        archive
            .by_name("version.json")
            .map_err(|e| LauncherError::Download(format!("version.json not in NeoForge installer: {}", e)))?
            .read_to_string(&mut version_content)?;

        let mut install_content = String::new();
        // install_profile.json contains installer-only libraries (including the universal jar)
        archive
            .by_name("install_profile.json")
            .map_err(|e| LauncherError::Download(format!("install_profile.json not in NeoForge installer: {}", e)))?
            .read_to_string(&mut install_content)?;

        Ok((
            serde_json::from_str(&version_content)?,
            serde_json::from_str(&install_content)?,
            bytes_vec,
        ))
    }

    /// NeoForge post-processing: run the official NeoForge installer with --installClient.
    ///
    /// This approach works for ALL NeoForge versions because the installer knows its own
    /// processor chain (PROCESS_MINECRAFT_JAR for 26.x, 10-step pipeline for 1.21.x, etc.)
    /// without needing version-specific hardcoded logic in our launcher.
    ///
    /// The installer is saved to a temp file, run, then deleted.
    async fn run_neoforge_postprocess(
        installer_bytes: &[u8],
        install_profile: &serde_json::Value,
        game_dir: &str,
        app: &AppHandle,
        required_java: u32,
    ) -> Result<(), LauncherError> {
        // Determine the expected output artifact (PATCHED) to check if already installed.
        let patched_spec = install_profile["data"]["PATCHED"]["client"]
            .as_str()
            .unwrap_or("");
        let patched_path = Self::resolve_install_profile_artifact(patched_spec, game_dir);

        // Skip if the patched artifact already exists and is non-trivially sized.
        if let Some(ref path) = patched_path {
            if Path::new(path).exists()
                && std::fs::metadata(path).map(|m| m.len()).unwrap_or(0) > 4096
            {
                return Ok(());
            }
        }

        emit_status(app, "Installing NeoForge (this may take 1-2 minutes)...");

        // Write installer JAR to game_dir (installer expects to be run from its location area)
        let installer_path = format!("{}/neoforge_installer_temp.jar", game_dir);
        std::fs::write(&installer_path, installer_bytes)?;

        let java = crate::java::runtime::find_java_for_version(Some(required_java))
            .map_err(|e| LauncherError::Launch(
                format!("Java not found for NeoForge installation: {}", e)
            ))?;

        emit_status(app, "Running NeoForge installer (may take 1-2 minutes)...");

        // NeoForge installer requires a launcher_profiles.json to exist in the target directory.
        // We create a minimal fake one before running and remove it afterwards.
        let launcher_profiles_path = format!("{}/launcher_profiles.json", game_dir);
        let fake_profiles_created = !Path::new(&launcher_profiles_path).exists();
        if fake_profiles_created {
            let fake_profiles = r#"{
  "profiles": {
    "ChillLauncher": {
      "name": "ChillLauncher",
      "type": "custom",
      "lastVersionId": "latest-release"
    }
  },
  "selectedProfile": "ChillLauncher",
  "clientToken": "00000000-0000-0000-0000-000000000000",
  "authenticationDatabase": {}
}"#;
            let _ = std::fs::write(&launcher_profiles_path, fake_profiles);
        }

        let mut cmd = std::process::Command::new(&java);
        cmd.args(&["-jar", &installer_path, "--installClient", game_dir])
            .current_dir(game_dir);

        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x08000000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let output = cmd.output()
            .map_err(|e| LauncherError::Launch(
                format!("Failed to run NeoForge installer: {}", e)
            ))?;

        // Remove the fake launcher_profiles.json we created (keep it if it already existed)
        if fake_profiles_created {
            let _ = std::fs::remove_file(&launcher_profiles_path);
        }

        // Save installer log for debugging
        let log_path = format!("{}/neoforge_install.log", game_dir);
        {
            let mut log = String::new();
            log.push_str("=== STDOUT ===\n");
            log.push_str(&String::from_utf8_lossy(&output.stdout));
            log.push_str("\n=== STDERR ===\n");
            log.push_str(&String::from_utf8_lossy(&output.stderr));
            let _ = std::fs::write(&log_path, &log);
        }

        let success = output.status.success();

        // Clean up temp installer regardless of outcome
        let _ = std::fs::remove_file(&installer_path);

        if success {
            emit_status(app, "NeoForge installation complete!");
            return Ok(());
        }

        // The installer may fail on launcher_profiles.json write but still succeed at patching.
        // Accept as success if PATCHED artifact now exists.
        if let Some(ref path) = patched_path {
            if Path::new(path).exists()
                && std::fs::metadata(path).map(|m| m.len()).unwrap_or(0) > 4096
            {
                emit_status(app, "NeoForge installation complete (profile registration skipped).");
                return Ok(());
            }
        }

        // Include last lines of installer stderr in the error message for diagnosis
        let stderr_tail = String::from_utf8_lossy(&output.stderr);
        let last_err = stderr_tail.lines().rev().take(3)
            .collect::<Vec<_>>().into_iter().rev()
            .collect::<Vec<_>>().join(" | ");

        Err(LauncherError::Download(format!(
            "NeoForge installer failed (exit code: {:?}). Log: {}/neoforge_install.log | {}",
            output.status.code(), game_dir, last_err
        )))
    }

    /// Download Forge installer JAR, extract version.json AND install_profile.json.
    ///
    /// Returns (version_profile, install_profile, installer_bytes).
    async fn fetch_forge_profile(
        client: &reqwest::Client,
        mc_version: &str,
        forge_version: &str,
    ) -> Result<(serde_json::Value, serde_json::Value, Vec<u8>), LauncherError> {
        use std::io::Read;

        let url = forge::installer_url(mc_version, forge_version);
        let resp = client.get(&url).send().await?;
        if !resp.status().is_success() {
            return Err(LauncherError::Download(format!(
                "Failed to download Forge installer (HTTP {}): {}",
                resp.status(),
                url
            )));
        }
        let bytes = resp.bytes().await?;
        let bytes_vec = bytes.to_vec();

        let cursor = std::io::Cursor::new(bytes_vec.clone());
        let mut archive = zip::ZipArchive::new(cursor)
            .map_err(|e| LauncherError::Download(format!("Failed to open Forge installer ZIP: {}", e)))?;

        let mut install_content = String::new();
        archive
            .by_name("install_profile.json")
            .map_err(|e| LauncherError::Download(format!("install_profile.json not in Forge installer: {}", e)))?
            .read_to_string(&mut install_content)?;

        let install_profile_val: serde_json::Value = serde_json::from_str(&install_content)?;

        let version_val: serde_json::Value = if let Ok(mut v_file) = archive.by_name("version.json") {
            let mut version_content = String::new();
            v_file.read_to_string(&mut version_content)?;
            serde_json::from_str(&version_content)?
        } else if let Some(version_info) = install_profile_val.get("versionInfo") {
            version_info.clone()
        } else {
            return Err(LauncherError::Download(
                "Neither version.json nor versionInfo found in Forge installer".to_string(),
            ));
        };

        Ok((version_val, install_profile_val, bytes_vec))
    }

    /// Forge post-processing: run the official Forge installer with --installClient.
    async fn run_forge_postprocess(
        installer_bytes: &[u8],
        install_profile: &serde_json::Value,
        game_dir: &str,
        app: &AppHandle,
        required_java: u32,
    ) -> Result<(), LauncherError> {
        let patched_spec = install_profile["data"]["PATCHED"]["client"]
            .as_str()
            .unwrap_or("");
        let patched_path = if !patched_spec.is_empty() {
            Self::resolve_install_profile_artifact(patched_spec, game_dir)
        } else {
            None
        };

        if let Some(ref path) = patched_path {
            if Path::new(path).exists()
                && std::fs::metadata(path).map(|m| m.len()).unwrap_or(0) > 4096
            {
                return Ok(());
            }
        }

        emit_status(app, "Installing Forge (this may take 1-2 minutes)...");

        let installer_path = format!("{}/forge_installer_temp.jar", game_dir);
        std::fs::write(&installer_path, installer_bytes)?;

        let java = crate::java::runtime::find_java_for_version(Some(required_java))
            .map_err(|e| LauncherError::Launch(
                format!("Java not found for Forge installation: {}", e)
            ))?;

        emit_status(app, "Running Forge installer (may take 1-2 minutes)...");

        let launcher_profiles_path = format!("{}/launcher_profiles.json", game_dir);
        let fake_profiles_created = !Path::new(&launcher_profiles_path).exists();
        if fake_profiles_created {
            let fake_profiles = r#"{
  "profiles": {
    "ChillLauncher": {
      "name": "ChillLauncher",
      "type": "custom",
      "lastVersionId": "latest-release"
    }
  },
  "selectedProfile": "ChillLauncher",
  "clientToken": "00000000-0000-0000-0000-000000000000",
  "authenticationDatabase": {}
}"#;
            let _ = std::fs::write(&launcher_profiles_path, fake_profiles);
        }

        let mut cmd = std::process::Command::new(&java);
        cmd.args(&["-jar", &installer_path, "--installClient", game_dir])
            .current_dir(game_dir);

        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x08000000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let output = cmd.output()
            .map_err(|e| LauncherError::Launch(
                format!("Failed to run Forge installer: {}", e)
            ))?;

        if fake_profiles_created {
            let _ = std::fs::remove_file(&launcher_profiles_path);
        }

        let log_path = format!("{}/forge_install.log", game_dir);
        {
            let mut log = String::new();
            log.push_str("=== STDOUT ===\n");
            log.push_str(&String::from_utf8_lossy(&output.stdout));
            log.push_str("\n=== STDERR ===\n");
            log.push_str(&String::from_utf8_lossy(&output.stderr));
            let _ = std::fs::write(&log_path, &log);
        }

        let success = output.status.success();
        let _ = std::fs::remove_file(&installer_path);

        if success {
            emit_status(app, "Forge installation complete!");
            return Ok(());
        }

        if let Some(ref path) = patched_path {
            if Path::new(path).exists()
                && std::fs::metadata(path).map(|m| m.len()).unwrap_or(0) > 4096
            {
                emit_status(app, "Forge installation complete (profile registration skipped).");
                return Ok(());
            }
        }

        let stderr_tail = String::from_utf8_lossy(&output.stderr);
        let last_err = stderr_tail.lines().rev().take(3)
            .collect::<Vec<_>>().into_iter().rev()
            .collect::<Vec<_>>().join(" | ");

        Err(LauncherError::Download(format!(
            "Forge installer failed (exit code: {:?}). Log: {}/forge_install.log | {}",
            output.status.code(), game_dir, last_err
        )))
    }

    /// Resolve an install_profile.json data artifact coordinate to an absolute file path.
    ///
    /// Input: "[group:artifact:version]" or "[group:artifact:version:classifier]"
    ///        or "[group:artifact:version:classifier@ext]"
    fn resolve_install_profile_artifact(spec: &str, game_dir: &str) -> Option<String> {
        let inner = spec.trim().strip_prefix('[')?.strip_suffix(']')?;
        let (coords, ext) = if let Some(at_pos) = inner.find('@') {
            (&inner[..at_pos], &inner[at_pos + 1..])
        } else {
            (inner, "jar")
        };
        let parts: Vec<&str> = coords.splitn(4, ':').collect();
        if parts.len() < 3 { return None; }
        let group    = parts[0].replace('.', "/");
        let artifact = parts[1];
        let version  = parts[2];
        let filename = if parts.len() == 4 {
            format!("{}-{}-{}.{}", artifact, version, parts[3], ext)
        } else {
            format!("{}-{}.{}", artifact, version, ext)
        };
        Some(format!("{}/libraries/{}/{}/{}/{}", game_dir, group, artifact, version, filename))
    }

    /// Check OS rules for a library entry — public alias for use in launch::builder
    pub fn check_rules_pub(lib: &serde_json::Value) -> bool {
        Self::check_rules(lib)
    }

    /// Check OS rules for a library entry
    fn check_rules(lib: &serde_json::Value) -> bool {
        let rules = match lib["rules"].as_array() {
            Some(r) => r,
            None => return true, // No rules = always include
        };

        let mut allowed = false;
        for rule in rules {
            let action = rule["action"].as_str().unwrap_or("allow");
            let os_name = rule["os"]["name"].as_str();

            let matches_os = match os_name {
                Some("windows") => cfg!(target_os = "windows"),
                Some("osx") => cfg!(target_os = "macos"),
                Some("linux") => cfg!(target_os = "linux"),
                None => true, // No OS filter = matches all
                _ => false,
            };

            if matches_os {
                allowed = action == "allow";
            }
        }

        allowed
    }

    /// Convert Maven artifact name to a file path.
    ///
    /// Formats handled:
    ///   "group:artifact:version"             → group/artifact/version/artifact-version.jar
    ///   "group:artifact:version:classifier"  → group/artifact/version/artifact-version-classifier.jar
    pub fn maven_name_to_path(name: &str) -> String {
        // Split into at most 4 parts (group, artifact, version, optional classifier)
        let parts: Vec<&str> = name.splitn(4, ':').collect();
        if parts.len() < 3 {
            return name.to_string();
        }
        let group    = parts[0].replace('.', "/");
        let artifact = parts[1];
        let version  = parts[2];
        if parts.len() == 4 {
            // Has classifier, e.g. ":universal", ":client"
            let classifier = parts[3];
            format!("{}/{}/{}/{}-{}-{}.jar", group, artifact, version, artifact, version, classifier)
        } else {
            format!("{}/{}/{}/{}-{}.jar", group, artifact, version, artifact, version)
        }
    }
}
