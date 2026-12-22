//! The update endpoint and installer origin are fixed; no frontend URL is executed.
use futures::StreamExt;
use ed25519_dalek::{Signature, VerifyingKey};

#[cfg(windows)]
#[path = "../../setup-common/authenticode.rs"]
mod authenticode;

// Only public verification material is included in the launcher. No runtime override.
const VERIFY_KEY: Option<&str> = option_env!("CHILL_UPDATE_PUBLIC_KEY");
const PUBLISHER: Option<&str> = option_env!("CHILL_UPDATE_SIGNER_SHA256");
const NOT_CONFIGURED: &str = "Для этой сборки автообновления отключены. Обнови лаунчер через GitHub Releases.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SignedRelease {
    release: Release,
    signature: String,
}

fn check_signature(signed: SignedRelease, key_hex: &str) -> Result<Release, String> {
    let bad = "Не удалось проверить подпись обновления";
    let key: [u8;32] = hex::decode(key_hex).map_err(|_| bad)?.try_into().map_err(|_| bad)?;
    let key = VerifyingKey::from_bytes(&key).map_err(|_| bad)?;
    let signature = Signature::from_slice(&hex::decode(signed.signature).map_err(|_| bad)?)
        .map_err(|_| bad)?;
    let r = signed.release;
    r.validate()?;
    // The identical ASCII format is used in design/sign-update.py.
    let msg = format!("ChillLauncher/v1\n{}\n{}\n{}\n{}\n",r.version,r.url,r.sha256,r.size);
    key.verify_strict(msg.as_bytes(), &signature).map_err(|_| bad)?;
    Ok(r)
}

fn pinned_publisher() -> Result<&'static str, String> {
    PUBLISHER.filter(|s| s.len()==64 && s.bytes().all(|c|c.is_ascii_hexdigit()))
        .ok_or_else(|| NOT_CONFIGURED.to_string())
}

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use tauri::Emitter;
use tokio::io::AsyncWriteExt;

const ORIGIN: &str = "https://download.chillpaiper.ru";
const MAX_INSTALLER: u64 = 150 * 1024 * 1024;
static INSTALLING: AtomicBool = AtomicBool::new(false);

