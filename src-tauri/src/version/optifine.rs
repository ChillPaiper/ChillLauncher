use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use tauri::Emitter;

const MAX_INSTALLER_SIZE: u64 = 64 * 1024 * 1024;
const MAX_CATALOG_SIZE: usize = 2 * 1024 * 1024;

pub(super) struct DownloadedInstaller {
    folder: PathBuf,
    pub(super) path: PathBuf,
}

struct PartialPatchedJar {
    path: PathBuf,
    keep: bool,
}

impl Drop for PartialPatchedJar {
    fn drop(&mut self) {
        if !self.keep {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

impl Drop for DownloadedInstaller {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_dir(&self.folder);
    }
}

fn listed_installer(html: &str, mc_version: &str) -> Result<String, String> {
    let heading = format!("<h2>Minecraft {mc_version}</h2>");
    let start = html.find(&heading).ok_or_else(|| {
        format!("Для Minecraft {mc_version} пока нет OptiFine в официальном каталоге")
    })? + heading.len();
    let rest = &html[start..];
    let section = &rest[..rest.find("<h2>").unwrap_or(rest.len())];
    let mut preview = None;
    for part in section.split("adloadx?f=").skip(1) {
        let Some(end) = part.find(".jar") else {
            continue;
        };
        let filename = &part[..end + 4];
        if !filename
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'.')
        {
            continue;
        }
        if optifine_name(Path::new(filename), mc_version).is_err() {
            continue;
        }
        if !filename.starts_with("preview_") {
            return Ok(filename.to_owned());
        }
        if preview.is_none() {
            preview = Some(filename.to_owned());
        }
    }
    preview.ok_or_else(|| format!("Для Minecraft {mc_version} нет доступного установщика OptiFine"))
}

fn download_token(html: &str, filename: &str) -> Result<String, String> {
    for separator in ["&x=", "&amp;x="] {
        let marker = format!("downloadx?f={filename}{separator}");
        if let Some(start) = html.find(&marker) {
            let token: String = html[start + marker.len()..]
                .chars()
                .take_while(|c| c.is_ascii_hexdigit())
                .take(64)
                .collect();
            if token.len() == 32 {
                return Ok(token);
            }
        }
    }
    Err("Официальный сайт OptiFine не выдал ссылку на JAR".into())
}

async fn official_page(client: &reqwest::Client, url: &str) -> Result<String, String> {
    let response = client
        .get(super::mirror::transport_url(url).map_err(|e| e.to_string())?)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !response.status().is_success()
        || response
            .content_length()
            .is_some_and(|n| n > MAX_CATALOG_SIZE as u64)
    {
        return Err(format!(
            "OptiFine: официальный каталог недоступен ({})",
            response.status()
        ));
    }
    let body = response.bytes().await.map_err(|e| e.to_string())?;
    if body.len() > MAX_CATALOG_SIZE {
        return Err("Ответ OptiFine слишком большой".into());
    }
    String::from_utf8(body.to_vec()).map_err(|e| e.to_string())
}

pub(super) async fn download_installer(
    versions: &Path,
    mc_version: &str,
    requested_filename: Option<&str>,
) -> Result<DownloadedInstaller, String> {
    let client = reqwest::Client::builder()
        .user_agent("ChillLauncher/1.6.8")
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(std::time::Duration::from_secs(20))
        .timeout(std::time::Duration::from_secs(180))
        .build()
        .map_err(|e| e.to_string())?;
    let catalog = official_page(&client, "https://optifine.net/downloads").await?;
    let filename = if let Some(requested) = requested_filename {
        optifine_name(Path::new(requested), mc_version)?;
        if !catalog.contains(&format!("adloadx?f={requested}")) {
            return Err(
                "Совместимая сборка OptiFine больше не доступна в официальном каталоге".into(),
            );
        }
        requested.to_owned()
    } else {
        listed_installer(&catalog, mc_version)?
    };
    let landing_url = format!("https://optifine.net/adloadx?f={filename}");
    let landing = official_page(&client, &landing_url).await?;
    let token = download_token(&landing, &filename)?;
    let file_url = format!("https://optifine.net/downloadx?f={filename}&x={token}");
    let mut response = client
        .get(super::mirror::transport_url(&file_url).map_err(|e| e.to_string())?)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !response.status().is_success()
        || response
            .content_length()
            .is_some_and(|n| n > MAX_INSTALLER_SIZE)
    {
        return Err(format!("OptiFine: JAR не скачался ({})", response.status()));
    }
    let folder = versions.join(format!(".chilllauncher-optifine-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&folder).map_err(|e| e.to_string())?;
    let installer = DownloadedInstaller {
        path: folder.join(filename),
        folder,
    };
    let mut output = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&installer.path)
        .map_err(|e| e.to_string())?;
    let mut size = 0_u64;
    while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
        size += chunk.len() as u64;
        if size > MAX_INSTALLER_SIZE {
            return Err("JAR OptiFine слишком большой".into());
        }
        output.write_all(&chunk).map_err(|e| e.to_string())?;
    }
    output.sync_all().map_err(|e| e.to_string())?;
    if size < 100_000 {
        return Err("OptiFine вернул неполный JAR".into());
    }
    Ok(installer)
}

fn ordinary_file(path: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err("Expected a regular file".into());
    }
    Ok(())
}

