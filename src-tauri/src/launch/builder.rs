/// Minecraft game launch argument builder and process spawner.
///
/// Constructs the full JVM command line and launches Minecraft as a child process.
/// Supports Microsoft, Offline, and Ely.by (via authlib-injector) account types.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicUsize, Ordering};
use tauri::Emitter;
use crate::error::LauncherError;

static ACTIVE_GAME_PROCESSES: AtomicUsize = AtomicUsize::new(0);

pub fn get_running_game_count() -> usize {
    ACTIVE_GAME_PROCESSES.load(Ordering::SeqCst)
}

const AUTHLIB_INJECTOR_JAR: &str = "authlib-injector.jar";

pub struct LaunchBuilder;

impl LaunchBuilder {
    pub fn resolve_version_meta(
        game_dir: &str,
        version_id: &str,
        loader: Option<&str>,
    ) -> Result<serde_json::Value, LauncherError> {
        crate::version::installed::validate_version_id(version_id).map_err(LauncherError::Launch)?;
        let version_dir = format!("{}/versions/{}", game_dir, version_id);

        let candidate_paths = match loader {
            Some("fabric") => vec![
                format!("{}/fabric.json", version_dir),
                format!("{}/versions/{}-fabric/{}-fabric.json", game_dir, version_id, version_id),
                format!("{}/{}.json", version_dir, version_id),
            ],
            Some("forge") => {
                let mut paths = vec![format!("{}/forge.json", version_dir)];
                let versions_parent = format!("{}/versions", game_dir);
                if let Ok(entries) = std::fs::read_dir(&versions_parent) {
                    for entry in entries.flatten() {
                        let name = entry.file_name().to_string_lossy().to_string();
                        if name.starts_with(&format!("{}-forge", version_id)) {
                            paths.push(format!("{}/{}/{}.json", versions_parent, name, name));
                        }
                    }
                }
                paths.push(format!("{}/{}.json", version_dir, version_id));
                paths
            }
            Some("neoforge") => {
                let mut paths = vec![format!("{}/neoforge.json", version_dir)];
                let versions_parent = format!("{}/versions", game_dir);
                if let Ok(entries) = std::fs::read_dir(&versions_parent) {
                    for entry in entries.flatten() {
                        let name = entry.file_name().to_string_lossy().to_string();
                        if name.starts_with("neoforge-") {
                            let json_path = format!("{}/{}/{}.json", versions_parent, name, name);
                            if let Ok(c) = std::fs::read_to_string(&json_path) {
                                if let Ok(val) = serde_json::from_str::<serde_json::Value>(&c) {
                                    if val["inheritsFrom"].as_str() == Some(version_id) {
                                        paths.push(json_path);
                                    }
                                }
                            }
                        }
                    }
                }
                paths.push(format!("{}/{}.json", version_dir, version_id));
                paths
            }
            Some("vanilla") | None => vec![
                format!("{}/vanilla.json", version_dir),
                format!("{}/{}.json", version_dir, version_id),
            ],
            Some(_) => vec![format!("{}/{}.json", version_dir, version_id)],
        };

        for path in candidate_paths {
            if Path::new(&path).exists() {
                if let Ok(content) = std::fs::read_to_string(&path) {
                    if let Ok(val) = serde_json::from_str::<serde_json::Value>(&content) {
                        return Ok(val);
                    }
                }
            }
        }

        Err(LauncherError::Launch(format!(
            "Версия {} ({}) не скачана",
            version_id,
            loader.unwrap_or("vanilla")
        )))
    }

