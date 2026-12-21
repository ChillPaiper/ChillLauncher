use crate::error::LauncherError;
use futures::StreamExt;
use std::io::{Read, Write};
/// Minecraft game launch argument builder and process spawner.
///
/// Constructs the full JVM command line and launches Minecraft as a child process.
/// Supports Microsoft, Offline, and Ely.by (via authlib-injector) account types.
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tauri::Emitter;

pub fn get_running_game_count() -> usize {
    super::window_behavior::running_count()
}

const AUTHLIB_INJECTOR_JAR: &str = "authlib-injector.jar";
const AUTHLIB_METADATA_URL: &str = "https://authlib-injector.yushi.moe/artifact/latest.json";
const ELYBY_AUTHLIB_HOST: &str = "https://account.ely.by/api/authlib-injector/";
const MAX_AUTHLIB_METADATA_SIZE: u64 = 256 * 1024;
const MAX_AUTHLIB_JAR_SIZE: u64 = 32 * 1024 * 1024;
const MAX_VERSION_PROFILE_SIZE: u64 = 16 * 1024 * 1024;
const MAX_NATIVE_ARCHIVE_ENTRIES: usize = 10_000;
const MAX_NATIVE_ENTRY_SIZE: u64 = 128 * 1024 * 1024;
const MAX_NATIVE_TOTAL_SIZE: u64 = 512 * 1024 * 1024;

struct TemporaryLaunchFile(PathBuf);

impl Drop for TemporaryLaunchFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

struct TemporaryLaunchDirectory(PathBuf);

impl Drop for TemporaryLaunchDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub struct LaunchBuilder;