pub(super) fn optifine_name(path: &Path, mc_version: &str) -> Result<String, String> {
    let name = path
        .file_name()
        .and_then(|x| x.to_str())
        .ok_or("Invalid installer filename")?;
    let name = name.strip_prefix("preview_").unwrap_or(name);
    let prefix = format!("OptiFine_{mc_version}_");
    let suffix = name
        .strip_prefix(&prefix)
        .and_then(|x| x.strip_suffix(".jar"))
        .ok_or("Choose the OptiFine installer for the selected Minecraft version")?;
    if suffix.is_empty()
        || suffix.len() > 64
        || !suffix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
    {
        return Err("Invalid OptiFine version name".into());
    }
    Ok(format!("{mc_version}_{suffix}"))
}

pub(super) fn inspect_installer(
    path: &Path,
    mc_version: &str,
) -> Result<(Option<(String, Vec<u8>)>, u32), String> {
    ordinary_file(path)?;
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.len() < 100_000 || meta.len() > MAX_INSTALLER_SIZE {
        return Err("OptiFine installer size is invalid".into());
    }
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    if archive.len() > 15_000 {
        return Err("OptiFine installer has too many entries".into());
    }
    let patcher_java = {
        let mut patcher = archive
            .by_name("optifine/Patcher.class")
            .map_err(|_| "Selected JAR does not contain the OptiFine patcher")?;
        let mut header = [0_u8; 8];
        patcher.read_exact(&mut header).map_err(|e| e.to_string())?;
        let class_version = u16::from_be_bytes([header[6], header[7]]);
        if header[..4] != [0xca, 0xfe, 0xba, 0xbe] || !(49..=70).contains(&class_version) {
            return Err("OptiFine patcher has an unsupported Java class version".into());
        }
        u32::from(class_version) - 44
    };
    let config_name = [
        "srg/net/optifine/Config.class",
        "notch/net/optifine/Config.class",
        "net/optifine/Config.class",
        "Config.class",
    ]
    .into_iter()
    .find(|candidate| archive.file_names().any(|name| name == *candidate))
    .ok_or("OptiFine installer has no version metadata")?;
    let config = archive
        .by_name(config_name)
        .map_err(|_| "Selected JAR is not an OptiFine installer".to_string())?;
    let mut config_bytes = Vec::new();
    (&mut config.take(2 * 1024 * 1024))
        .read_to_end(&mut config_bytes)
        .map_err(|e| e.to_string())?;
    if !config_bytes
        .windows(mc_version.len())
        .any(|window| window == mc_version.as_bytes())
    {
        return Err("Installer metadata does not match the selected Minecraft version".into());
    }
    let wrapper_name = archive
        .file_names()
        .find(|name| {
            name.starts_with("launchwrapper-of-") && name.ends_with(".jar") && !name.contains('/')
        })
        .map(str::to_owned);
    if let Some(name) = wrapper_name {
        let version = name
            .trim_start_matches("launchwrapper-of-")
            .trim_end_matches(".jar")
            .to_owned();
        if version.is_empty()
            || version.len() > 30
            || !version
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.')
        {
            return Err("Invalid bundled launchwrapper version".into());
        }
        let entry = archive.by_name(&name).map_err(|e| e.to_string())?;
        let mut bytes = Vec::new();
        entry
            .take(8 * 1024 * 1024)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if !bytes.starts_with(b"PK") || bytes.len() < 10_000 {
            return Err("Invalid bundled launchwrapper".into());
        }
        Ok((Some((version, bytes)), patcher_java))
    } else {
        Ok((None, patcher_java))
    }
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if path.exists() {
        return Err(format!("File already exists: {}", path.display()));
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| e.to_string())?;
    file.write_all(bytes).map_err(|e| e.to_string())?;
    file.sync_all().map_err(|e| e.to_string())
}