    pub async fn launch(
        app: tauri::AppHandle,
        version_id: &str,
        game_dir: &str,
        account: serde_json::Value,
        ram_mb: u32,
        extra_jvm_args: &str,
        loader: Option<&str>,
        server: Option<&str>,
    ) -> Result<(), LauncherError> {
        let meta = Self::resolve_version_meta(game_dir, version_id, loader)?;
        let required_java = meta["javaVersion"]["majorVersion"]
            .as_u64()
            .map(|v| v as u32)
            .or_else(|| Some(crate::java::runtime::mc_version_to_java_major(version_id)));
        let java = crate::java::runtime::find_java_for_version(required_java)?;
        let version_dir = format!("{}/versions/{}", game_dir, version_id);

        // Extract account info
        let account_type = account["type"].as_str().unwrap_or("offline");
        let username = account["username"].as_str().unwrap_or("Player");
        let uuid = account["uuid"].as_str().unwrap_or("00000000000000000000000000000000");

        // Sync custom skin for offline account
        let has_custom_skin = account["has_custom_skin"].as_bool().unwrap_or(false)
            || crate::storage::skins::skins_dir().join(format!("{}.png", uuid)).exists();
        if account_type == "offline" && has_custom_skin {
            let model = account["skin_model"].as_str().unwrap_or("classic");
            let _ = crate::storage::skins::SkinStorage::sync_skin_to_game(
                game_dir,
                uuid,
                username,
                model,
                version_id,
            );
        } else if account_type == "offline" && !has_custom_skin {
            let _ = crate::storage::skins::SkinStorage::remove_skin_from_game(game_dir, Some(version_id));
        }

        // Retrieve access token from OS keyring if omitted or placeholder to keep JS memory clean
        let mut access_token = account["access_token"].as_str().unwrap_or("0").to_string();
        if account_type == "microsoft" {
            let expires_at = account.get("expires_at").and_then(|v| v.as_i64()).unwrap_or(0);
            let now = chrono::Utc::now().timestamp();
            let needs_refresh = access_token == "0" || access_token.is_empty() || access_token == "***" || (expires_at > 0 && now >= expires_at - 300);

            if needs_refresh {
                if let Some(refresh_token) = crate::storage::accounts::get_account_token(uuid, "refresh_token") {
                    if let Ok(new_profile) = crate::auth::microsoft::MicrosoftAuth::refresh_session(&refresh_token).await {
                        if let Some(tok) = new_profile.get("access_token").and_then(|t| t.as_str()) {
                            access_token = tok.to_string();
                        }
                        let _ = crate::storage::accounts::AccountStorage::save(new_profile);
                    }
                }
            }

            if access_token.is_empty() || access_token == "0" || access_token == "***" {
                if let Some(token) = crate::storage::accounts::get_account_token(uuid, "access_token") {
                    access_token = token;
                }
            }
        } else if (access_token == "0" || access_token.is_empty() || access_token == "***") && account_type != "offline" {
            if let Some(token) = crate::storage::accounts::get_account_token(uuid, "access_token") {
                access_token = token;
            }
        }

        // Validate Ely.by session token freshness before launching
        if account_type == "elyby" {
            if !access_token.is_empty() && access_token != "0" && access_token != "***" {
                if !crate::auth::elyby::ElybyAuth::validate_token(&access_token).await {
                    return Err(LauncherError::Auth(
                        "Сессия Ely.by устарела или недействительна. Пожалуйста, войдите в аккаунт заново.".to_string(),
                    ));
                }
            }
        }

        // Build classpath
        let classpath = Self::build_classpath(&meta, game_dir, version_id)?;

        // Extract natives
        let natives_dir = format!("{}/natives", version_dir);
        std::fs::create_dir_all(&natives_dir)?;
        Self::extract_natives(&meta, game_dir, &natives_dir)?;

        // Main class
        let main_class = meta["mainClass"]
            .as_str()
            .unwrap_or("net.minecraft.client.main.Main")
            .to_string();

        // Build JVM args
        let mut jvm_args: Vec<String> = Vec::new();

        // Memory
        jvm_args.push(format!("-Xms512m"));
        jvm_args.push(format!("-Xmx{}m", ram_mb));

        // Authlib-injector for Ely.by
        if account_type == "elyby" {
            let injector_path = format!("{}/{}", game_dir, AUTHLIB_INJECTOR_JAR);

            // Verify integrity of existing file — remove if truncated or corrupted
            if let Ok(meta) = std::fs::metadata(&injector_path) {
                if meta.len() < 50_000 {
                    let _ = std::fs::remove_file(&injector_path);
                }
            }

            // Auto-download authlib-injector if missing, verifying SHA-256 integrity
            if !Path::new(&injector_path).exists() {
                if let Ok(resp) = reqwest::get("https://authlib-injector.yushi.moe/artifact/latest.json").await {
                    if let Ok(json) = resp.json::<serde_json::Value>().await {
                        if let (Some(download_url), Some(expected_sha256)) = (
                            json["download_url"].as_str(),
                            json["checksums"]["sha256"].as_str(),
                        ) {
                            let is_safe_url = download_url.starts_with("https://")
                                && (download_url.contains("yushi.moe") || download_url.contains("ely.by"));
                            if is_safe_url {
                                if let Ok(jar_resp) = reqwest::get(download_url).await {
                                    if let Ok(bytes) = jar_resp.bytes().await {
                                        use sha2::{Sha256, Digest};
                                        let actual_sha256 = hex::encode(Sha256::digest(&bytes));
                                        if actual_sha256.eq_ignore_ascii_case(expected_sha256) && bytes.len() >= 50_000 {
                                            let tmp_injector = format!("{}.tmp", injector_path);
                                            if std::fs::write(&tmp_injector, &bytes).is_ok() {
                                                if Path::new(&injector_path).exists() {
                                                    let _ = std::fs::remove_file(&injector_path);
                                                }
                                                let _ = std::fs::rename(&tmp_injector, &injector_path);
                                            }
                                        } else {
                                            eprintln!("authlib-injector SHA-256 mismatch! Expected {}, got {}", expected_sha256, actual_sha256);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if Path::new(&injector_path).exists() {
                let default_host = "https://account.ely.by/api/authlib-injector/";
                let authlib_host = account["authlib_injector_host"]
                    .as_str()
                    .unwrap_or(default_host);
                // Sanitize authlib_host to prevent URL/protocol injection
                let safe_host = if authlib_host.starts_with("https://") && !authlib_host.contains(' ') && !authlib_host.contains(';') {
                    authlib_host
                } else {
                    default_host
                };
                jvm_args.push(format!("-javaagent:{}={}", injector_path, safe_host));
            } else {
                return Err(LauncherError::Launch(
                    "Не удалось загрузить библиотеку авторизации Ely.by (authlib-injector). Проверьте интернет-соединение.".to_string(),
                ));
            }
        }

        // Natives path
        jvm_args.push(format!("-Djava.library.path={}", natives_dir));
        jvm_args.push("-Dfile.encoding=UTF-8".to_string());

        // Extra JVM args from user settings — validate strictly to prevent arbitrary code execution
        if !extra_jvm_args.trim().is_empty() {
            for arg in extra_jvm_args.split_whitespace() {
                if let Some(safe_arg) = Self::sanitize_jvm_arg(arg) {
                    jvm_args.push(safe_arg);
                }
            }
        }

        // Parse JVM args from version JSON (e.g. GC flags, logging)
        Self::parse_jvm_args_from_meta(&meta, &mut jvm_args, game_dir, version_id);

        // Classpath handling (Windows command line length protection)
        if cfg!(target_os = "windows") && classpath.len() > 8000 && required_java.unwrap_or(21) >= 9 {
            let cp_file = format!("{}/classpath.args", version_dir);
            let formatted_cp = format!("-cp\n\"{}\"\n", classpath.replace('\\', "\\\\"));
            if std::fs::write(&cp_file, formatted_cp).is_ok() {
                // Pass relative path from game_dir to avoid quotes around @path if game_dir has spaces
                let rel_cp = format!("versions/{}/classpath.args", version_id);
                jvm_args.push(format!("@{}", rel_cp));
            } else {
                jvm_args.push("-cp".to_string());
                jvm_args.push(classpath);
            }
        } else {
            jvm_args.push("-cp".to_string());
            jvm_args.push(classpath);
        }

        // Main class
        jvm_args.push(main_class);

        // Minecraft game arguments
        let assets_dir = format!("{}/assets", game_dir);
        let asset_index = meta["assetIndex"]["id"].as_str().unwrap_or("legacy");

        let game_args = Self::build_game_args(
            &meta,
            username,
            uuid,
            &access_token,
            game_dir,
            &assets_dir,
            asset_index,
            version_id,
            server,
        );

        jvm_args.extend(game_args);

        // Spawn process with piped stdout/stderr
        let log_file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(format!("{}/launcher_debug.log", game_dir))
            .map_err(|e| LauncherError::Launch(format!("Failed to create log file: {}", e)))?;
        let log_file = Arc::new(Mutex::new(log_file));

        use std::io::Write;
        // Redact access tokens from logs to avoid token leakage (Medium vuln fix)
        let safe_args: Vec<String> = jvm_args.iter().map(|a| {
            if !access_token.is_empty() && access_token.len() > 3 && access_token != "0" && access_token != "***" && a.contains(&access_token) {
                a.replace(&access_token, "[REDACTED]")
            } else {
                a.clone()
            }
        }).collect();

        if let Ok(mut file) = log_file.lock() {
            let _ = writeln!(file, "--- LAUNCH DEBUG ---");
            let _ = writeln!(file, "Java Path: {}", java);
            let _ = writeln!(file, "JVM Args: {:?}", safe_args);
            let _ = writeln!(file, "--------------------\n");
        }

        let mut cmd = std::process::Command::new(&java);
        cmd.args(&jvm_args)
            .current_dir(game_dir)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());

        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x08000000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd.spawn()
            .map_err(|e| LauncherError::Launch(format!("Failed to start Java: {}", e)))?;

        let running_now = ACTIVE_GAME_PROCESSES.fetch_add(1, Ordering::SeqCst) + 1;
        let _ = app.emit("game-started", serde_json::json!({
            "running_count": running_now
        }));

        // Stream stdout in real time
        if let Some(stdout) = child.stdout.take() {
            let app_handle = app.clone();
            let log_file = Arc::clone(&log_file);
            std::thread::spawn(move || {
                use std::io::{BufRead, Write};
                let reader = std::io::BufReader::new(stdout);
                for line in reader.lines().flatten() {
                    if let Ok(mut file) = log_file.lock() {
                        let _ = writeln!(file, "[STDOUT] {}", line);
                    }
                    let _ = app_handle.emit("game-log", serde_json::json!({
                        "stream": "stdout",
                        "text": line
                    }));
                }
            });
        }

        // Stream stderr in real time
        if let Some(stderr) = child.stderr.take() {
            let app_handle = app.clone();
            let log_file = Arc::clone(&log_file);
            std::thread::spawn(move || {
                use std::io::{BufRead, Write};
                let reader = std::io::BufReader::new(stderr);
                for line in reader.lines().flatten() {
                    if let Ok(mut file) = log_file.lock() {
                        let _ = writeln!(file, "[STDERR] {}", line);
                    }
                    let _ = app_handle.emit("game-log", serde_json::json!({
                        "stream": "stderr",
                        "text": line
                    }));
                }
            });
        }

        // Monitor process exit in background thread
        {
            let app_handle = app.clone();
            std::thread::spawn(move || {
                match child.wait() {
                    Ok(status) => {
                        let remaining = ACTIVE_GAME_PROCESSES
                            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |v| Some(v.saturating_sub(1)))
                            .unwrap_or(0)
                            .saturating_sub(1);
                        let code = status.code().unwrap_or(-1);
                        let _ = app_handle.emit("game-exit", serde_json::json!({
                            "code": code,
                            "success": status.success(),
                            "remaining_count": remaining
                        }));
                    }
                    Err(e) => {
                        let remaining = ACTIVE_GAME_PROCESSES
                            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |v| Some(v.saturating_sub(1)))
                            .unwrap_or(0)
                            .saturating_sub(1);
                        let _ = app_handle.emit("game-exit", serde_json::json!({
                            "code": -1,
                            "error": e.to_string(),
                            "success": false,
                            "remaining_count": remaining
                        }));
                    }
                }
            });
        }

        Ok(())
    }

    fn build_classpath(
        meta: &serde_json::Value,
        game_dir: &str,
        version_id: &str,
    ) -> Result<String, LauncherError> {
        let separator = if cfg!(target_os = "windows") { ";" } else { ":" };
        let libs_dir = format!("{}/libraries", game_dir);

        // Collect the set of artifact-IDs that are on the module path (-p / --module-path).
        // NeoForge puts asm-9.8, securejarhandler, bootstraplauncher, etc. there.
        // BootstrapLauncher will throw IllegalStateException if the same module also
        // appears on the class-path (even under a different version), so we must exclude them.
        let module_path_artifact_ids: std::collections::HashSet<String> =
            Self::collect_module_path_artifact_ids(meta);

        // Helper: extract a robust deduplication key from a library path.
        // Avoids empty string when filename starts with digits (e.g. "1.20.1.jar").
        let artifact_id_from_path = |path: &str| -> String {
            let normalized = path.replace('\\', "/");
            let mut segs: Vec<&str> = normalized.split('/').collect();
            let filename = segs.pop().unwrap_or(path);
            let stem = filename.strip_suffix(".jar").unwrap_or(filename);
            let parts: Vec<&str> = stem.split('-').collect();
            let mut id_end = parts.len();
            for i in (0..parts.len()).rev() {
                if parts[i].chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false) {
                    id_end = i;
                } else {
                    break;
                }
            }
            let bare_name = parts[..id_end].join("-");
            let aid = if bare_name.is_empty() { stem.to_string() } else { bare_name };

            // Include directory prefix if available to prevent collision between different packages
            if segs.len() >= 2 {
                format!("{}:{}", segs[..segs.len() - 1].join("."), aid)
            } else {
                aid
            }
        };

        // Use an IndexMap-like approach: last write wins (NeoForge libs come after vanilla libs
        // in the merged `libraries` array, so they overwrite duplicates).
        let mut seen_artifact_ids: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        let mut entries: Vec<String> = Vec::new();

        if let Some(libs) = meta["libraries"].as_array() {
            for lib in libs {
                if !crate::download::downloader::Downloader::check_rules_pub(lib) {
                    continue;
                }

                let mut lib_path = None;
                if let Some(path) = lib.get("downloads")
                    .and_then(|d| d.get("artifact"))
                    .and_then(|a| a.get("path"))
                    .and_then(|p| p.as_str())
                {
                    lib_path = Some(path.to_string());
                } else if let Some(name) = lib.get("name").and_then(|n| n.as_str()) {
                    lib_path = Some(crate::download::downloader::Downloader::maven_name_to_path(name));
                }

                if let Some(path) = lib_path {
                    let full = format!("{}/{}", libs_dir, path);
                    if !Path::new(&full).exists() {
                        continue;
                    }

                    let aid = artifact_id_from_path(&path);

                    // Skip if this artifact-id or bare name is already on the module path
                    let bare = path.rsplit('/').next().and_then(|f| f.strip_suffix(".jar")).unwrap_or(&path);
                    if module_path_artifact_ids.contains(&aid) || module_path_artifact_ids.contains(bare) {
                        continue;
                    }

                    // Deduplicate by artifact-id: overwrite previous entry so the latest wins
                    if let Some(&idx) = seen_artifact_ids.get(&aid) {
                        entries[idx] = full;
                    } else {
                        seen_artifact_ids.insert(aid, entries.len());
                        entries.push(full);
                    }
                }
            }
        }

        // Add client.jar last
        let client_jar = format!(
            "{}/versions/{}/{}.jar",
            game_dir, version_id, version_id
        );
        entries.push(client_jar);

        Ok(entries.join(separator))
    }

    /// Walk the JVM arguments in the version JSON and collect artifact-IDs of all JARs
    /// that appear on the module path (-p / --module-path argument).
    fn collect_module_path_artifact_ids(meta: &serde_json::Value) -> std::collections::HashSet<String> {
        let mut ids = std::collections::HashSet::new();
        let separator = if cfg!(target_os = "windows") { ";" } else { ":" };

        let extract_ids = |value: &str, ids: &mut std::collections::HashSet<String>| {
            for jar_path in value.split(separator) {
                if let Some(filename) = jar_path.rsplit(['/', '\\']).next() {
                    if let Some(stem) = filename.strip_suffix(".jar") {
                        // Strip trailing version segments (digits / dots separated by '-')
                        let parts: Vec<&str> = stem.split('-').collect();
                        let mut id_end = parts.len();
                        for i in (0..parts.len()).rev() {
                            if parts[i].chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false) {
                                id_end = i;
                            } else {
                                break;
                            }
                        }
                        let aid = parts[..id_end].join("-");
                        if !aid.is_empty() {
                            ids.insert(aid);
                        } else {
                            ids.insert(stem.to_string());
                        }
                    }
                }
            }
        };

        let check_arg = |s: &str, capture: &mut bool, ids: &mut std::collections::HashSet<String>| {
            if *capture {
                extract_ids(s, ids);
                *capture = false;
            } else if s == "-p" || s == "--module-path" {
                *capture = true;
            } else if let Some(val) = s.strip_prefix("-p=").or_else(|| s.strip_prefix("--module-path=")) {
                extract_ids(val, ids);
            }
        };

        // Scan JVM args for the value that follows "-p" or "--module-path"
        if let Some(jvm) = meta["arguments"]["jvm"].as_array() {
            let mut capture_next = false;
            for arg in jvm {
                if let Some(s) = arg.as_str() {
                    check_arg(s, &mut capture_next, &mut ids);
                } else if let Some(obj) = arg.as_object() {
                    if crate::download::downloader::Downloader::check_rules_pub(arg) {
                        if let Some(val_str) = obj.get("value").and_then(|v| v.as_str()) {
                            check_arg(val_str, &mut capture_next, &mut ids);
                        } else if let Some(val_arr) = obj.get("value").and_then(|v| v.as_array()) {
                            for item in val_arr {
                                if let Some(s) = item.as_str() {
                                    check_arg(s, &mut capture_next, &mut ids);
                                }
                            }
                        }
                    }
                }
            }
        }

        ids
    }

    fn extract_natives(
        meta: &serde_json::Value,
        game_dir: &str,
        natives_dir: &str,
    ) -> Result<(), LauncherError> {
        let libs_dir = format!("{}/libraries", game_dir);
        let classifier_keys: &[&str] = if cfg!(target_os = "windows") {
            &["natives-windows", "natives-windows-64", "natives-windows-32"]
        } else if cfg!(target_os = "macos") {
            &["natives-macos", "natives-osx"]
        } else {
            &["natives-linux"]
        };

        if let Some(libs) = meta["libraries"].as_array() {
            for lib in libs {
                if !crate::download::downloader::Downloader::check_rules_pub(lib) {
                    continue;
                }
                if let Some(classifiers) = lib.get("downloads").and_then(|d| d.get("classifiers")).and_then(|c| c.as_object()) {
                    for key in classifier_keys {
                        if let Some(native) = classifiers.get(*key).and_then(|n| n.as_object()) {
                            if let Some(path) = native.get("path").and_then(|p| p.as_str()) {
                                let jar_path = format!("{}/{}", libs_dir, path);
                                if Path::new(&jar_path).exists() {
                                    let _ = Self::unzip_jar(&jar_path, natives_dir);
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn unzip_jar(jar_path: &str, dest: &str) -> Result<(), LauncherError> {
        let file = std::fs::File::open(jar_path)?;
        let mut archive = zip::ZipArchive::new(file)
            .map_err(|e| LauncherError::Launch(format!("ZIP error: {}", e)))?;

        for i in 0..archive.len() {
            let mut entry = archive
                .by_index(i)
                .map_err(|e| LauncherError::Launch(e.to_string()))?;

            // Use enclosed_name() — the correct way to prevent Zip Slip in Rust's zip crate.
            // It rejects paths with "..", absolute paths, etc. and returns None for malicious entries.
            let safe_name = match entry.enclosed_name() {
                Some(p) => p.to_owned(),
                None => continue, // Path traversal attempt — skip
            };

            // Only extract native libraries
            let name_str = safe_name.to_string_lossy();
            if name_str.starts_with("META-INF") || name_str.ends_with('/') {
                continue;
            }
            if !name_str.ends_with(".dll")
                && !name_str.ends_with(".so")
                && !name_str.ends_with(".dylib")
            {
                continue;
            }

            let out_path = Path::new(dest).join(&safe_name);
            if out_path.exists() {
                if let Ok(m) = out_path.metadata() {
                    if m.len() == entry.size() {
                        continue;
                    }
                }
            }
            if let Some(parent) = out_path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            match std::fs::File::create(&out_path) {
                Ok(mut out) => {
                    let _ = std::io::copy(&mut entry, &mut out);
                }
                Err(_) if out_path.exists() => {
                    // File already exists and is locked by a running instance, skip safely
                }
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }

    /// Validates and sanitizes a user-supplied JVM argument to prevent arbitrary code execution
    pub fn sanitize_jvm_arg(arg: &str) -> Option<String> {
        let lower = arg.to_ascii_lowercase();
        let is_dangerous = lower.starts_with("-agentpath")
            || lower.starts_with("-agentlib")
            || lower.starts_with("-javaagent")
            || lower.starts_with("-xrun")
            || lower.starts_with("-xbootclasspath")
            || lower.starts_with("-djava.system.class.loader")
            || lower.starts_with("-xx:onerror")
            || lower.starts_with("-xx:onoutofmemoryerror")
            || lower.starts_with("-djava.security")
            || lower.contains('&') || lower.contains('|')
            || lower.contains(';') || lower.contains('`')
            || lower.contains('$') || lower.contains('(')
            || lower.contains(')') || lower.contains('"')
            || lower.contains('\'');
        let is_valid_jvm_prefix = lower.starts_with("-x")
            || lower.starts_with("-d")
            || lower.starts_with("--add-")
            || lower.starts_with("--enable-")
            || lower == "-ea" || lower == "-da";

        if !is_dangerous && is_valid_jvm_prefix {
            Some(arg.to_string())
        } else {
            None
        }
    }

    fn check_arg_rules(arg_obj: &serde_json::Value) -> bool {
        let rules = match arg_obj["rules"].as_array() {
            Some(r) => r,
            None => return true,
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

            // In Mojang version JSON, rules with "features" (e.g. is_demo_user, has_custom_resolution,
            // has_quick_plays_support) only apply if those specific launcher features are enabled.
            // Since we do not pass custom resolutions or demo mode, any rule requiring features evaluates to false.
            let matches_features = match rule.get("features").and_then(|f| f.as_object()) {
                Some(features) => features.is_empty(),
                None => true,
            };

            if matches_os && matches_features {
                allowed = action == "allow";
            }
        }

        allowed
    }

    fn parse_jvm_args_from_meta(meta: &serde_json::Value, args: &mut Vec<String>, game_dir: &str, version_id: &str) {
        let libs_dir = format!("{}/libraries", game_dir);
        let separator = if cfg!(target_os = "windows") { ";" } else { ":" };

        let replace = |s: &str| -> String {
            s.replace("${library_directory}", &libs_dir)
             .replace("${libraries_directory}", &libs_dir)
             .replace("${launcher_name}", "ChillLauncher")
             .replace("${launcher_version}", env!("CARGO_PKG_VERSION"))
             .replace("${version_name}", version_id)
             .replace("${assets_index_name}", meta["assetIndex"]["id"].as_str().unwrap_or("legacy"))
             .replace("${game_directory}", game_dir)
             .replace("${classpath_separator}", separator)
        };

        let mut add_arg = |s: &str| {
            // Skip library/classpath args (handled separately)
            if s.contains("${classpath}") || s.contains("${natives_directory}") || s == "-cp" {
                return;
            }
            // Skip unsupported flags for older Java
            if s.contains("--sun-misc-unsafe-memory-access=allow") {
                return;
            }
            args.push(replace(s));
        };

        // Modern format (1.13+): arguments.jvm
        if let Some(jvm) = meta["arguments"]["jvm"].as_array() {
            for arg in jvm {
                if let Some(s) = arg.as_str() {
                    add_arg(s);
                } else if arg.is_object() {
                    if Self::check_arg_rules(arg) {
                        if let Some(val_str) = arg["value"].as_str() {
                            add_arg(val_str);
                        } else if let Some(val_arr) = arg["value"].as_array() {
                            for v in val_arr {
                                if let Some(s) = v.as_str() {
                                    add_arg(s);
                                }
                            }
                        }
                    }
                }
            }
        }
    }


    fn build_game_args(
        meta: &serde_json::Value,
        username: &str,
        uuid: &str,
        access_token: &str,
        game_dir: &str,
        assets_dir: &str,
        asset_index: &str,
        version_id: &str,
        server: Option<&str>,
    ) -> Vec<String> {
        let mut raw_args: Vec<String> = Vec::new();

        let replace = |s: &str| -> String {
            s.replace("${auth_player_name}", username)
                .replace("${auth_uuid}", uuid)
                .replace("${auth_access_token}", access_token)
                .replace("${game_directory}", game_dir)
                .replace("${assets_root}", assets_dir)
                .replace("${assets_index_name}", asset_index)
                .replace("${version_name}", version_id)
                .replace("${version_type}", "release")
                .replace("${user_type}", "mojang")
                .replace("${user_properties}", "{}")
                .replace("${clientid}", uuid)
                .replace("${auth_xuid}", uuid)
        };

        // Modern format (1.13+)
        if let Some(game_args) = meta["arguments"]["game"].as_array() {
            for arg in game_args {
                if let Some(s) = arg.as_str() {
                    raw_args.push(replace(s));
                } else if arg.is_object() {
                    if Self::check_arg_rules(arg) {
                        if let Some(val_str) = arg["value"].as_str() {
                            raw_args.push(replace(val_str));
                        } else if let Some(val_arr) = arg["value"].as_array() {
                            for v in val_arr {
                                if let Some(s) = v.as_str() {
                                    raw_args.push(replace(s));
                                }
                            }
                        }
                    }
                }
            }

            // Safety filter: strip any lingering unresolved placeholders like "${...}"
            // and their preceding flags (e.g. "--quickPlayPath" followed by "${quickPlayPath}")
            let mut sanitized_args = Vec::new();
            let mut skip_next = false;
            for j in 0..raw_args.len() {
                if skip_next {
                    skip_next = false;
                    continue;
                }
                let cur = &raw_args[j];
                let next = raw_args.get(j + 1);
                if cur.starts_with("--") && next.map(|n| n.starts_with("${") && n.ends_with('}')).unwrap_or(false) {
                    skip_next = true;
                    continue;
                }
                if cur.starts_with("${") && cur.ends_with('}') {
                    continue;
                }
                sanitized_args.push(cur.clone());
            }

            // Direct server join args
            if let Some(srv) = server {
                if let Some((host, port)) = Self::parse_server_address(srv) {
                    if !host.is_empty() {
                        sanitized_args.push("--server".to_string());
                        sanitized_args.push(host);
                        sanitized_args.push("--port".to_string());
                        sanitized_args.push(port);
                    }
                }
            }

            return sanitized_args;
        }

        // Legacy format (pre-1.13): minecraftArguments string
        if let Some(legacy) = meta["minecraftArguments"].as_str() {
            let substituted = replace(legacy);

            let mut current = String::new();
            let mut in_quotes = false;
            let mut quote_char = ' ';

            for ch in substituted.chars() {
                match ch {
                    '"' | '\'' if in_quotes && ch == quote_char => {
                        in_quotes = false;
                    }
                    '"' | '\'' if !in_quotes => {
                        in_quotes = true;
                        quote_char = ch;
                    }
                    ' ' | '\t' if !in_quotes => {
                        if !current.is_empty() {
                            if !(current.starts_with("${") && current.ends_with('}')) {
                                raw_args.push(current);
                            }
                            current = String::new();
                        }
                    }
                    _ => {
                        current.push(ch);
                    }
                }
            }
            if !current.is_empty() && !(current.starts_with("${") && current.ends_with('}')) {
                raw_args.push(current);
            }
        }

        // Direct server join args for legacy format
        if let Some(srv) = server {
            if let Some((host, port)) = Self::parse_server_address(srv) {
                if !host.is_empty() {
                    raw_args.push("--server".to_string());
                    raw_args.push(host);
                    raw_args.push("--port".to_string());
                    raw_args.push(port);
                }
            }
        }

        raw_args
    }

    pub fn parse_server_address(srv: &str) -> Option<(String, String)> {
        let srv = srv.trim();
        if srv.is_empty() {
            return None;
        }
        let (host, raw_port) = if srv.starts_with('[') {
            if let Some(end_bracket) = srv.find(']') {
                let host = &srv[1..end_bracket];
                let rest = &srv[end_bracket + 1..];
                let port = rest.strip_prefix(':').unwrap_or("25565");
                (host.trim(), port.trim())
            } else {
                return None;
            }
        } else if let Some((h, p)) = srv.split_once(':') {
            (h.trim(), p.trim())
        } else {
            (srv, "25565")
        };

        if host.is_empty() {
            return None;
        }

        let port_num = raw_port.parse::<u16>().ok().unwrap_or(25565);
        if port_num == 0 {
            return None;
        }

        Some((host.to_string(), port_num.to_string()))
    }
}

/// Default Minecraft game directory based on OS
pub fn default_game_dir() -> String {
    if cfg!(target_os = "windows") {
        format!(
            "{}\\AppData\\Roaming\\.craft-launcher",
            std::env::var("USERPROFILE").unwrap_or_else(|_| "C:\\Users\\User".to_string())
        )
    } else if cfg!(target_os = "macos") {
        format!(
            "{}/Library/Application Support/craft-launcher",
            std::env::var("HOME").unwrap_or_else(|_| "~".to_string())
        )
    } else {
        format!(
            "{}/.craft-launcher",
            std::env::var("HOME").unwrap_or_else(|_| "~".to_string())
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_jvm_args_with_rules() {
        let meta = serde_json::json!({
            "assetIndex": { "id": "1.20" },
            "arguments": {
                "jvm": [
                    "-Xmx4G",
                    {
                        "rules": [
                            {
                                "action": "allow",
                                "os": { "name": "windows" }
                            }
                        ],
                        "value": "-XX:HeapDumpPath=C:\\dumps"
                    },
                    {
                        "rules": [
                            {
                                "action": "allow",
                                "os": { "name": "osx" }
                            }
                        ],
                        "value": "-XstartOnFirstThread"
                    }
                ]
            }
        });

        let mut args = Vec::new();
        LaunchBuilder::parse_jvm_args_from_meta(&meta, &mut args, "C:\\game", "1.20.1");

        assert!(args.contains(&"-Xmx4G".to_string()));
        if cfg!(target_os = "windows") {
            assert!(args.contains(&"-XX:HeapDumpPath=C:\\dumps".to_string()));
            assert!(!args.contains(&"-XstartOnFirstThread".to_string()));
        } else if cfg!(target_os = "macos") {
            assert!(args.contains(&"-XstartOnFirstThread".to_string()));
            assert!(!args.contains(&"-XX:HeapDumpPath=C:\\dumps".to_string()));
        }
    }

    #[test]
    fn test_extra_jvm_args_security_filter() {
        let input = "-XX:+UseG1GC -agentpath:C:\\evil.dll -Xrunjdwp -Xbootclasspath/a:evil.jar -Djava.system.class.loader=evil.Loader -XX:OnError=\"calc\" -Dmy.prop=123 ; rm -rf / -Xms1G";
        let mut filtered = Vec::new();
        for arg in input.split_whitespace() {
            if let Some(safe) = LaunchBuilder::sanitize_jvm_arg(arg) {
                filtered.push(safe);
            }
        }

        assert_eq!(filtered, vec!["-XX:+UseG1GC", "-Dmy.prop=123", "-Xms1G"]);
    }

    #[test]
    fn test_game_args_filters_unsupported_features() {
        let meta = serde_json::json!({
            "assetIndex": { "id": "29" },
            "arguments": {
                "game": [
                    "--username", "${auth_player_name}",
                    {
                        "rules": [
                            {
                                "action": "allow",
                                "features": { "has_custom_resolution": true }
                            }
                        ],
                        "value": ["--width", "${resolution_width}"]
                    },
                    {
                        "rules": [
                            {
                                "action": "allow",
                                "features": { "is_demo_user": true }
                            }
                        ],
                        "value": "--demo"
                    },
                    "--launchTarget", "forge_client"
                ]
            }
        });

        let args = LaunchBuilder::build_game_args(
            &meta,
            "Steve",
            "1234",
            "token",
            "C:\\game",
            "C:\\game\\assets",
            "29",
            "1.21.11",
            None,
        );

        assert!(args.contains(&"Steve".to_string()));
        assert!(args.contains(&"forge_client".to_string()));
        // Ensure --width, ${resolution_width}, and --demo are not present
        assert!(!args.contains(&"--width".to_string()));
        assert!(!args.contains(&"${resolution_width}".to_string()));
        assert!(!args.contains(&"--demo".to_string()));
    }

    #[test]
    fn test_build_game_args_server() {
        let meta = serde_json::json!({
            "arguments": {
                "game": ["--username", "${auth_player_name}"]
            }
        });

        // Test with host and port
        let args = LaunchBuilder::build_game_args(
            &meta,
            "Steve",
            "1234",
            "token",
            "C:\\game",
            "C:\\game\\assets",
            "29",
            "1.21.11",
            Some("mc.example.com:25567"),
        );

        assert!(args.contains(&"--server".to_string()));
        assert!(args.contains(&"mc.example.com".to_string()));
        assert!(args.contains(&"--port".to_string()));
        assert!(args.contains(&"25567".to_string()));

        // Test with host only (default port 25565)
        let args2 = LaunchBuilder::build_game_args(
            &meta,
            "Steve",
            "1234",
            "token",
            "C:\\game",
            "C:\\game\\assets",
            "29",
            "1.21.11",
            Some("play.hypixel.net"),
        );

        assert!(args2.contains(&"--server".to_string()));
        assert!(args2.contains(&"play.hypixel.net".to_string()));
        assert!(args2.contains(&"--port".to_string()));
        assert!(args2.contains(&"25565".to_string()));

        // Test with IPv6 host and port
        let args3 = LaunchBuilder::build_game_args(
            &meta,
            "Steve",
            "1234",
            "token",
            "C:\\game",
            "C:\\game\\assets",
            "29",
            "1.21.11",
            Some("[2001:db8::1]:25569"),
        );

        assert!(args3.contains(&"--server".to_string()));
        assert!(args3.contains(&"2001:db8::1".to_string()));
        assert!(args3.contains(&"--port".to_string()));
        assert!(args3.contains(&"25569".to_string()));
    }

    #[test]
    fn test_running_game_count() {
        let initial = get_running_game_count();
        ACTIVE_GAME_PROCESSES.fetch_add(1, Ordering::SeqCst);
        assert_eq!(get_running_game_count(), initial + 1);
        ACTIVE_GAME_PROCESSES.fetch_sub(1, Ordering::SeqCst);
        assert_eq!(get_running_game_count(), initial);
    }

    #[test]
    fn test_parse_server_address() {
        assert_eq!(LaunchBuilder::parse_server_address("play.example.com"), Some(("play.example.com".to_string(), "25565".to_string())));
        assert_eq!(LaunchBuilder::parse_server_address("play.example.com:25567"), Some(("play.example.com".to_string(), "25567".to_string())));
        assert_eq!(LaunchBuilder::parse_server_address("[2001:db8::1]:25569"), Some(("2001:db8::1".to_string(), "25569".to_string())));
        assert_eq!(LaunchBuilder::parse_server_address("play.example.com:invalid"), Some(("play.example.com".to_string(), "25565".to_string())));
        assert_eq!(LaunchBuilder::parse_server_address(""), None);
    }
}