fn require_windows_installer() -> Result<(), String> {
    if cfg!(windows) {
        Ok(())
    } else {
        Err("Install launcher updates through your Linux package manager".into())
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Release {
    version: String,
    url: String,
    sha256: String,
    size: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStatus {
    current_version: String,
    available: bool,
    release: Release,
}

fn version(value: &str) -> Option<[u32; 3]> {
    let parts: Vec<_> = value.split('.').collect();
    if parts.len() != 3
        || parts
            .iter()
            .any(|p| p.is_empty() || p.len() > 6 || !p.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    Some([
        parts[0].parse().ok()?,
        parts[1].parse().ok()?,
        parts[2].parse().ok()?,
    ])
}

impl Release {
    fn validate(&self) -> Result<(), String> {
        let expected = format!("/release-{0}/ChillLauncher-Setup-{0}.exe", self.version);
        let url = reqwest::Url::parse(&self.url).map_err(|_| "Invalid update URL")?;
        if version(&self.version).is_none()
            || self.size < 1024
            || self.size > MAX_INSTALLER
            || self.sha256.len() != 64
            || !self.sha256.bytes().all(|b| b.is_ascii_hexdigit())
            || url.scheme() != "https"
            || url.host_str() != Some("download.chillpaiper.ru")
            || url.port_or_known_default() != Some(443)
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
            || self.url != format!("{ORIGIN}{expected}") || url.path() != expected
        {
            return Err("Invalid launcher update metadata".into());
        }
        Ok(())
    }
}

fn client(timeout: u64) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(timeout))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("ChillLauncher/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| e.to_string())
}

async fn latest() -> Result<Release, String> {
    let key = VERIFY_KEY.ok_or(NOT_CONFIGURED)?;
    pinned_publisher()?;
    let response = client(20)?
        .get(format!(
            "{ORIGIN}/launcher/latest.signed.json?check={}",
            uuid::Uuid::new_v4()
        ))
        .header(reqwest::header::CACHE_CONTROL, "no-cache")
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?;
    let mut stream = response.bytes_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| e.to_string())?;
        if bytes.len() + chunk.len() > 16 * 1024 {
            return Err("Update metadata is too large".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    check_signature(serde_json::from_slice(&bytes).map_err(|e| e.to_string())?, key)
}

#[tauri::command]
pub async fn check_launcher_update() -> Result<UpdateStatus, String> {
    require_windows_installer()?;
    let release = latest().await?;
    let current = env!("CARGO_PKG_VERSION");
    Ok(UpdateStatus {
        current_version: current.into(),
        available: version(&release.version) > version(current),
        release,
    })
}

fn cache_dir() -> Result<PathBuf, String> {
    let dirs = directories::ProjectDirs::from("ru", "chillpaiper", "ChillLauncher")
        .ok_or("Update cache directory is unavailable")?;
    Ok(dirs.cache_dir().join("updates"))
}

async fn write_verified(
    response: reqwest::Response,
    release: &Release,
    part: &std::path::Path,
    progress: impl Fn(u64),
) -> Result<(), String> {
    if response.content_length().is_some_and(|n| n != release.size) {
        return Err("Update size does not match metadata".into());
    }
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(part)
        .await
        .map_err(|e| e.to_string())?;
    let mut stream = response.bytes_stream();
    let mut hash = Sha256::new();
    let mut received = 0u64;
    let mut last_percent = 101;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| e.to_string())?;
        received += chunk.len() as u64;
        if received > release.size {
            return Err("Update exceeds the expected size".into());
        }
        hash.update(&chunk);
        file.write_all(&chunk).await.map_err(|e| e.to_string())?;
        let percent = received * 100 / release.size;
        if percent != last_percent {
            progress(percent);
            last_percent = percent;
        }
    }
    if received != release.size
        || hex::encode(hash.finalize()) != release.sha256.to_ascii_lowercase()
    {
        return Err("Update checksum verification failed".into());
    }
    file.sync_all().await.map_err(|e| e.to_string())?;
    drop(file);
    Ok(())
}

struct InstallGuard;
impl Drop for InstallGuard {
    fn drop(&mut self) {
        INSTALLING.store(false, Ordering::Release);
    }
}

#[tauri::command]
pub async fn install_launcher_update(
    app: tauri::AppHandle,
    expected_version: String,
) -> Result<(), String> {
    require_windows_installer()?;
    if INSTALLING.swap(true, Ordering::AcqRel) {
        return Err("An update is already being downloaded".into());
    }
    let _guard = InstallGuard;
    // Re-fetch trusted metadata so stale dialogs and arbitrary frontend data cannot select a binary.
    let release = latest().await?;
    if release.version != expected_version
        || version(&release.version) <= version(env!("CARGO_PKG_VERSION"))
    {
        return Err("The available update changed; check for updates again".into());
    }
    let dir = cache_dir()?;
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| e.to_string())?;
    let id = uuid::Uuid::new_v4();
    let part = dir.join(format!("update-{id}.part"));
    let executable = dir.join(format!("ChillLauncher-Setup-{}-{id}.exe", release.version));
    let result = async {
        let response = client(600)?
            .get(&release.url)
            .send()
            .await
            .map_err(|e| e.to_string())?
            .error_for_status()
            .map_err(|e| e.to_string())?;
        write_verified(response, &release, &part, |percent| {
            let _ = app.emit("launcher-update-progress", percent);
        })
        .await?;
        tokio::fs::rename(&part, &executable)
            .await
            .map_err(|e| e.to_string())?;
        // A second digest check is performed on the same locked file inspected by
        // WinVerifyTrust. No writable or delete-sharing handle may coexist.
        #[cfg(windows)]
        let (_parents, _file) = {
            use std::io::{Seek, SeekFrom};
            let parents = authenticode::lock_parent_dirs(&executable)?;
            let mut file = authenticode::verified_sha256(&executable, pinned_publisher()?)?;
            file.seek(SeekFrom::Start(0)).map_err(|e|e.to_string())?;
            let mut hasher = Sha256::new();
            if std::io::copy(&mut file, &mut hasher).map_err(|e|e.to_string())? != release.size
                || !hex::encode(hasher.finalize()).eq_ignore_ascii_case(&release.sha256) {
                return Err("Контрольная сумма установщика изменилась".into());
            }
            (parents,file)
        };
        // Let the installer prefill a validated existing installation directory.
        let current_exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let install_dir = current_exe
            .parent()
            .ok_or("Launcher directory is unavailable")?;
        std::process::Command::new(&executable)
            .arg("--update-dir")
            .arg(install_dir)
            .spawn()
            .map_err(|e| format!("Could not open update installer: {e}"))?;
        app.exit(0);
        Ok::<(), String>(())
    }
    .await;
    if result.is_err() {
        let _ = tokio::fs::remove_file(&part).await;
        let _ = tokio::fs::remove_file(&executable).await;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn installer_updates_are_only_available_on_windows() {
        assert_eq!(require_windows_installer().is_ok(), cfg!(windows));
    }
    fn release() -> Release {
        Release {
            version: "1.7.8".into(),
            url: format!("{ORIGIN}/release-1.7.8/ChillLauncher-Setup-1.7.8.exe"),
            sha256: "a".repeat(64),
            size: 32_000_000,
        }
    }
    #[test]
    fn release_signature_binds_all_fields() {
        use ed25519_dalek::{Signer,SigningKey};
        let sk = SigningKey::from_bytes(&[7;32]); // deterministic fixture
        let key = hex::encode(sk.verifying_key().to_bytes());
        let r = release();
        let sig = hex::encode(sk.sign(format!("ChillLauncher/v1\n{}\n{}\n{}\n{}\n",r.version,r.url,r.sha256,r.size).as_bytes()).to_bytes());
        let signed = |r:Release| SignedRelease {release:r,signature:sig.clone()};
        assert!(check_signature(signed(r.clone()), &key).is_ok());
        let mut changed = r.clone();
        changed.size+=1;
        assert!(check_signature(signed(changed), &key).is_err());
        assert!(check_signature(signed(r), "").is_err());
    }
    #[test]
    fn compares_numeric_versions() {
        assert!(version("1.7.10") > version("1.7.8"));
        assert!(version("2.0.0") > version("1.99.99"));
        for bad in [
            "1.7",
            "1.7.8-beta",
            "v1.7.8",
            "1.7.8.0",
            "1..8",
            "9999999.0.0",
        ] {
            assert!(version(bad).is_none());
        }
    }
    #[test]
    fn rejects_external_or_mismatched_installers() {
        assert!(release().validate().is_ok());
        for url in [
            "http://download.chillpaiper.ru/release-1.7.8/ChillLauncher-Setup-1.7.8.exe",
            "https://evil.example/a.exe",
            "https://download.chillpaiper.ru/release-1.7.6/ChillLauncher-Setup-1.7.6.exe",
            "https://name@download.chillpaiper.ru/release-1.7.8/ChillLauncher-Setup-1.7.8.exe",
        ] {
            let mut r = release();
            r.url = url.into();
            assert!(r.validate().is_err());
        }
        let mut r = release();
        r.sha256 = "x".repeat(64);
        assert!(r.validate().is_err());
        let mut r = release();
        r.size = MAX_INSTALLER + 1;
        assert!(r.validate().is_err());
    }
    async fn response(body: Vec<u8>, declared: usize) -> reqwest::Response {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = vec![0u8; 4096];
            let _ = socket.read(&mut request).await.unwrap();
            socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {declared}\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
            socket.write_all(&body).await.unwrap();
            socket.shutdown().await.unwrap();
        });
        client(5)
            .unwrap()
            .get(format!("http://{address}/fixture"))
            .send()
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn accepts_exact_download_and_rejects_corruption_and_truncation() {
        let expected = vec![42u8; 4096];
        let mut r = release();
        r.size = expected.len() as u64;
        r.sha256 = hex::encode(Sha256::digest(&expected));
        let dir = std::env::temp_dir().join(format!("chill-update-test-{}", uuid::Uuid::new_v4()));
        tokio::fs::create_dir(&dir).await.unwrap();
        let path = dir.join("fixture.part");
        for (body, declared, valid) in [
            (expected.clone(), 4096, true),
            (vec![43; 4096], 4096, false),
            (vec![42; 12], 4096, false),
            (vec![42; 32], 32, false),
        ] {
            let result = write_verified(response(body, declared).await, &r, &path, |_| {}).await;
            assert_eq!(result.is_ok(), valid);
            if valid {
                assert_eq!(tokio::fs::read(&path).await.unwrap(), expected);
            }
            if path.exists() {
                tokio::fs::remove_file(&path).await.unwrap();
            }
        }
        tokio::fs::remove_dir(&dir).await.unwrap();
    }
}