fn base_profile(game_root: &Path, mc_version: &str) -> Result<Value, String> {
    let folder = crate::path_safety::child_directory(game_root, &["versions", mc_version], false)
        .map_err(|e| e.to_string())?;
    let path = folder.join("vanilla.json");
    let path = if path.exists() {
        path
    } else {
        folder.join(format!("{mc_version}.json"))
    };
    ordinary_file(&path)?;
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    if bytes.len() > 16 * 1024 * 1024 {
        return Err("Minecraft profile is too large".into());
    }
    serde_json::from_slice(&bytes).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn install_optifine(
    app: tauri::AppHandle,
    game_dir: String,
    version_id: String,
) -> Result<bool, String> {
    crate::version::installed::validate_version_id(&version_id)?;
    let root = crate::path_safety::game_directory(&game_dir, false).map_err(|e| e.to_string())?;
    let _install_guard = crate::download::downloader::VersionInstallGuard::acquire(
        root.to_str().ok_or("Invalid game directory")?,
        &version_id,
    )
    .map_err(|e| e.to_string())?;
    let versions = crate::path_safety::child_directory(&root, &["versions", &version_id], false)
        .map_err(|e| e.to_string())?;
    let client_jar = versions.join(format!("{version_id}.jar"));
    ordinary_file(&client_jar)?;
    let optifine_profile = versions.join("optifine.json");
    if optifine_profile.exists() {
        return Err("OptiFine is already installed for this version".into());
    }
    crate::download::progress::emit_status(&app, "Скачивание OptiFine с официального сайта...");
    let downloaded = download_installer(&versions, &version_id, None).await?;
    let installer = downloaded.path.as_path();
    let optifine_version = optifine_name(installer, &version_id)?;
    let (bundled_wrapper, patcher_java) = inspect_installer(installer, &version_id)?;
    crate::download::progress::emit_status(&app, "Установка OptiFine...");
    let libraries = crate::path_safety::child_directory(&root, &["libraries"], true)
        .map_err(|e| e.to_string())?;
    let of_folder = crate::path_safety::child_directory(
        &libraries,
        &["optifine", "OptiFine", &optifine_version],
        true,
    )
    .map_err(|e| e.to_string())?;
    let of_filename = format!("OptiFine-{optifine_version}.jar");
    let patched = of_folder.join(&of_filename);
    if patched.exists() {
        return Err("OptiFine library is already present; remove it before retrying".into());
    }
    let mut patched_guard = PartialPatchedJar {
        path: patched.clone(),
        keep: false,
    };
    let required_java = crate::java::runtime::mc_version_to_java_major(&version_id);
    let java = if let Some(existing) =
        crate::java::runtime::find_existing_java_for_tool(&root, patcher_java, required_java)
    {
        existing
    } else {
        crate::java::runtime::find_or_install_java(&app, &root, required_java.max(patcher_java))
            .await
            .map_err(|e| e.to_string())?
    };
    app.emit("optifine-stage", json!({ "stage": "patching" }))
        .ok();
    let mut command = tokio::process::Command::new(java);
    command
        .arg("-cp")
        .arg(installer)
        .arg("optifine.Patcher")
        .arg(&client_jar)
        .arg(installer)
        .arg(&patched)
        .current_dir(&root)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        command.as_std_mut().creation_flags(CREATE_NO_WINDOW);
    }
    command.kill_on_drop(true);
    let output = tokio::time::timeout(std::time::Duration::from_secs(300), command.output())
        .await
        .map_err(|_| "OptiFine patcher timed out".to_string())?
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.lines().rev().find(|line| !line.trim().is_empty());
        return Err(match detail {
            Some(line) => format!("OptiFine patcher failed ({}): {}", output.status, line),
            None => format!("OptiFine patcher failed: {}", output.status),
        });
    }
    ordinary_file(&patched)?;
    if std::fs::metadata(&patched)
        .map_err(|e| e.to_string())?
        .len()
        < 100_000
    {
        return Err("OptiFine patcher produced an incomplete JAR".into());
    }
    let (wrapper_name, wrapper_path) = if let Some((version, bytes)) = bundled_wrapper {
        let folder = crate::path_safety::child_directory(
            &libraries,
            &["optifine", "launchwrapper-of", &version],
            true,
        )
        .map_err(|e| e.to_string())?;
        let filename = format!("launchwrapper-of-{version}.jar");
        let destination = folder.join(&filename);
        if !destination.exists() {
            write_new(&destination, &bytes)?;
        }
        (
            format!("optifine:launchwrapper-of:{version}"),
            format!("optifine/launchwrapper-of/{version}/{filename}"),
        )
    } else {
        let folder = crate::path_safety::child_directory(
            &libraries,
            &["net", "minecraft", "launchwrapper", "1.12"],
            true,
        )
        .map_err(|e| e.to_string())?;
        let destination = folder.join("launchwrapper-1.12.jar");
        if !destination.exists() {
            let url = "https://libraries.minecraft.net/net/minecraft/launchwrapper/1.12/launchwrapper-1.12.jar";
            let response =
                reqwest::get(super::mirror::transport_url(url).map_err(|e| e.to_string())?)
                    .await
                    .map_err(|e| e.to_string())?;
            if !response.status().is_success()
                || response
                    .content_length()
                    .is_some_and(|n| n > 8 * 1024 * 1024)
            {
                return Err("Could not download Mojang launchwrapper".into());
            }
            let bytes = response.bytes().await.map_err(|e| e.to_string())?;
            if bytes.len() < 10_000 || bytes.len() > 8 * 1024 * 1024 || !bytes.starts_with(b"PK") {
                return Err("Mojang launchwrapper response is invalid".into());
            }
            write_new(&destination, &bytes)?;
        }
        (
            "net.minecraft:launchwrapper:1.12".to_string(),
            "net/minecraft/launchwrapper/1.12/launchwrapper-1.12.jar".to_string(),
        )
    };
    let mut profile = base_profile(&root, &version_id)?;
    profile["id"] = json!(format!("{version_id}-OptiFine"));
    profile["mainClass"] = json!("net.minecraft.launchwrapper.Launch");
    let libs = profile["libraries"]
        .as_array_mut()
        .ok_or("Minecraft profile has no libraries")?;
    libs.push(json!({"name": wrapper_name, "downloads": {"artifact": {"path": wrapper_path}}}));
    libs.push(json!({"name": format!("optifine:OptiFine:{optifine_version}"), "downloads": {"artifact": {"path": format!("optifine/OptiFine/{optifine_version}/{of_filename}")}}}));
    if let Some(game_args) = profile["arguments"]["game"].as_array_mut() {
        game_args.push(json!("--tweakClass"));
        game_args.push(json!("optifine.OptiFineTweaker"));
    } else if let Some(legacy_args) = profile["minecraftArguments"].as_str() {
        profile["minecraftArguments"] = json!(format!(
            "{legacy_args} --tweakClass optifine.OptiFineTweaker"
        ));
    } else {
        return Err("Minecraft profile has no game arguments".into());
    }
    let bytes = serde_json::to_vec_pretty(&profile).map_err(|e| e.to_string())?;
    write_new(&optifine_profile, &bytes)?;
    patched_guard.keep = true;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::{download_token, listed_installer, optifine_name};
    use std::path::Path;

    #[test]
    fn installer_must_match_selected_minecraft_version() {
        assert_eq!(
            optifine_name(
                Path::new("preview_OptiFine_1.21.1_HD_U_J1_pre1.jar"),
                "1.21.1"
            )
            .unwrap(),
            "1.21.1_HD_U_J1_pre1"
        );
        assert!(optifine_name(Path::new("OptiFine_1.20.1_HD_U_I6.jar"), "1.21.1").is_err());
        assert!(optifine_name(Path::new("Other_1.21.1.jar"), "1.21.1").is_err());
    }

    #[test]
    fn catalog_prefers_stable_and_never_uses_another_minecraft_version() {
        let html = concat!(
            "<h2>Minecraft 1.21.1</h2>",
            "<a href='adloadx?f=preview_OptiFine_1.21.1_HD_U_J2_pre1.jar'>preview</a>",
            "<a href='adloadx?f=OptiFine_1.21.1_HD_U_J1.jar'>stable</a>",
            "<h2>Minecraft 1.20.1</h2>",
            "<a href='adloadx?f=OptiFine_1.20.1_HD_U_I6.jar'>other</a>"
        );
        assert_eq!(
            listed_installer(html, "1.21.1").unwrap(),
            "OptiFine_1.21.1_HD_U_J1.jar"
        );
        assert_eq!(
            listed_installer(html, "1.20.1").unwrap(),
            "OptiFine_1.20.1_HD_U_I6.jar"
        );
        assert!(listed_installer(html, "1.21.2").is_err());
    }

    #[test]
    fn official_landing_page_token_is_required() {
        let name = "OptiFine_1.21.1_HD_U_J1.jar";
        let html = "<a href='downloadx?f=OptiFine_1.21.1_HD_U_J1.jar&x=7b43480e6ccf26bad872c4c71322ac60'>Download</a>";
        assert_eq!(
            download_token(html, name).unwrap(),
            "7b43480e6ccf26bad872c4c71322ac60"
        );
        assert!(download_token(html, "OptiFine_1.20.1_HD_U_I6.jar").is_err());
    }
}