impl LaunchBuilder {
    fn read_version_profile(path: &Path) -> Result<Option<serde_json::Value>, LauncherError> {
        let metadata = match std::fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
            return Err(LauncherError::Launch(format!(
                "Version profile is not a regular file: {}",
                path.display()
            )));
        }
        if metadata.len() > MAX_VERSION_PROFILE_SIZE {
            return Err(LauncherError::Launch(format!(
                "Version profile is too large: {}",
                path.display()
            )));
        }
        let content = std::fs::read(path)?;
        if content.len() as u64 > MAX_VERSION_PROFILE_SIZE {
            return Err(LauncherError::Launch(format!(
                "Version profile is too large: {}",
                path.display()
            )));
        }
        let profile: serde_json::Value = serde_json::from_slice(&content).map_err(|error| {
            LauncherError::Launch(format!(
                "Invalid version profile {}: {error}",
                path.display()
            ))
        })?;
        if !profile.is_object() {
            return Err(LauncherError::Launch(format!(
                "Version profile is not a JSON object: {}",
                path.display()
            )));
        }
        Ok(Some(profile))
    }

    fn trusted_authlib_url(raw: &str) -> bool {
        reqwest::Url::parse(raw)
            .ok()
            .filter(|url| url.scheme() == "https")
            .and_then(|url| {
                url.host_str().map(|host| {
                    host == "authlib-injector.yushi.moe" || host.ends_with(".yushi.moe")
                })
            })
            .unwrap_or(false)
    }

    async fn response_bytes_limited(
        response: reqwest::Response,
        limit: u64,
        description: &str,
    ) -> Result<Vec<u8>, LauncherError> {
        if !response.status().is_success() {
            return Err(LauncherError::Launch(format!(
                "{} failed with HTTP {}",
                description,
                response.status()
            )));
        }
        if response
            .content_length()
            .is_some_and(|length| length > limit)
        {
            return Err(LauncherError::Launch(format!(
                "{} is too large",
                description
            )));
        }
        let mut bytes = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk?;
            let next_size = (bytes.len() as u64)
                .checked_add(chunk.len() as u64)
                .ok_or_else(|| LauncherError::Launch(format!("{} size overflow", description)))?;
            if next_size > limit {
                return Err(LauncherError::Launch(format!(
                    "{} is too large",
                    description
                )));
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }

    fn sha256_file(path: &Path) -> Result<String, LauncherError> {
        use sha2::{Digest, Sha256};
        let mut file = std::fs::File::open(path)?;
        let mut digest = Sha256::new();
        let mut buffer = [0u8; 64 * 1024];
        loop {
            let read = file.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            digest.update(&buffer[..read]);
        }
        Ok(hex::encode(digest.finalize()))
    }

    async fn ensure_authlib_injector(game_dir: &str) -> Result<String, LauncherError> {
        use sha2::{Digest, Sha256};
        let client = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(10))
            .timeout(std::time::Duration::from_secs(60))
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                if LaunchBuilder::trusted_authlib_url(attempt.url().as_str()) {
                    attempt.follow()
                } else {
                    attempt.stop()
                }
            }))
            .build()?;
        let metadata_response = client.get(AUTHLIB_METADATA_URL).send().await?;
        let metadata_bytes = Self::response_bytes_limited(
            metadata_response,
            MAX_AUTHLIB_METADATA_SIZE,
            "authlib-injector metadata",
        )
        .await?;
        let metadata: serde_json::Value = serde_json::from_slice(&metadata_bytes)?;
        let download_url = metadata["download_url"]
            .as_str()
            .filter(|url| Self::trusted_authlib_url(url))
            .ok_or_else(|| {
                LauncherError::Launch("Untrusted authlib-injector download URL".to_string())
            })?;
        let expected_sha256 = metadata["checksums"]["sha256"]
            .as_str()
            .filter(|hash| hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .ok_or_else(|| {
                LauncherError::Launch("Invalid authlib-injector checksum".to_string())
            })?;

        let injector_path = Path::new(game_dir).join(AUTHLIB_INJECTOR_JAR);
        match std::fs::symlink_metadata(&injector_path) {
            Ok(file_meta) => {
                if file_meta.file_type().is_symlink() || !file_meta.file_type().is_file() {
                    return Err(LauncherError::Launch(
                        "authlib-injector path is not a regular file".to_string(),
                    ));
                }
                if file_meta.len() >= 50_000
                    && Self::sha256_file(&injector_path)?.eq_ignore_ascii_case(expected_sha256)
                {
                    return Ok(injector_path.to_string_lossy().to_string());
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }

        let jar_response = client.get(download_url).send().await?;
        let bytes = Self::response_bytes_limited(
            jar_response,
            MAX_AUTHLIB_JAR_SIZE,
            "authlib-injector JAR",
        )
        .await?;
        let actual_sha256 = hex::encode(Sha256::digest(&bytes));
        if bytes.len() < 50_000 || !actual_sha256.eq_ignore_ascii_case(expected_sha256) {
            return Err(LauncherError::Launch(
                "authlib-injector checksum verification failed".to_string(),
            ));
        }

        let unique = uuid::Uuid::new_v4().simple().to_string();
        let temp_path = Path::new(game_dir).join(format!(".authlib-injector.{}.tmp", unique));
        let backup_path = Path::new(game_dir).join(format!(".authlib-injector.{}.backup", unique));
        let _temporary_guard = TemporaryLaunchFile(temp_path.clone());
        let mut temp = std::fs::File::options()
            .write(true)
            .create_new(true)
            .open(&temp_path)?;
        temp.write_all(&bytes)?;
        temp.sync_all()?;
        drop(temp);

        let had_existing = injector_path.exists();
        if had_existing {
            std::fs::rename(&injector_path, &backup_path)?;
        }
        if let Err(error) = std::fs::rename(&temp_path, &injector_path) {
            let restore_error = had_existing
                .then(|| std::fs::rename(&backup_path, &injector_path).err())
                .flatten();
            return Err(LauncherError::Launch(restore_error.map_or_else(
                || format!("Failed to install authlib-injector: {}", error),
                |restore| {
                    format!(
                    "Failed to install authlib-injector: {}; failed to restore previous file: {}",
                    error, restore
                )
                },
            )));
        }
        if had_existing {
            std::fs::remove_file(&backup_path).map_err(|error| {
                LauncherError::Launch(format!(
                    "authlib-injector was installed, but its obsolete backup could not be removed: {}",
                    error
                ))
            })?;
        }
        Ok(injector_path.to_string_lossy().to_string())
    }

    pub fn resolve_version_meta(
        game_dir: &str,
        version_id: &str,
        loader: Option<&str>,
    ) -> Result<serde_json::Value, LauncherError> {
        crate::version::installed::validate_version_id(version_id)
            .map_err(LauncherError::Launch)?;
        let game_root = Path::new(game_dir);
        let versions_parent = game_root.join("versions");
        let version_dir = versions_parent.join(version_id);
        let mut candidate_paths = match loader {
            Some("fabric") => vec![
                version_dir.join("fabric.json"),
                versions_parent
                    .join(format!("{}-fabric", version_id))
                    .join(format!("{}-fabric.json", version_id)),
            ],
            Some("forge") => vec![
                version_dir.join("forge.json"),
                version_dir.join(format!("{version_id}.json")),
            ],
            Some("neoforge") => vec![
                version_dir.join("neoforge.json"),
                version_dir.join(format!("{version_id}.json")),
            ],
            Some("optifine") => vec![version_dir.join("optifine.json")],
            Some("forgeoptifine") => vec![version_dir.join("forgeoptifine.json")],
            Some("vanilla") | None => vec![
                version_dir.join("vanilla.json"),
                version_dir.join(format!("{}.json", version_id)),
            ],
            Some(_) => {
                return Err(LauncherError::Launch("Unsupported mod loader".to_string()));
            }
        };

        if matches!(loader, Some("forge" | "neoforge")) {
            let entries = std::fs::read_dir(&versions_parent).map_err(|error| {
                LauncherError::Launch(format!("Failed to read installed versions: {error}"))
            })?;
            for (index, entry) in entries.enumerate() {
                if index >= 10_000 {
                    return Err(LauncherError::Launch(
                        "Installed versions directory contains too many entries".to_string(),
                    ));
                }
                let entry = entry?;
                let file_type = entry.file_type()?;
                if file_type.is_symlink() || !file_type.is_dir() {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                if loader == Some("forge")
                    && crate::version::installed::matches_forge_version(&name, version_id)
                {
                    candidate_paths.push(entry.path().join(format!("{}.json", name)));
                } else if loader == Some("neoforge") && name.starts_with("neoforge-") {
                    let profile_path = entry.path().join(format!("{}.json", name));
                    if let Some(profile) = Self::read_version_profile(&profile_path)? {
                        if profile["inheritsFrom"].as_str() == Some(version_id) {
                            candidate_paths.push(profile_path);
                        }
                    }
                }
            }
        }

        let requested_loader = loader.unwrap_or("vanilla");
        for path in candidate_paths {
            if let Some(profile) = Self::read_version_profile(&path)? {
                if crate::version::installed::profile_matches_loader(&profile, requested_loader) {
                    return Ok(profile);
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
        window_behavior: super::window_behavior::WindowBehavior,
        build: Option<&str>,
        chill_profile: Option<&str>,
    ) -> Result<(), LauncherError> {
        crate::version::installed::validate_version_id(version_id)
            .map_err(LauncherError::Launch)?;
        if !matches!(
            loader,
            None | Some("vanilla" | "fabric" | "forge" | "neoforge" | "optifine" | "forgeoptifine")
        ) {
            return Err(LauncherError::Launch("Unsupported mod loader".to_string()));
        }
        let maximum_ram = crate::memory::maximum(crate::java::runtime::get_system_ram_mb());
        if !(512..=maximum_ram).contains(&ram_mb) {
            return Err(LauncherError::Launch(format!(
                "Requested memory must be between 512 MB and {maximum_ram} MB"
            )));
        }
        if extra_jvm_args.len() > 16 * 1024 {
            return Err(LauncherError::Launch(
                "Additional JVM arguments are too long".to_string(),
            ));
        }
        if let Some(server) = server {
            if server.len() > 512 || Self::parse_server_address(server).is_none() {
                return Err(LauncherError::Launch(
                    "Server address is invalid".to_string(),
                ));
            }
        }
        let canonical_game_dir = crate::path_safety::game_directory(game_dir, false)?;
        // assets, libraries, версии и Java берутся из проверенного кеша CL.
        // Сохранения, настройки и моды располагаются в отдельной рабочей папке.
        let play_root = if let Some(id) = chill_profile {
            crate::path_safety::child_directory(&canonical_game_dir, &[".chilllauncher", "servers", id], true)?
        } else {
            canonical_game_dir.clone()
        };
        let play_dir = play_root.to_string_lossy();
        let game_dir_storage = canonical_game_dir.to_string_lossy().into_owned();
        let game_dir = game_dir_storage.as_str();
        let versions_dir =
            crate::path_safety::child_directory(&canonical_game_dir, &["versions"], false)?;
        crate::path_safety::child_directory(&versions_dir, &[version_id], false)?;
        crate::path_safety::child_directory(&canonical_game_dir, &["libraries"], false)?;
        crate::path_safety::child_directory(&canonical_game_dir, &["assets"], false)?;

        let requested_uuid = account["uuid"]
            .as_str()
            .ok_or_else(|| LauncherError::Auth("Account UUID is missing".to_string()))?;
        uuid::Uuid::parse_str(requested_uuid)
            .map_err(|_| LauncherError::Auth("Account UUID is invalid".to_string()))?;
        let stored_accounts = crate::storage::accounts::AccountStorage::load_all()?;
        let account = stored_accounts
            .as_array()
            .and_then(|accounts| {
                accounts
                    .iter()
                    .find(|stored| stored["uuid"].as_str() == Some(requested_uuid))
            })
            .cloned()
            .ok_or_else(|| {
                LauncherError::Auth("Account is not stored in this launcher".to_string())
            })?;

        let meta = Self::resolve_version_meta(game_dir, version_id, loader)?;
        let required_java = meta["javaVersion"]["majorVersion"]
            .as_u64()
            .map(|v| v as u32)
            .unwrap_or_else(|| crate::java::runtime::mc_version_to_java_major(version_id));
        let java =
            crate::java::runtime::find_or_install_java(&app, &canonical_game_dir, required_java)
                .await?;

        // Extract account info
        let account_type = account["type"]
            .as_str()
            .filter(|value| matches!(*value, "offline" | "microsoft" | "elyby"))
            .ok_or_else(|| LauncherError::Auth("Stored account type is invalid".to_string()))?;
        let username = account["username"]
            .as_str()
            .ok_or_else(|| LauncherError::Auth("Stored account username is missing".to_string()))?;
        if !(2..=16).contains(&username.len())
            || !username
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || character == '_')
        {
            return Err(LauncherError::Auth(
                "Stored account username is invalid".to_string(),
            ));
        }
        let base_uuid = account["uuid"]
            .as_str()
            .ok_or_else(|| LauncherError::Auth("Stored account UUID is missing".to_string()))?;

        let raw_model = account["skin_model"]
            .as_str()
            .map(|s| s.to_string())
            .unwrap_or_else(|| "classic".to_string());

        let model =
            if raw_model.eq_ignore_ascii_case("slim") || raw_model.eq_ignore_ascii_case("alex") {
                "slim"
            } else {
                "classic"
            };

        // Determine if custom skin is active
        let stored_skin_exists = crate::storage::skins::skins_dir()
            .map_err(LauncherError::Storage)?
            .join(format!("{}.png", base_uuid))
            .exists();
        let has_custom_skin =
            account["has_custom_skin"].as_bool().unwrap_or(false) || stored_skin_exists;

        // Strictly use deterministic Mojang base_uuid to preserve player saves (<world>/playerdata/<uuid>.dat),
        // advancements, and prevent multiplayer / LAN session UUID mismatches.
        let launch_uuid = base_uuid.to_string();

        // Sync custom skin for offline account
        if account_type == "offline" && has_custom_skin {
            crate::storage::skins::SkinStorage::sync_skin_to_game(
                &play_dir, base_uuid, username, model, version_id,
            )
            .map_err(|error| {
                LauncherError::Launch(format!("Failed to apply custom skin: {error}"))
            })?;
        } else {
            crate::storage::skins::SkinStorage::remove_skin_from_game(
                &play_dir,
                Some(version_id),
                Some(base_uuid),
                Some(username),
            )
            .map_err(|error| {
                LauncherError::Launch(format!("Failed to remove custom skin: {error}"))
            })?;
        }

        // Determine skin display name for pre-launch logging
        let skin_filename = if has_custom_skin {
            account["skin_filename"]
                .as_str()
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("{}.png", base_uuid))
        } else {
            if model == "slim" {
                "default (Alex)".to_string()
            } else {
                "default (Steve)".to_string()
            }
        };

        let model_display = if model == "slim" { "SLIM" } else { "CLASSIC" };

        // Retrieve access token from OS keyring if omitted or placeholder to keep JS memory clean
        let mut access_token = account["access_token"].as_str().unwrap_or("0").to_string();
        if account_type == "microsoft" {
            let expires_at = account
                .get("expires_at")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            let now = chrono::Utc::now().timestamp();
            let needs_refresh = access_token == "0"
                || access_token.is_empty()
                || access_token == "***"
                || (expires_at > 0 && now >= expires_at - 300);

            if needs_refresh {
                let mut refreshed = false;
                if let Some(refresh_token) =
                    crate::storage::accounts::get_account_token(base_uuid, "refresh_token")?
                {
                    if let Ok(new_profile) =
                        crate::auth::microsoft::MicrosoftAuth::refresh_session(&refresh_token).await
                    {
                        if let Some(token) = new_profile
                            .get("access_token")
                            .and_then(|value| value.as_str())
                            .map(str::to_string)
                        {
                            crate::storage::accounts::AccountStorage::save(new_profile)?;
                            access_token = token;
                            refreshed = true;
                        }
                    }
                }
                if !refreshed && expires_at > 0 && now >= expires_at {
                    return Err(LauncherError::Auth(
                        "Сессия Microsoft устарела. Не удалось обновить токен — пожалуйста, выполните повторный вход в аккаунт.".to_string(),
                    ));
                }
            }

            if access_token.is_empty() || access_token == "0" || access_token == "***" {
                if let Some(token) =
                    crate::storage::accounts::get_account_token(base_uuid, "access_token")?
                {
                    access_token = token;
                }
            }
            if access_token.is_empty() || access_token == "0" || access_token == "***" {
                return Err(LauncherError::Auth(
                    "Токен доступа Microsoft отсутствует. Пожалуйста, выполните повторный вход в аккаунт.".to_string(),
                ));
            }
        } else if (access_token == "0" || access_token.is_empty() || access_token == "***")
            && account_type != "offline"
        {
            if let Some(token) =
                crate::storage::accounts::get_account_token(base_uuid, "access_token")?
            {
                access_token = token;
            }
        }

        // Validate Ely.by session token freshness before launching
        if account_type == "elyby" {
            let expires_at = account.get("expires_at").and_then(|value| value.as_i64());
            if expires_at.is_some_and(|expiry| chrono::Utc::now().timestamp() >= expiry - 300) {
                let refresh_token =
                    crate::storage::accounts::get_account_token(base_uuid, "refresh_token")?
                        .ok_or_else(|| {
                            LauncherError::Auth(
                                "Сессия Ely.by истекла. Войдите через браузер снова.".to_string(),
                            )
                        })?;
                let refreshed = crate::auth::elyby_broker::refresh_session(&refresh_token).await?;
                if refreshed["uuid"].as_str() != Some(base_uuid) {
                    return Err(LauncherError::Auth(
                        "Ely.by вернул другой профиль при обновлении сессии".to_string(),
                    ));
                }
                access_token = refreshed["access_token"]
                    .as_str()
                    .ok_or_else(|| {
                        LauncherError::Auth("Ely.by не вернул токен доступа".to_string())
                    })?
                    .to_string();
                crate::storage::accounts::AccountStorage::save(refreshed)?;
            }
            if access_token.is_empty() || access_token == "0" || access_token == "***" {
                return Err(LauncherError::Auth(
                    "Токен Ely.by отсутствует. Войдите в аккаунт снова.".to_string(),
                ));
            }
            if !crate::auth::elyby::ElybyAuth::validate_token(&access_token).await {
                return Err(LauncherError::Auth(
                    "Сессия Ely.by устарела или недействительна. Пожалуйста, войдите в аккаунт заново.".to_string(),
                ));
            }
        }

        // Build classpath
        let classpath = Self::build_classpath(&meta, game_dir, version_id)?;

        // Give every game process its own native and temporary directories. This
        // avoids stale DLLs, works with Unicode game paths and keeps simultaneous
        // launches from deleting each other's runtime files.
        let runtime_root = crate::path_safety::child_directory(
            &canonical_game_dir,
            &[".chilllauncher", "runtime"],
            true,
        )?;
        let launch_id = uuid::Uuid::new_v4().simple().to_string();
        let launch_runtime_path =
            crate::path_safety::child_directory(&runtime_root, &[&launch_id], true)?;
        let launch_runtime_guard = TemporaryLaunchDirectory(launch_runtime_path.clone());
        let natives_path =
            crate::path_safety::child_directory(&launch_runtime_path, &["natives"], true)?;
        let temp_path = crate::path_safety::child_directory(&launch_runtime_path, &["temp"], true)?;
        let natives_dir = natives_path.to_string_lossy().into_owned();
        let temp_dir = temp_path.to_string_lossy().into_owned();
        Self::extract_natives(&meta, game_dir, &natives_dir)?;

        // Main class
        let main_class = meta["mainClass"].as_str().ok_or_else(|| {
            LauncherError::Launch("Version metadata has no main class".to_string())
        })?;
        if main_class.is_empty()
            || main_class.len() > 512
            || main_class.split('.').any(|component| {
                component.is_empty()
                    || !component.chars().all(|character| {
                        character.is_ascii_alphanumeric() || matches!(character, '_' | '$')
                    })
            })
        {
            return Err(LauncherError::Launch(
                "Version metadata has an invalid main class".to_string(),
            ));
        }
        let main_class = main_class.to_string();

        // Build JVM args
        let mut jvm_args: Vec<String> = Vec::new();

        // Memory (ensure Xms <= Xmx so JVM does not crash on low RAM settings)
        let xms = std::cmp::min(512, ram_mb);
        jvm_args.push(format!("-Xms{}m", xms));
        jvm_args.push(format!("-Xmx{}m", ram_mb));

        // Disable Mojang cryptographic chat signing & secure profile enforcement for offline and Ely.by accounts.
        // Prevents connection rejection and "Invalid session / Verify username" for players joining on LAN or servers.
        if account_type == "offline" || account_type == "elyby" {
            jvm_args.push("-Dmojang.chat.require_signature=false".to_string());
        }

        // Authlib-injector for Ely.by
        if account_type == "elyby" {
            let injector_path = Self::ensure_authlib_injector(game_dir).await?;
            jvm_args.push(format!(
                "-javaagent:{}={}",
                injector_path, ELYBY_AUTHLIB_HOST
            ));
        }

        // Natives path
        jvm_args.push(format!("-Djava.library.path={}", natives_dir));
        jvm_args.push(format!("-Dorg.lwjgl.librarypath={}", natives_dir));
        jvm_args.push(format!(
            "-Dorg.lwjgl.system.SharedLibraryExtractPath={}",
            natives_dir
        ));
        jvm_args.push(format!("-Djava.io.tmpdir={}", temp_dir));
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
        Self::parse_jvm_args_from_meta(&meta, &mut jvm_args, game_dir, version_id)?;

        // Legacy Minecraft versions rely on Mojang's hardened Log4j XML file.
        // Only accept the exact supported JVM property and a plain filename;
        // the metadata file may also be edited locally.
        if let Some(log_file) = meta["logging"]["client"]["file"].as_object() {
            let id = log_file
                .get("id")
                .and_then(|value| value.as_str())
                .ok_or_else(|| {
                    LauncherError::Launch("Logging configuration has no filename".to_string())
                })?;
            let id_path = Path::new(id);
            if id.is_empty()
                || id.contains(':')
                || id_path.components().count() != 1
                || !id_path
                    .components()
                    .all(|component| matches!(component, std::path::Component::Normal(_)))
            {
                return Err(LauncherError::Launch(
                    "Unsafe logging configuration filename".to_string(),
                ));
            }

            let logging_path = Path::new(game_dir)
                .join("assets")
                .join("log_configs")
                .join(id);
            if !logging_path.is_file() {
                return Err(LauncherError::Launch(
                    "Required security logging configuration is missing; reinstall this Minecraft version".to_string(),
                ));
            }
            match meta["logging"]["client"]["argument"].as_str() {
                Some("-Dlog4j.configurationFile=${path}") => {
                    jvm_args.push(format!(
                        "-Dlog4j.configurationFile={}",
                        logging_path.to_string_lossy()
                    ));
                }
                Some(_) => {
                    return Err(LauncherError::Launch(
                        "Unsafe logging JVM argument in version metadata".to_string(),
                    ));
                }
                None => {
                    return Err(LauncherError::Launch(
                        "Logging configuration has no JVM argument".to_string(),
                    ));
                }
            }
        }

        // Classpath handling (Windows command line length protection)
        // Keep the argument file isolated per launch, including when two game
        // processes start at the same time.
        if cfg!(target_os = "windows") && classpath.len() > 8000 {
            if required_java >= 9 {
                let cp_file = launch_runtime_path.join("classpath.args");
                let formatted_cp = format!("-cp\n\"{}\"\n", classpath.replace('\\', "\\\\"));
                std::fs::write(&cp_file, formatted_cp).map_err(|error| {
                    LauncherError::Launch(format!(
                        "Не удалось подготовить classpath для запуска Minecraft: {error}"
                    ))
                })?;
                jvm_args.push(format!("@{}", cp_file.to_string_lossy()));
            } else {
                let pathing_jar = launch_runtime_path.join("classpath.jar");
                Self::create_pathing_jar(&classpath, &pathing_jar)?;
                jvm_args.push("-cp".to_string());
                jvm_args.push(pathing_jar.to_string_lossy().into_owned());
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
            &launch_uuid,
            &access_token,
            &play_dir,
            &assets_dir,
            asset_index,
            version_id,
            server,
            account_type,
        )?;

        jvm_args.extend(game_args);

        // Explicit pre-launch logging (User Requirement 5)
        println!("Skin: {}", skin_filename);
        println!("Model: {}", model_display);

        // Spawn process with piped stdout/stderr (rotate debug log on each launch to prevent unbounded growth)
        let log_path = format!("{}/launcher_debug.log", play_dir);
        let old_log_path = format!("{}/launcher_debug.old.log", play_dir);
        if Path::new(&log_path).exists() {
            let _ = std::fs::remove_file(&old_log_path);
            let _ = std::fs::rename(&log_path, &old_log_path);
        }
        let log_file = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&log_path)
            .map_err(|e| LauncherError::Launch(format!("Failed to create log file: {}", e)))?;
        let log_file = Arc::new(Mutex::new(log_file));

        use std::io::Write;
        // Redact access tokens from logs to avoid token leakage (Medium vuln fix)
        let safe_args: Vec<String> = jvm_args
            .iter()
            .map(|a| {
                if !access_token.is_empty()
                    && access_token.len() > 3
                    && access_token != "0"
                    && access_token != "***"
                    && a.contains(&access_token)
                {
                    a.replace(&access_token, "[REDACTED]")
                } else {
                    a.clone()
                }
            })
            .collect();

        let game_java = crate::java::runtime::game_java_binary(&java);
        crate::java::runtime::prefer_high_performance_gpu(&game_java);

        if let Ok(mut file) = log_file.lock() {
            let _ = writeln!(file, "--- LAUNCH DEBUG ---");
            let _ = writeln!(file, "Java Path: {}", game_java);
            let _ = writeln!(file, "JVM Args: {:?}", safe_args);
            let _ = writeln!(file, "Skin: {}", skin_filename);
            let _ = writeln!(file, "Model: {}", model_display);
            let _ = writeln!(file, "--------------------\n");
        }

        let mut cmd = std::process::Command::new(&game_java);
        cmd.args(&jvm_args)
            .current_dir(&play_root)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        crate::platform::clean_child_env(&mut cmd);

        let mut child = cmd
            .spawn()
            .map_err(|e| LauncherError::Launch(format!("Failed to start Java: {}", e)))?;

        let session = crate::storage::history::begin(version_id, loader, build);
        let running_now = super::window_behavior::started(&app, window_behavior);
        let _ = app.emit(
            "game-started",
            serde_json::json!({
                "running_count": running_now
            }),
        );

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
                    let _ = app_handle.emit(
                        "game-log",
                        serde_json::json!({
                            "stream": "stdout",
                            "text": line
                        }),
                    );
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
                    let _ = app_handle.emit(
                        "game-log",
                        serde_json::json!({
                            "stream": "stderr",
                            "text": line
                        }),
                    );
                }
            });
        }

        // Monitor process exit in background thread
        {
            let app_handle = app.clone();
            std::thread::spawn(move || {
                let _launch_runtime_guard = launch_runtime_guard;
                let status = child.wait();
                if let Some(session) = session.as_deref() {
                    crate::storage::history::finish(session);
                }
                // Release temporary launch files before an optional app exit.
                drop(_launch_runtime_guard);
                match status {
                    Ok(status) => {
                        let remaining = super::window_behavior::finished(&app_handle, status.success());
                        let code = status.code().unwrap_or(-1);
                        let _ = app_handle.emit(
                            "game-exit",
                            serde_json::json!({
                                "code": code,
                                "success": status.success(),
                                "remaining_count": remaining
                            }),
                        );
                    }
                    Err(e) => {
                        let remaining = super::window_behavior::finished(&app_handle, false);
                        let _ = app_handle.emit(
                            "game-exit",
                            serde_json::json!({
                                "code": -1,
                                "error": e.to_string(),
                                "success": false,
                                "remaining_count": remaining
                            }),
                        );
                    }
                }
            });
        }

        Ok(())
    }

    fn create_pathing_jar(classpath: &str, destination: &Path) -> Result<(), LauncherError> {
        let urls = classpath
            .split(';')
            .map(|entry| {
                reqwest::Url::from_file_path(entry)
                    .map(|url| url.to_string())
                    .map_err(|_| {
                        LauncherError::Launch(format!(
                            "Не удалось преобразовать путь библиотеки для Java 8: {entry}"
                        ))
                    })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let logical_line = format!("Class-Path: {}", urls.join(" "));
        let mut manifest = String::from("Manifest-Version: 1.0\r\n");
        let mut remaining = logical_line.as_str();
        let mut continuation = false;
        while !remaining.is_empty() {
            let available = if continuation { 69 } else { 70 };
            let take = remaining.len().min(available);
            if continuation {
                manifest.push(' ');
            }
            manifest.push_str(&remaining[..take]);
            manifest.push_str("\r\n");
            remaining = &remaining[take..];
            continuation = true;
        }
        manifest.push_str("\r\n");

        let file = std::fs::File::options()
            .write(true)
            .create_new(true)
            .open(destination)?;
        let mut archive = zip::ZipWriter::new(file);
        archive
            .start_file(
                "META-INF/MANIFEST.MF",
                zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Stored),
            )
            .map_err(|error| LauncherError::Launch(format!("Pathing JAR error: {error}")))?;
        archive.write_all(manifest.as_bytes())?;
        archive
            .finish()
            .map_err(|error| LauncherError::Launch(format!("Pathing JAR error: {error}")))?;
        Ok(())
    }

    fn build_classpath(
        meta: &serde_json::Value,
        game_dir: &str,
        version_id: &str,
    ) -> Result<String, LauncherError> {
        let separator = if cfg!(target_os = "windows") {
            ";"
        } else {
            ":"
        };
        let libs_dir = format!("{}/libraries", game_dir);

        let libraries = meta["libraries"].as_array();
        if libraries.is_some_and(|items| items.len() > 10_000) {
            return Err(LauncherError::Launch(
                "Version metadata contains too many libraries".to_string(),
            ));
        }
        if meta["arguments"]["jvm"]
            .as_array()
            .is_some_and(|items| items.len() > 2_048)
        {
            return Err(LauncherError::Launch(
                "Version metadata contains too many JVM arguments".to_string(),
            ));
        }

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
                if parts[i]
                    .chars()
                    .next()
                    .map(|c| c.is_ascii_digit())
                    .unwrap_or(false)
                {
                    id_end = i;
                } else {
                    break;
                }
            }
            let bare_name = parts[..id_end].join("-");
            let aid = if bare_name.is_empty() {
                stem.to_string()
            } else {
                bare_name
            };

            // Include directory prefix if available to prevent collision between different packages
            if segs.len() >= 2 {
                format!("{}:{}", segs[..segs.len() - 1].join("."), aid)
            } else {
                aid
            }
        };

        // Use an IndexMap-like approach: last write wins (NeoForge libs come after vanilla libs
        // in the merged `libraries` array, so they overwrite duplicates).
        let mut seen_artifact_ids: std::collections::HashMap<String, usize> =
            std::collections::HashMap::new();
        let mut entries: Vec<String> = Vec::new();

        if let Some(libs) = libraries {
            for lib in libs {
                if !crate::download::downloader::Downloader::check_rules_pub(lib) {
                    continue;
                }

                let mut lib_path = None;
                if let Some(path) = lib
                    .get("downloads")
                    .and_then(|d| d.get("artifact"))
                    .and_then(|a| a.get("path"))
                    .and_then(|p| p.as_str())
                {
                    if !crate::download::downloader::Downloader::is_safe_library_path_pub(path) {
                        return Err(LauncherError::Launch(
                            "Version metadata contains an unsafe library path".to_string(),
                        ));
                    }
                    lib_path = Some(path.to_string());
                } else if lib.get("natives").is_some()
                    || lib["downloads"]["classifiers"].is_object()
                {
                    // Older Mojang profiles list lwjgl-platform and jinput-platform
                    // only as OS-specific native archives. They have no ordinary
                    // JAR, so deriving one from their Maven name makes launch fail.
                    continue;
                } else if let Some(name) = lib.get("name").and_then(|n| n.as_str()) {
                    lib_path = crate::download::downloader::Downloader::maven_name_to_path(name);
                }

                if let Some(path) = lib_path {
                    let full = format!("{}/{}", libs_dir, path);
                    match std::fs::symlink_metadata(&full) {
                        Ok(metadata) => {
                            if metadata.file_type().is_symlink() || !metadata.file_type().is_file()
                            {
                                return Err(LauncherError::Launch(format!(
                                    "Library path is not a regular file: {}",
                                    path
                                )));
                            }
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                            return Err(LauncherError::Launch(format!(
                                "Не хватает библиотеки {path}. Переустановите выбранную версию Minecraft."
                            )));
                        }
                        Err(error) => return Err(error.into()),
                    }

                    let aid = artifact_id_from_path(&path);

                    // Skip if this artifact-id or bare name is already on the module path
                    let bare = path
                        .rsplit('/')
                        .next()
                        .and_then(|f| f.strip_suffix(".jar"))
                        .unwrap_or(&path);
                    if module_path_artifact_ids.contains(&aid)
                        || module_path_artifact_ids.contains(bare)
                    {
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
        let client_jar = format!("{}/versions/{}/{}.jar", game_dir, version_id, version_id);
        let client_metadata = std::fs::symlink_metadata(&client_jar).map_err(|error| {
            LauncherError::Launch(format!("Minecraft client JAR is unavailable: {}", error))
        })?;
        if client_metadata.file_type().is_symlink() || !client_metadata.file_type().is_file() {
            return Err(LauncherError::Launch(
                "Minecraft client JAR is not a regular file".to_string(),
            ));
        }
        entries.push(client_jar);

        let classpath = entries.join(separator);
        if classpath.len() > 2 * 1024 * 1024 {
            return Err(LauncherError::Launch(
                "Minecraft classpath is too large".to_string(),
            ));
        }
        Ok(classpath)
    }

    /// Walk the JVM arguments in the version JSON and collect artifact-IDs of all JARs
    /// that appear on the module path (-p / --module-path argument).
    fn collect_module_path_artifact_ids(
        meta: &serde_json::Value,
    ) -> std::collections::HashSet<String> {
        let mut ids = std::collections::HashSet::new();
        let separator = if cfg!(target_os = "windows") {
            ";"
        } else {
            ":"
        };

        let extract_ids = |value: &str, ids: &mut std::collections::HashSet<String>| {
            for jar_path in value.split(separator) {
                if let Some(filename) = jar_path.rsplit(['/', '\\']).next() {
                    if let Some(stem) = filename.strip_suffix(".jar") {
                        // Strip trailing version segments (digits / dots separated by '-')
                        let parts: Vec<&str> = stem.split('-').collect();
                        let mut id_end = parts.len();
                        for i in (0..parts.len()).rev() {
                            if parts[i]
                                .chars()
                                .next()
                                .map(|c| c.is_ascii_digit())
                                .unwrap_or(false)
                            {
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

        let check_arg =
            |s: &str, capture: &mut bool, ids: &mut std::collections::HashSet<String>| {
                if *capture {
                    extract_ids(s, ids);
                    *capture = false;
                } else if s == "-p" || s == "--module-path" {
                    *capture = true;
                } else if let Some(val) = s
                    .strip_prefix("-p=")
                    .or_else(|| s.strip_prefix("--module-path="))
                {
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

        if let Some(libs) = meta["libraries"].as_array() {
            if libs.len() > 10_000 {
                return Err(LauncherError::Launch(
                    "Version metadata contains too many libraries".to_string(),
                ));
            }
            for lib in libs {
                if !crate::download::downloader::Downloader::check_rules_pub(lib) {
                    continue;
                }
                if let Some(classifiers) = lib
                    .get("downloads")
                    .and_then(|d| d.get("classifiers"))
                    .and_then(|c| c.as_object())
                {
                    if let Some(key) =
                        crate::download::downloader::Downloader::native_classifier_key_pub(
                            lib,
                            classifiers,
                        )
                    {
                        if let Some(native) = classifiers.get(&key).and_then(|n| n.as_object()) {
                            if let Some(path) = native.get("path").and_then(|p| p.as_str()) {
                                if !crate::download::downloader::Downloader::is_safe_library_path_pub(path) {
                                    return Err(LauncherError::Launch(
                                        "Version metadata contains an unsafe native library path".to_string(),
                                    ));
                                }
                                let jar_path = format!("{}/{}", libs_dir, path);
                                match std::fs::symlink_metadata(&jar_path) {
                                    Ok(metadata) => {
                                        if metadata.file_type().is_symlink()
                                            || !metadata.file_type().is_file()
                                        {
                                            return Err(LauncherError::Launch(format!(
                                                "Native library is not a regular file: {}",
                                                path
                                            )));
                                        }
                                        Self::unzip_jar(&jar_path, natives_dir)?;
                                    }
                                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                                        return Err(LauncherError::Launch(format!(
                                            "Не хватает нативной библиотеки {path}. Переустановите выбранную версию Minecraft."
                                        )));
                                    }
                                    Err(error) => return Err(error.into()),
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
        if archive.len() > MAX_NATIVE_ARCHIVE_ENTRIES {
            return Err(LauncherError::Launch(
                "Native archive contains too many entries".to_string(),
            ));
        }
        let destination = Path::new(dest);
        let destination_metadata = std::fs::symlink_metadata(destination)?;
        if destination_metadata.file_type().is_symlink()
            || !destination_metadata.file_type().is_dir()
        {
            return Err(LauncherError::Launch(
                "Native extraction directory is not a regular directory".to_string(),
            ));
        }
        let mut total_size = 0u64;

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
            let name_str = safe_name.to_string_lossy().replace('\\', "/");
            if name_str.to_ascii_lowercase().starts_with("meta-inf/") || entry.is_dir() {
                continue;
            }
            if !name_str.ends_with(".dll")
                && !name_str.ends_with(".so")
                && !name_str.ends_with(".dylib")
            {
                continue;
            }

            if entry.size() > MAX_NATIVE_ENTRY_SIZE {
                return Err(LauncherError::Launch(format!(
                    "Native archive entry is too large: {}",
                    name_str
                )));
            }
            total_size = total_size
                .checked_add(entry.size())
                .ok_or_else(|| LauncherError::Launch("Native archive size overflow".to_string()))?;
            if total_size > MAX_NATIVE_TOTAL_SIZE {
                return Err(LauncherError::Launch(
                    "Native archive expands beyond the allowed size".to_string(),
                ));
            }

            let mut parent = destination.to_path_buf();
            if let Some(relative_parent) = safe_name.parent() {
                for component in relative_parent.components() {
                    let std::path::Component::Normal(part) = component else {
                        return Err(LauncherError::Launch(
                            "Native archive contains an unsafe path".to_string(),
                        ));
                    };
                    parent.push(part);
                    match std::fs::symlink_metadata(&parent) {
                        Ok(metadata) => {
                            if metadata.file_type().is_symlink() || !metadata.file_type().is_dir() {
                                return Err(LauncherError::Launch(format!(
                                    "Native extraction path is not a regular directory: {}",
                                    parent.display()
                                )));
                            }
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                            std::fs::create_dir(&parent)?;
                        }
                        Err(error) => return Err(error.into()),
                    }
                }
            }
            let out_path = destination.join(&safe_name);
            match std::fs::symlink_metadata(&out_path) {
                Ok(metadata) => {
                    if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
                        return Err(LauncherError::Launch(format!(
                            "Refusing to replace non-regular native file: {}",
                            out_path.display()
                        )));
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
            let mut out = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&out_path)?;
            let copied = std::io::copy(
                &mut entry.by_ref().take(MAX_NATIVE_ENTRY_SIZE + 1),
                &mut out,
            )?;
            if copied != entry.size() || copied > MAX_NATIVE_ENTRY_SIZE {
                return Err(LauncherError::Launch(format!(
                    "Native archive entry has an invalid size: {}",
                    name_str
                )));
            }
            out.flush()?;
            out.sync_all()?;
        }
        Ok(())
    }

    /// Validates and sanitizes a user-supplied JVM argument to prevent arbitrary code execution
    pub fn sanitize_jvm_arg(arg: &str) -> Option<String> {
        let lower = arg.to_ascii_lowercase();
        let is_dangerous = arg.len() > 512
            || lower.starts_with("-agentpath")
            || lower.starts_with("-agentlib")
            || lower.starts_with("-javaagent")
            || lower.starts_with("-xrun")
            || lower.starts_with("-xbootclasspath")
            || lower.starts_with("-xms")
            || lower.starts_with("-xmx")
            || lower.starts_with("-xss")
            || lower.starts_with("-djava.system.class.loader")
            || lower.starts_with("-xx:onerror")
            || lower.starts_with("-xx:onoutofmemoryerror")
            || lower.starts_with("-djava.security")
            || lower.starts_with("-djava.library.path")
            || lower.starts_with("-dorg.lwjgl.librarypath")
            || lower.starts_with("-xx:logfile")
            || lower.starts_with("-xx:errorfile")
            || lower.starts_with('@')
            || lower.chars().any(|c| c.is_control())
            || lower.contains('&')
            || lower.contains('|')
            || lower.contains(';')
            || lower.contains('`')
            || lower.contains('$')
            || lower.contains('(')
            || lower.contains(')')
            || lower.contains('"')
            || lower.contains('\'');
        if is_dangerous {
            return None;
        }

        let allowed_xx_flag = matches!(
            lower.as_str(),
            "-xx:+useg1gc"
                | "-xx:+usezgc"
                | "-xx:+useshenandoahgc"
                | "-xx:+alwayspretouch"
                | "-xx:+usestringdeduplication"
                | "-xx:+disableexplicitgc"
                | "-xx:+unlockexperimentalvmoptions"
                | "-xx:-omitstacktraceinfastthrow"
                | "-xx:+perfdisablesharedmem"
        );
        let numeric_value = |prefix: &str, maximum: u64| {
            lower
                .strip_prefix(prefix)
                .and_then(|value| value.parse::<u64>().ok())
                .is_some_and(|value| value <= maximum)
        };
        let allowed_numeric_xx = numeric_value("-xx:maxgcpausemillis=", 600_000)
            || numeric_value("-xx:initiatingheapoccupancypercent=", 100)
            || numeric_value("-xx:g1newsizepercent=", 100)
            || numeric_value("-xx:g1maxnewsizepercent=", 100)
            || numeric_value("-xx:parallelgcthreads=", 1024)
            || numeric_value("-xx:concgcthreads=", 1024)
            || numeric_value("-xx:tieredstoplevel=", 4)
            || numeric_value("-xx:softreflrupolicymspermb=", 1_000_000);
        let allowed_property = lower
            .strip_prefix("-d")
            .and_then(|property| property.split_once('='))
            .is_some_and(|(key, value)| {
                matches!(
                    key,
                    "file.encoding"
                        | "user.language"
                        | "user.country"
                        | "user.timezone"
                        | "java.awt.headless"
                        | "java.net.preferipv4stack"
                        | "log4j2.formatmsgnolookups"
                ) && !value.is_empty()
                    && value.len() <= 64
                    && value.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric()
                            || matches!(byte, b'.' | b'_' | b'-' | b'/' | b'+')
                    })
            });
        let allowed_module_arg = (lower.starts_with("--add-opens=")
            || lower.starts_with("--add-exports="))
            && lower.len() <= 256
            && lower.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'/' | b'=' | b'_')
            });
        let allowed = allowed_xx_flag
            || allowed_numeric_xx
            || allowed_property
            || allowed_module_arg
            || matches!(lower.as_str(), "-ea" | "-da" | "--enable-preview");

        if allowed {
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
            let os_arch = rule["os"]["arch"].as_str();

            let matches_os = match os_name {
                Some("windows") => cfg!(target_os = "windows"),
                Some("osx") => cfg!(target_os = "macos"),
                Some("linux") => cfg!(target_os = "linux"),
                None => true, // No OS filter = matches all
                _ => false,
            };

            let matches_arch = match os_arch.map(|value| {
                value
                    .trim_matches('^')
                    .trim_matches('$')
                    .to_ascii_lowercase()
            }) {
                None => true,
                Some(value) if cfg!(target_arch = "x86_64") => {
                    matches!(value.as_str(), "x86_64" | "amd64" | "x64")
                }
                Some(value) if cfg!(target_arch = "x86") => {
                    matches!(value.as_str(), "x86" | "i386" | "i686" | "32")
                }
                Some(value) if cfg!(target_arch = "aarch64") => {
                    matches!(value.as_str(), "aarch64" | "arm64")
                }
                Some(_) => false,
            };
            let matches_version = rule["os"].get("version").is_none();

            // In Mojang version JSON, rules with "features" (e.g. is_demo_user, has_custom_resolution,
            // has_quick_plays_support) only apply if those specific launcher features are enabled.
            // Since we do not pass custom resolutions or demo mode, any rule requiring features evaluates to false.
            let matches_features = match rule.get("features").and_then(|f| f.as_object()) {
                Some(features) => features
                    .values()
                    .all(|required| required.as_bool() == Some(false)),
                None => true,
            };

            if matches_os && matches_arch && matches_version && matches_features {
                allowed = action == "allow";
            }
        }

        allowed
    }

    fn metadata_jvm_arg_allowed(argument: &str) -> bool {
        if argument.is_empty()
            || argument.len() > 8192
            || argument.chars().any(char::is_control)
            || argument.contains("${")
            || argument.starts_with('@')
        {
            return false;
        }
        let lower = argument.to_ascii_lowercase();
        if let Some(heap_dump_name) = lower.strip_prefix("-xx:heapdumppath=") {
            // Mojang's official Windows profile uses a plain filename here to work around
            // problematic Intel drivers. Keep that compatibility without allowing a
            // downloaded profile to write to an arbitrary path.
            return !heap_dump_name.is_empty()
                && heap_dump_name.len() <= 192
                && !heap_dump_name.starts_with('.')
                && !heap_dump_name.contains("..")
                && (heap_dump_name.ends_with(".heapdump") || heap_dump_name.ends_with(".hprof"))
                && heap_dump_name.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b'%')
                });
        }
        let dangerous_prefixes = [
            "-javaagent",
            "-agentlib",
            "-agentpath",
            "-xrun",
            "-xbootclasspath",
            "-xmx",
            "-xms",
            "-xss",
            "-djava.library.path",
            "-dorg.lwjgl.librarypath",
            "-dsun.boot.library.path",
            "-djava.system.class.loader",
            "-djava.security.manager",
            "-djava.security.properties",
            "-djavax.net.ssl.truststore",
            "-dcom.sun.management.jmxremote",
            "-dlog4j.configuration",
            "-dlog4j.configurationfile",
            "-xx:onerror",
            "-xx:onoutofmemoryerror",
            "-xx:errorfile",
            "-xx:heapdumppath",
            "-xx:logfile",
            "-xx:startflightrecording",
            "-xx:flightrecorderoptions",
            "-xx:flags",
            "-xx:sharedarchivefile",
            "-xx:replaydatafile",
        ];
        !dangerous_prefixes
            .iter()
            .any(|prefix| lower.starts_with(prefix))
    }

    fn parse_jvm_args_from_meta(
        meta: &serde_json::Value,
        args: &mut Vec<String>,
        game_dir: &str,
        version_id: &str,
    ) -> Result<(), LauncherError> {
        let libs_dir = format!("{}/libraries", game_dir);
        let separator = if cfg!(target_os = "windows") {
            ";"
        } else {
            ":"
        };

        let replace = |s: &str| -> String {
            s.replace("${library_directory}", &libs_dir)
                .replace("${libraries_directory}", &libs_dir)
                .replace("${launcher_name}", "ChillLauncher")
                .replace("${launcher_version}", env!("CARGO_PKG_VERSION"))
                .replace("${version_name}", version_id)
                .replace(
                    "${assets_index_name}",
                    meta["assetIndex"]["id"].as_str().unwrap_or("legacy"),
                )
                .replace("${game_directory}", game_dir)
                .replace("${classpath_separator}", separator)
        };

        let mut added_count = 0usize;
        let mut added_bytes = 0usize;
        let mut add_arg = |s: &str| -> Result<(), LauncherError> {
            // Skip library/classpath args (handled separately)
            if s.contains("${classpath}") || s.contains("${natives_directory}") || s == "-cp" {
                return Ok(());
            }
            // Skip unsupported flags for older Java
            if s.contains("--sun-misc-unsafe-memory-access=allow") {
                return Ok(());
            }
            let argument = replace(s);
            if !Self::metadata_jvm_arg_allowed(&argument) {
                return Err(LauncherError::Launch(format!(
                    "Version profile contains an unsafe JVM argument: {argument}"
                )));
            }
            added_count += 1;
            added_bytes = added_bytes.saturating_add(argument.len());
            if added_count > 512 || added_bytes > 64 * 1024 {
                return Err(LauncherError::Launch(
                    "Version profile contains too many JVM arguments".to_string(),
                ));
            }
            args.push(argument);
            Ok(())
        };

        // Modern format (1.13+): arguments.jvm
        if let Some(jvm) = meta["arguments"]["jvm"].as_array() {
            for arg in jvm {
                if let Some(s) = arg.as_str() {
                    add_arg(s)?;
                } else if arg.is_object() {
                    if Self::check_arg_rules(arg) {
                        if let Some(val_str) = arg["value"].as_str() {
                            add_arg(val_str)?;
                        } else if let Some(val_arr) = arg["value"].as_array() {
                            for v in val_arr {
                                if let Some(s) = v.as_str() {
                                    add_arg(s)?;
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(())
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
        account_type: &str,
    ) -> Result<Vec<String>, LauncherError> {
        let mut raw_args: Vec<String> = Vec::new();

        if asset_index.is_empty()
            || asset_index.len() > 255
            || asset_index.contains(':')
            || Path::new(asset_index).components().count() != 1
            || !Path::new(asset_index)
                .components()
                .all(|component| matches!(component, std::path::Component::Normal(_)))
        {
            return Err(LauncherError::Launch(
                "Version metadata has an invalid asset index".to_string(),
            ));
        }
        // Mojang's pre-1.6 index maps files into the old resources directory.
        // Later legacy indexes use the virtual asset directory instead.
        let game_assets = if asset_index == "pre-1.6" {
            Path::new(game_dir).join("resources")
        } else {
            Path::new(assets_dir).join("virtual").join(asset_index)
        }
        .to_string_lossy()
        .into_owned();
        let legacy_session = format!("token:{access_token}:{uuid}");

        let user_type = match account_type {
            "microsoft" => "msa",
            "elyby" => "mojang",
            _ => "mojang",
        };

        let srv_target = server.and_then(|srv| {
            Self::parse_server_address(srv).map(|(host, port)| {
                if port == "25565" {
                    host
                } else {
                    format!("{}:{}", host, port)
                }
            })
        });

        let replace = |s: &str| -> String {
            let mut res = s
                .replace("${auth_player_name}", username)
                .replace("${auth_uuid}", uuid)
                .replace("${auth_access_token}", access_token)
                .replace("${auth_session}", &legacy_session)
                .replace("${game_directory}", game_dir)
                .replace("${assets_root}", assets_dir)
                .replace("${game_assets}", &game_assets)
                .replace("${assets_index_name}", asset_index)
                .replace("${version_name}", version_id)
                .replace("${version_type}", "release")
                .replace("${user_type}", user_type)
                .replace("${user_properties}", "{}")
                .replace("${clientid}", uuid)
                .replace("${auth_xuid}", uuid);
            if let Some(ref target) = srv_target {
                res = res.replace("${quickPlayMultiplayer}", target);
            }
            res
        };

        // Modern format (1.13+)
        if let Some(game_args) = meta["arguments"]["game"].as_array() {
            let has_quickplay_definition = game_args.iter().any(|arg| {
                if let Some(s) = arg.as_str() {
                    s.contains("quickPlayMultiplayer")
                } else if let Some(val_str) = arg.get("value").and_then(|v| v.as_str()) {
                    val_str.contains("quickPlayMultiplayer")
                } else if let Some(arr) = arg.get("value").and_then(|v| v.as_array()) {
                    arr.iter().any(|v| {
                        v.as_str()
                            .map(|s| s.contains("quickPlayMultiplayer"))
                            .unwrap_or(false)
                    })
                } else {
                    false
                }
            });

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
                if cur.starts_with("--")
                    && next
                        .map(|n| n.starts_with("${") && n.ends_with('}'))
                        .unwrap_or(false)
                {
                    skip_next = true;
                    continue;
                }
                if cur.starts_with("${") && cur.ends_with('}') {
                    continue;
                }
                sanitized_args.push(cur.clone());
            }

            // Direct server join args (MC 1.20+ uses --quickPlayMultiplayer; older versions use --server / --port)
            if let Some(srv) = server {
                if let Some((host, port)) = Self::parse_server_address(srv) {
                    if !host.is_empty() {
                        let target = if port == "25565" {
                            host.clone()
                        } else {
                            format!("{}:{}", host, port)
                        };
                        if has_quickplay_definition {
                            if !sanitized_args.iter().any(|a| a == "--quickPlayMultiplayer") {
                                sanitized_args.push("--quickPlayMultiplayer".to_string());
                                sanitized_args.push(target);
                            }
                        } else {
                            sanitized_args.push("--server".to_string());
                            sanitized_args.push(host);
                            sanitized_args.push("--port".to_string());
                            sanitized_args.push(port);
                        }
                    }
                }
            }

            return Self::validate_game_args(sanitized_args);
        }

        // Legacy format (pre-1.13): minecraftArguments string
        if let Some(legacy) = meta["minecraftArguments"].as_str() {
            let mut current = String::new();
            let mut in_quotes = false;
            let mut quote_char = ' ';

            // Split the metadata template before expanding placeholders. A game
            // directory with spaces must stay one process argument.
            for ch in legacy.chars() {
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
                            let argument = replace(&current);
                            if !(argument.starts_with("${") && argument.ends_with('}')) {
                                raw_args.push(argument);
                            }
                            current = String::new();
                        }
                    }
                    _ => {
                        current.push(ch);
                    }
                }
            }
            if !current.is_empty() {
                let argument = replace(&current);
                if !(argument.starts_with("${") && argument.ends_with('}')) {
                    raw_args.push(argument);
                }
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

        Self::validate_game_args(raw_args)
    }

    fn validate_game_args(args: Vec<String>) -> Result<Vec<String>, LauncherError> {
        if args.len() > 2_048 {
            return Err(LauncherError::Launch(
                "Version metadata contains too many game arguments".to_string(),
            ));
        }
        let mut total_size = 0usize;
        for argument in &args {
            if argument.len() > 16 * 1024
                || argument.chars().any(char::is_control)
                || argument.contains("${")
            {
                return Err(LauncherError::Launch(
                    "Version metadata contains an invalid game argument".to_string(),
                ));
            }
            total_size = total_size
                .checked_add(argument.len())
                .ok_or_else(|| LauncherError::Launch("Game argument size overflow".to_string()))?;
            if total_size > 256 * 1024 {
                return Err(LauncherError::Launch(
                    "Version metadata game arguments are too large".to_string(),
                ));
            }
        }
        Ok(args)
    }

    pub fn parse_server_address(srv: &str) -> Option<(String, String)> {
        let srv = srv.trim();
        if srv.is_empty() || srv.len() > 512 || srv.chars().any(char::is_control) {
            return None;
        }
        let (host, raw_port) = if srv.starts_with('[') {
            if let Some(end_bracket) = srv.find(']') {
                let host = &srv[1..end_bracket];
                let rest = &srv[end_bracket + 1..];
                let port = if rest.is_empty() {
                    "25565"
                } else {
                    rest.strip_prefix(':')?
                };
                (host.trim(), port.trim())
            } else {
                return None;
            }
        } else if let Some((h, p)) = srv.split_once(':') {
            (h.trim(), p.trim())
        } else {
            (srv, "25565")
        };

        if host.is_empty() || host.len() > 253 || host.chars().any(char::is_whitespace) {
            return None;
        }
        let normalized_host = if host.parse::<std::net::IpAddr>().is_ok() {
            host.to_string()
        } else {
            let domain = host.strip_suffix('.').unwrap_or(host);
            if domain.is_empty()
                || domain.split('.').any(|label| {
                    label.is_empty()
                        || label.len() > 63
                        || !label.chars().all(|character| {
                            character.is_ascii_alphanumeric() || matches!(character, '-' | '_')
                        })
                        || label.starts_with('-')
                        || label.ends_with('-')
                })
            {
                return None;
            }
            domain.to_ascii_lowercase()
        };

        let port_num = raw_port.parse::<u16>().ok()?;
        if port_num == 0 {
            return None;
        }

        Some((normalized_host, port_num.to_string()))
    }
}

/// Default Minecraft game directory based on OS
pub fn default_game_dir() -> String {
    if cfg!(target_os = "windows") {
        if let Ok(appdata) = std::env::var("APPDATA") {
            let mc = std::path::PathBuf::from(&appdata).join(".minecraft");
            if mc.exists() {
                return mc.to_string_lossy().to_string();
            }
            let craft = std::path::PathBuf::from(&appdata).join(".craft-launcher");
            if craft.exists() {
                return craft.to_string_lossy().to_string();
            }
            return mc.to_string_lossy().to_string();
        }
        let userprofile =
            std::env::var("USERPROFILE").unwrap_or_else(|_| "C:\\Users\\User".to_string());
        let mc = format!("{}\\AppData\\Roaming\\.minecraft", userprofile);
        if std::path::Path::new(&mc).exists() {
            return mc;
        }
        mc
    } else if cfg!(target_os = "macos") {
        let home = std::env::var("HOME").unwrap_or_else(|_| "~".to_string());
        let mc = std::path::PathBuf::from(&home)
            .join("Library")
            .join("Application Support")
            .join("minecraft");
        if mc.exists() {
            return mc.to_string_lossy().to_string();
        }
        format!("{}/Library/Application Support/minecraft", home)
    } else {
        let home = std::env::var("HOME").unwrap_or_else(|_| "~".to_string());
        let mc = std::path::PathBuf::from(&home).join(".minecraft");
        if mc.exists() {
            return mc.to_string_lossy().to_string();
        }
        format!("{}/.minecraft", home)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_classpath_excludes_classifier_only_native_libraries() {
        let unique = uuid::Uuid::new_v4().simple().to_string();
        let game_dir = std::env::temp_dir().join(format!("chill-legacy-classpath-{unique}"));
        let version_dir = game_dir.join("versions").join("1.7.10");
        let lwjgl_path = game_dir
            .join("libraries")
            .join("org/lwjgl/lwjgl/lwjgl/2.9.1/lwjgl-2.9.1.jar");
        std::fs::create_dir_all(&version_dir).unwrap();
        std::fs::create_dir_all(lwjgl_path.parent().unwrap()).unwrap();
        std::fs::write(version_dir.join("1.7.10.jar"), b"client").unwrap();
        std::fs::write(&lwjgl_path, b"library").unwrap();

        let metadata = serde_json::json!({
            "libraries": [
                {
                    "name": "org.lwjgl.lwjgl:lwjgl:2.9.1",
                    "downloads": {"artifact": {
                        "path": "org/lwjgl/lwjgl/lwjgl/2.9.1/lwjgl-2.9.1.jar"
                    }}
                },
                {
                    "name": "org.lwjgl.lwjgl:lwjgl-platform:2.9.1",
                    "natives": {"windows": "natives-windows"},
                    "downloads": {"classifiers": {"natives-windows": {
                        "path": "org/lwjgl/lwjgl/lwjgl-platform/2.9.1/lwjgl-platform-2.9.1-natives-windows.jar"
                    }}}
                }
            ]
        });

        let classpath =
            LaunchBuilder::build_classpath(&metadata, game_dir.to_str().unwrap(), "1.7.10")
                .unwrap();
        assert!(classpath.contains("lwjgl-2.9.1.jar"));
        assert!(classpath.contains("1.7.10.jar"));
        assert!(!classpath.contains("lwjgl-platform"));

        std::fs::remove_dir_all(game_dir).unwrap();
    }

    #[test]
    fn pre_1_6_arguments_keep_session_and_resources_path() {
        let metadata = serde_json::json!({
            "assetIndex": {"id": "pre-1.6"},
            "minecraftArguments": "${auth_player_name} ${auth_session} --gameDir ${game_directory} --assetsDir ${game_assets}"
        });
        let game_dir = "C:\\Games With Spaces\\Minecraft";
        let arguments = LaunchBuilder::build_game_args(
            &metadata,
            "Steve",
            "00000000-0000-0000-0000-000000000001",
            "session-token",
            game_dir,
            "C:\\Games With Spaces\\Minecraft\\assets",
            "pre-1.6",
            "1.2.2",
            None,
            "offline",
        )
        .unwrap();
        let resources = Path::new(game_dir).join("resources");
        assert_eq!(
            arguments,
            vec![
                "Steve",
                "token:session-token:00000000-0000-0000-0000-000000000001",
                "--gameDir",
                game_dir,
                "--assetsDir",
                resources.to_str().unwrap(),
            ]
        );
    }

    #[test]
    fn vanilla_profile_resolution_rejects_a_neoforge_main_profile() {
        let unique = uuid::Uuid::new_v4().simple().to_string();
        let game_dir = std::env::temp_dir().join(format!("chill-profile-{unique}"));
        let version_dir = game_dir.join("versions").join("1.21.1");
        std::fs::create_dir_all(&version_dir).unwrap();

        let polluted = serde_json::json!({
            "id": "1.21.1",
            "mainClass": "cpw.mods.bootstraplauncher.BootstrapLauncher",
            "_neoforge_version": "21.1.251",
            "arguments": { "game": ["--launchTarget", "neoforgeclient"] }
        });
        std::fs::write(
            version_dir.join("1.21.1.json"),
            serde_json::to_vec(&polluted).unwrap(),
        )
        .unwrap();

        assert!(LaunchBuilder::resolve_version_meta(
            game_dir.to_str().unwrap(),
            "1.21.1",
            Some("vanilla"),
        )
        .is_err());

        let vanilla = serde_json::json!({
            "id": "1.21.1",
            "mainClass": "net.minecraft.client.main.Main"
        });
        std::fs::write(
            version_dir.join("vanilla.json"),
            serde_json::to_vec(&vanilla).unwrap(),
        )
        .unwrap();
        let resolved = LaunchBuilder::resolve_version_meta(
            game_dir.to_str().unwrap(),
            "1.21.1",
            Some("vanilla"),
        )
        .unwrap();
        assert_eq!(resolved["mainClass"], "net.minecraft.client.main.Main");

        std::fs::remove_dir_all(game_dir).unwrap();
    }

    #[test]
    fn test_parse_jvm_args_with_rules() {
        let meta = serde_json::json!({
            "assetIndex": { "id": "1.20" },
            "arguments": {
                "jvm": [
                    "-Dminecraft.launcher.brand=${launcher_name}",
                    {
                        "rules": [
                            {
                                "action": "allow",
                                "os": { "name": "windows" }
                            }
                        ],
                        "value": "-XX:+UseG1GC"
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
        LaunchBuilder::parse_jvm_args_from_meta(&meta, &mut args, "C:\\game", "1.20.1").unwrap();

        assert!(args.contains(&"-Dminecraft.launcher.brand=ChillLauncher".to_string()));
        if cfg!(target_os = "windows") {
            assert!(args.contains(&"-XX:+UseG1GC".to_string()));
            assert!(!args.contains(&"-XstartOnFirstThread".to_string()));
        } else if cfg!(target_os = "macos") {
            assert!(args.contains(&"-XstartOnFirstThread".to_string()));
            assert!(!args.contains(&"-XX:+UseG1GC".to_string()));
        }

        for unsafe_argument in [
            "-Xmx999G",
            "-javaagent:evil.jar",
            "@evil.args",
            "-XX:HeapDumpPath=C:\\overwrite.bin",
            "-Djava.system.class.loader=evil.Loader",
        ] {
            let unsafe_meta = serde_json::json!({
                "arguments": { "jvm": [unsafe_argument] }
            });
            assert!(LaunchBuilder::parse_jvm_args_from_meta(
                &unsafe_meta,
                &mut Vec::new(),
                "C:\\game",
                "1.20.1",
            )
            .is_err());
        }

        let official_heap_dump = serde_json::json!({
            "arguments": {
                "jvm": ["-XX:HeapDumpPath=MojangTricksIntelDriversForPerformance_javaw.exe_minecraft.exe.heapdump"]
            }
        });
        let mut official_args = Vec::new();
        LaunchBuilder::parse_jvm_args_from_meta(
            &official_heap_dump,
            &mut official_args,
            "C:\\game",
            "1.21.11",
        )
        .unwrap();
        assert_eq!(
            official_args,
            vec!["-XX:HeapDumpPath=MojangTricksIntelDriversForPerformance_javaw.exe_minecraft.exe.heapdump"]
        );

        for unsafe_heap_dump in [
            "-XX:HeapDumpPath=..\\outside.heapdump",
            "-XX:HeapDumpPath=options.txt",
            "-XX:HeapDumpPath=C:\\outside.heapdump",
        ] {
            let unsafe_meta = serde_json::json!({
                "arguments": { "jvm": [unsafe_heap_dump] }
            });
            assert!(LaunchBuilder::parse_jvm_args_from_meta(
                &unsafe_meta,
                &mut Vec::new(),
                "C:\\game",
                "1.21.11",
            )
            .is_err());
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

        assert_eq!(filtered, vec!["-XX:+UseG1GC"]);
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
            "offline",
        )
        .unwrap();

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
            "offline",
        )
        .unwrap();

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
            "offline",
        )
        .unwrap();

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
            "offline",
        )
        .unwrap();

        assert!(args3.contains(&"--server".to_string()));
        assert!(args3.contains(&"2001:db8::1".to_string()));
        assert!(args3.contains(&"--port".to_string()));
        assert!(args3.contains(&"25569".to_string()));
    }

    #[test]
    fn test_user_type_per_account_type() {
        let meta = serde_json::json!({
            "arguments": {
                "game": ["--username", "${auth_player_name}", "--userType", "${user_type}"]
            }
        });

        // Offline account uses mojang format for modern Minecraft compatibility
        let args_offline = LaunchBuilder::build_game_args(
            &meta,
            "Steve",
            "1234",
            "token",
            "C:\\game",
            "C:\\game\\assets",
            "29",
            "1.21.1",
            None,
            "offline",
        )
        .unwrap();
        assert!(args_offline.contains(&"mojang".to_string()));

        // Ely.by account must use mojang so authlib-injector correctly intercepts session validation
        let args_elyby = LaunchBuilder::build_game_args(
            &meta,
            "Steve",
            "1234",
            "token",
            "C:\\game",
            "C:\\game\\assets",
            "29",
            "1.21.1",
            None,
            "elyby",
        )
        .unwrap();
        assert!(args_elyby.contains(&"mojang".to_string()));

        // Microsoft account should use msa (enforcing licensed online-mode)
        let args_ms = LaunchBuilder::build_game_args(
            &meta,
            "Steve",
            "1234",
            "token",
            "C:\\game",
            "C:\\game\\assets",
            "29",
            "1.21.1",
            None,
            "microsoft",
        )
        .unwrap();
        assert!(args_ms.contains(&"msa".to_string()));
    }

    #[test]
    fn test_parse_server_address() {
        assert_eq!(
            LaunchBuilder::parse_server_address("play.example.com"),
            Some(("play.example.com".to_string(), "25565".to_string()))
        );
        assert_eq!(
            LaunchBuilder::parse_server_address("play.example.com:25567"),
            Some(("play.example.com".to_string(), "25567".to_string()))
        );
        assert_eq!(
            LaunchBuilder::parse_server_address("[2001:db8::1]:25569"),
            Some(("2001:db8::1".to_string(), "25569".to_string()))
        );
        assert_eq!(
            LaunchBuilder::parse_server_address("play.example.com:invalid"),
            None
        );
        assert_eq!(
            LaunchBuilder::parse_server_address("play.example.com/path"),
            None
        );
        assert_eq!(LaunchBuilder::parse_server_address("bad host:25565"), None);
        assert_eq!(
            LaunchBuilder::parse_server_address("[2001:db8::1]suffix"),
            None
        );
        assert_eq!(LaunchBuilder::parse_server_address("example.com:0"), None);
        assert_eq!(LaunchBuilder::parse_server_address(""), None);
    }

    #[test]
    fn test_sanitize_jvm_arg_security() {
        assert!(LaunchBuilder::sanitize_jvm_arg("-Xmx2G").is_none());
        assert!(LaunchBuilder::sanitize_jvm_arg("-XX:+UseG1GC").is_some());
        assert!(LaunchBuilder::sanitize_jvm_arg("-Djava.library.path=evil").is_none());
        assert!(LaunchBuilder::sanitize_jvm_arg("-Dorg.lwjgl.librarypath=evil").is_none());
        assert!(LaunchBuilder::sanitize_jvm_arg("-XX:LogFile=C:\\pwned.log").is_none());
        assert!(LaunchBuilder::sanitize_jvm_arg("-XX:ErrorFile=C:\\pwned.log").is_none());
        assert!(LaunchBuilder::sanitize_jvm_arg("@C:\\malicious.args").is_none());
        assert!(LaunchBuilder::sanitize_jvm_arg("-javaagent:evil.jar").is_none());
        assert!(LaunchBuilder::sanitize_jvm_arg("-Dfoo=bar;calc.exe").is_none());
        assert!(LaunchBuilder::sanitize_jvm_arg("-Dcom.sun.management.jmxremote=true").is_none());
        assert!(
            LaunchBuilder::sanitize_jvm_arg("-Djavax.net.ssl.trustStore=C:\\evil.jks").is_none()
        );
        assert!(LaunchBuilder::sanitize_jvm_arg("-Xlog:gc:file=C:\\overwrite.log").is_none());
        assert!(
            LaunchBuilder::sanitize_jvm_arg("-XX:StartFlightRecording=filename=C:\\dump.jfr")
                .is_none()
        );
        assert!(LaunchBuilder::sanitize_jvm_arg("-Dfile.encoding=UTF-8").is_some());
        assert!(
            LaunchBuilder::sanitize_jvm_arg("--add-opens=java.base/java.lang=ALL-UNNAMED")
                .is_some()
        );
    }

    #[test]
    fn test_quickplay_multiplayer_support() {
        let meta = serde_json::json!({
            "arguments": {
                "game": [
                    "--username", "${auth_player_name}",
                    "--quickPlayMultiplayer", "${quickPlayMultiplayer}"
                ]
            }
        });

        let args = LaunchBuilder::build_game_args(
            &meta,
            "Player",
            "uuid",
            "tok",
            "C:\\mc",
            "C:\\mc\\assets",
            "29",
            "1.20.4",
            Some("hypixel.net:25565"),
            "offline",
        )
        .unwrap();

        assert!(args.contains(&"--quickPlayMultiplayer".to_string()));
        assert!(args.contains(&"hypixel.net".to_string()));
        assert!(!args.contains(&"--server".to_string()));
        assert!(!args.contains(&"--port".to_string()));
    }

    #[cfg(windows)]
    #[test]
    fn java_8_pathing_jar_has_a_valid_wrapped_manifest() {
        let unique = uuid::Uuid::new_v4().simple().to_string();
        let directory = std::env::temp_dir().join(format!("chill-pathing-{unique}"));
        std::fs::create_dir(&directory).unwrap();
        let destination = directory.join("classpath.jar");
        let first = directory
            .join("папка с пробелами")
            .join("first-library.jar");
        let second = directory.join("another").join("second-library.jar");
        let classpath = format!("{};{}", first.display(), second.display());

        LaunchBuilder::create_pathing_jar(&classpath, &destination).unwrap();
        let file = std::fs::File::open(&destination).unwrap();
        let mut archive = zip::ZipArchive::new(file).unwrap();
        let mut manifest = String::new();
        std::io::Read::read_to_string(
            &mut archive.by_name("META-INF/MANIFEST.MF").unwrap(),
            &mut manifest,
        )
        .unwrap();
        assert!(manifest.contains("Class-Path: file:///"));
        assert!(manifest.lines().all(|line| line.len() <= 70));
        assert!(manifest.contains("%D0%BF"));

        drop(archive);
        std::fs::remove_dir_all(directory).unwrap();
    }
}
