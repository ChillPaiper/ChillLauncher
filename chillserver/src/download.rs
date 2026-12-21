//! Установщик для headless Linux и локальной проверки Windows.
//! Манифесты Java те же, что в ChillLauncher/src-tauri/src/java/runtime.rs.
//! curl запускается напрямую без shell, пользовательских конфигов и переадресации.
use crate::model::{json_file, reject_symlink, save_json, sha256, write_atomic, Server};
use anyhow::{bail, ensure, Context, Result};
use chill_core::{Artifact, Engine, AGENT, JAR_LIMIT, JAVA_INDEX, MC_INDEX};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const META_LIMIT: u64 = 8 << 20;
const FILE_LIMIT: u64 = 512 << 20;
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Installed {
    pub engine: Engine,
    pub version: String,
    pub java_major: u32,
    pub sha256: String,
    pub source: Artifact,
}
pub fn trusted(url: &str) -> bool {
    url.strip_prefix("https://")
        .and_then(|v| v.split_once('/'))
        .is_some_and(|(host, _)| {
            matches!(
                host,
                "piston-meta.mojang.com"
                    | "piston-data.mojang.com"
                    | "fill.papermc.io"
                    | "fill-data.papermc.io"
                    | "api.purpurmc.org"
                    | "api.minecraftservices.com"
            )
        })
        && url
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'\\' | b'"' | b'{' | b'}' | b'[' | b']'))
}
pub(crate) fn curl(limit: u64) -> Command {
    #[cfg(windows)]
    let mut c = Command::new(
        PathBuf::from(std::env::var_os("SystemRoot").unwrap_or("C:\\Windows".into()))
            .join("System32/curl.exe"),
    );
    #[cfg(not(windows))]
    let mut c = Command::new("/usr/bin/curl");
    c.args([
        "-q",
        "--silent",
        "--show-error",
        "--fail",
        "--globoff",
        "--proto",
        "=https",
        "--connect-timeout",
        "12",
        "--max-time",
        "240",
        "--retry",
        "2",
        "--user-agent",
        AGENT,
        "--max-filesize",
    ])
    .arg(limit.to_string())
    .stdin(Stdio::null());
    c
}
fn get(url: &str, limit: u64) -> Result<Vec<u8>> {
    let seconds = if url.starts_with("https://api.minecraftservices.com/") {
        "4"
    } else if limit <= META_LIMIT {
        "16"
    } else {
        "240"
    };
    ensure!(trusted(url), "Запрещён адрес загрузки");
    // Повтор curl не должен добавлять вторую копию в тот же поток.
    let mut child = curl(limit)
        .args(["--retry", "0", "--max-time", seconds, "--url", url])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("Нужен установленный curl")?;
    let mut data = Vec::new();
    let result = child
        .stdout
        .take()
        .unwrap()
        .take(limit + 1)
        .read_to_end(&mut data);
    if result.is_err() || data.len() as u64 > limit {
        let _ = child.kill();
    }
    let status = child.wait()?;
    result?;
    ensure!(data.len() as u64 <= limit, "Слишком большой файл");
    if !status.success() {
        let host = url.split('/').nth(2).unwrap_or_default();
        let message = match status.code() {
            Some(6) => "DNS не смог найти адрес. Проверь DNS и VPN на хосте",
            Some(28) => "Истекло время ожидания. Проверь DNS, VPN и доступ в интернет на хосте",
            Some(7) => "Не удалось установить соединение",
            Some(22) => "Сервер отклонил запрос или файл не найден",
            Some(35 | 60) => "Ошибка HTTPS. Проверь время и сертификаты на хосте",
            _ => "Не удалось загрузить файл",
        };
        bail!("{host} · {message} (curl {})", status.code().unwrap_or(-1))
    }
    Ok(data)
}
fn catalog(url: &str) -> Result<Value> {
    Ok(serde_json::from_slice(&get(url, META_LIMIT)?)?)
}
fn checked(a: &Artifact, limit: u64) -> Result<Vec<u8>> {
    a.validate(limit)?;
    let bytes = get(&a.url, limit)?;
    a.verify(&bytes)?;
    Ok(bytes)
}
pub fn versions(engine: Engine) -> Result<Vec<String>> {
    engine.versions(&catalog(engine.index())?)
}
pub fn resolve(engine: Engine, version: &str) -> Result<(u32, Artifact)> {
    chill_core::validate_version(version)?;
    // Paper publishes the Java requirement itself. A separate Mojang request
    // should not be a prerequisite for installing Paper.
    if engine == Engine::Paper {
        let url = format!("{}/versions/{version}", engine.index());
        if let Ok(doc) = catalog(&url) {
            let v = &doc["version"];
            if let Some(major) = v["java"]["version"]["minimum"]
                .as_u64()
                .filter(|m| v["id"] == version && (8..=100).contains(m))
            {
                let builds = catalog(&engine.catalog_url(version)?)?;
                return Ok((major as u32, engine.jar(version, &builds)?));
            }
        }
    }
    let release = chill_core::release(&catalog(MC_INDEX)?, version)?;
    let v: Value = serde_json::from_slice(&checked(&release, META_LIMIT)?)?;
    ensure!(v["id"] == version, "Некорректная версия в каталоге Mojang");
    let major = u32::try_from(
        v["javaVersion"]["majorVersion"]
            .as_u64()
            .context("В метаданных нет версии Java")?,
    )?;
    let file = if engine == Engine::Vanilla {
        engine.jar(version, &v)?
    } else {
        engine.jar(version, &catalog(&engine.catalog_url(version)?)?)?
    };
    Ok((major, file))
}
pub fn installed(root: &Path, server: &Server) -> Result<Option<Installed>> {
    let dir = server.dir(root);
    let meta = dir.join("installation.json");
    if !meta.try_exists()? {
        return Ok(None);
    }
    let i: Installed = json_file(&meta)?;
    ensure!(
        i.engine == server.engine && i.version == server.version,
        "Нужно конвертировать мир вместо подмены ядра"
    );
    Ok(Some(i))
}
pub fn jar_path(root: &Path, i: &Installed) -> Result<PathBuf> {
    ensure!(
        i.sha256.len() == 64 && i.sha256.bytes().all(|b| b.is_ascii_hexdigit()),
        "Неверный ID JAR"
    );
    Ok(root.join("jars").join(format!("{}.jar", i.sha256)))
}
pub fn install(root: &Path, server: &Server) -> Result<Installed> {
    server.check_origin(root)?;
    let pinned = installed(root, server)?;
    let (major, source) = if let Some(i) = &pinned {
        let jar = jar_path(root, i)?;
        if jar.try_exists()? {
            ensure!(
                sha256(&jar)? == i.sha256,
                "JAR повреждён. Удали повреждённый файл из кеша и повтори установку"
            );
            return Ok(i.clone());
        }
        (i.java_major, i.source.clone())
    } else if let Some(i) = cached_installation(root, server)? {
        save_json(&server.dir(root).join("installation.json"), &i)?;
        return Ok(i);
    } else {
        resolve(server.engine, &server.version)?
    };
    let bytes = get(&source.url, JAR_LIMIT)?;
    source.verify_jar(&bytes)?;
    use sha2::Digest;
    let digest = hex::encode(sha2::Sha256::digest(&bytes));
    if let Some(i) = pinned {
        ensure!(
            digest == i.sha256,
            "Контрольная сумма отличается от закреплённой версии"
        )
    }
    let i = Installed {
        engine: server.engine,
        version: server.version.clone(),
        java_major: major,
        source,
        sha256: digest,
    };
    let target = jar_path(root, &i)?;
    if !target.try_exists()? {
        write_atomic(&target, &bytes)?
    }
    ensure!(sha256(&target)? == i.sha256, "Повреждён кеш JAR");
    save_json(&server.dir(root).join("installation.json"), &i)?;
    Ok(i)
}

// Only reuse a pinned build of the exact engine and release. A new world
// keeps its own identity, EULA, configuration, plug-ins and signing keys.
fn cached_installation(root: &Path, server: &Server) -> Result<Option<Installed>> {
    for other in crate::model::list(root)? {
        if other.server_id == server.server_id
            || other.engine != server.engine
            || other.version != server.version
        {
            continue;
        }
        let Ok(Some(i)) = installed(root, &other) else {
            continue;
        };
        if !trusted(&i.source.url) || i.source.validate(JAR_LIMIT).is_err() {
            continue;
        }
        let Ok(jar) = jar_path(root, &i) else {
            continue;
        };
        if !regular_jar(&jar) {
            continue;
        }
        let Ok(bytes) = fs::read(&jar) else { continue };
        use sha2::Digest;
        if i.source.verify_jar(&bytes).is_ok()
            && hex::encode(sha2::Sha256::digest(&bytes)) == i.sha256
        {
            return Ok(Some(i));
        }
    }
    Ok(None)
}

fn regular_jar(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|m| m.is_file() && (100_000..=JAR_LIMIT).contains(&m.len()))
}

// Paperclip needs the original Mojang server too. Trust only the SHA-256
// embedded in the verified distribution. Never copy a world's patched code.
pub(crate) fn seed_paperclip(root: &Path, s: &Server, jar: &Path) -> Result<()> {
    if s.engine == Engine::Vanilla {
        return Ok(());
    }
    let Ok(mut zip) = zip::ZipArchive::new(fs::File::open(jar)?) else {
        return Ok(());
    };
    let Ok(entry) = zip.by_name("META-INF/download-context") else {
        return Ok(());
    };
    let mut context = String::new();
    entry.take(4096).read_to_string(&mut context)?;
    let mut fields = context.trim().split('\t');
    let Some(hash) = fields
        .next()
        .filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
    else {
        return Ok(());
    };
    let name = format!("mojang_{}.jar", s.version);
    if fields.nth(1) != Some(&name) {
        return Ok(());
    }
    let cache = s.data(root).join("cache");
    if cache.try_exists()? {
        reject_symlink(&cache)?;
    }
    let target = cache.join(&name);
    if target.try_exists()? {
        reject_symlink(&target)?;
        if regular_jar(&target) && sha256(&target)? == hash {
            return Ok(());
        }
    }
    for other in crate::model::list(root)? {
        if other.server_id == s.server_id || other.version != s.version {
            continue;
        }
        let data = other.data(root);
        let folder = data.join("cache");
        let file = folder.join(&name);
        if reject_symlink(&data).is_err() || reject_symlink(&folder).is_err() || !regular_jar(&file)
        {
            continue;
        }
        let Ok(bytes) = fs::read(file) else { continue };
        use sha2::Digest;
        if hex::encode(sha2::Sha256::digest(&bytes)) == hash {
            write_atomic(&target, &bytes)?;
            break;
        }
    }
    Ok(())
}

fn parse_major(s: &str) -> Option<u32> {
    let s = s.trim().trim_start_matches('"');
    let s = s.strip_prefix("1.").unwrap_or(s);
    s.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}
fn matches_java(cmd: &Path, major: u32) -> bool {
    let Ok(result) = Command::new(cmd)
        .arg("-version")
        .stdin(Stdio::null())
        .output()
    else {
        return false;
    };
    result.status.success()
        && [result.stderr, result.stdout].iter().any(|b| {
            String::from_utf8_lossy(b).lines().any(|l| {
                l.split_once("version \"").and_then(|(_, v)| parse_major(v)) == Some(major)
            })
        })
}
fn java_bin() -> &'static str {
    if cfg!(windows) {
        "bin/java.exe"
    } else {
        "bin/java"
    }
}
fn runtime_manifest(index: &Value, platform: &str, major: u32) -> Result<Artifact> {
    let pick = index[platform]
        .as_object()
        .context("Нет платформы Java")?
        .values()
        .flat_map(|x| x.as_array().into_iter().flatten())
        .filter(|e| e["version"]["name"].as_str().and_then(parse_major) == Some(major))
        .max_by_key(|e| e["version"]["released"].as_str().unwrap_or(""))
        .with_context(|| format!("Для {platform} не найдена Java {major}"))?;
    Artifact::mojang(&pick["manifest"], 32 << 20)
}
fn safe_relative(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 512
        && path.split('/').all(|c| {
            !c.is_empty()
                && c != "."
                && c != ".."
                && !c.ends_with('.')
                && c.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        })
}
fn relative_link(link: &str, target: &str) -> Result<PathBuf> {
    let mut path = PathBuf::from(link);
    path.pop();
    for piece in target.split('/') {
        match piece {
            ".." => ensure!(path.pop(), "Ссылка за пределы Java"),
            "." => {}
            p if safe_relative(p) => path.push(p),
            _ => bail!("Недопустимая ссылка Java"),
        }
    }
    Ok(path)
}
fn download_batch(files: &[(PathBuf, Artifact, bool)]) -> Result<()> {
    let mut command = curl(FILE_LIMIT);
    command.args(["--parallel", "--parallel-max", "6", "--fail-early"]);
    for (dest, a, _) in files {
        ensure!(trusted(&a.url), "Недопустимый источник Java");
        command.arg("--output").arg(dest).arg("--url").arg(&a.url);
    }
    let status = command.stdout(Stdio::null()).status()?;
    ensure!(status.success(), "Ошибка загрузки Java ({status})");
    for (dest, a, _executable) in files {
        ensure!(
            Some(fs::metadata(dest)?.len()) == a.bytes,
            "Неполная загрузка Java"
        );
        a.verify(&fs::read(dest)?)?;
        #[cfg(unix)]
        if *_executable {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dest, fs::Permissions::from_mode(0o755))?;
        }
    }
    Ok(())
}
/// Только проверенный целиком runtime попадает в каталог приложения.
pub fn java(root: &Path, major: u32) -> Result<PathBuf> {
    let base = root.join("runtime");
    fs::create_dir_all(&base)?;
    reject_symlink(&base)?;
    let target = base.join(major.to_string());
    let bin = target.join(java_bin());
    if target.try_exists()? {
        reject_symlink(&target)?;
        ensure!(
            matches_java(&bin, major),
            "Повреждена Java {major} в {}",
            target.display()
        );
        return Ok(bin);
    }
    let mut candidates = Vec::new();
    if let Some(home) = std::env::var_os("JAVA_HOME") {
        candidates.push(PathBuf::from(home).join(java_bin()))
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for d in std::env::split_paths(&paths).filter(|p| p.is_absolute()) {
            candidates.push(d.join(if cfg!(windows) { "java.exe" } else { "java" }))
        }
    }
    if let Some(java) = candidates
        .into_iter()
        .find(|p| p.is_file() && matches_java(p, major))
    {
        return Ok(java);
    }
    let platform = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => "windows-x64",
        ("linux", "x86_64") => "linux",
        _ => bail!("Установи Java {major} или задай JAVA_HOME для этой платформы"),
    };
    let manifest = runtime_manifest(&catalog(JAVA_INDEX)?, platform, major)?;
    let document: Value = serde_json::from_slice(&checked(&manifest, 32 << 20)?)?;
    let entries = document["files"]
        .as_object()
        .context("Нет содержимого Java")?;
    ensure!(entries.len() <= 20_000, "Слишком много файлов Java");
    let tmp = tempfile::Builder::new()
        .prefix("staging-")
        .tempdir_in(&base)?;
    let mut jobs = Vec::new();
    let mut links = Vec::new();
    let mut total = 0;
    for (name, meta) in entries {
        ensure!(safe_relative(name), "Недопустимый путь Java");
        let p = tmp.path().join(name);
        fs::create_dir_all(p.parent().unwrap())?;
        match meta["type"].as_str() {
            Some("directory") => fs::create_dir_all(&p)?,
            Some("file") => {
                let file = Artifact::mojang(&meta["downloads"]["raw"], FILE_LIMIT)?;
                total += file.bytes.unwrap_or(0);
                ensure!(total <= 2u64 << 30, "Слишком большая Java");
                jobs.push((p, file, meta["executable"] == true));
            }
            Some("link") => {
                let to = relative_link(name, meta["target"].as_str().context("Неверная ссылка")?)?;
                links.push((p, tmp.path().join(to)))
            }
            _ => bail!("Неизвестный тип файла Java"),
        }
    }
    for batch in jobs.chunks(24) {
        download_batch(batch)?
    }
    for (dest, from) in links {
        ensure!(
            from.is_file() && !dest.try_exists()?,
            "Неправильная ссылка в Java"
        );
        fs::hard_link(&from, &dest)?;
    }
    ensure!(
        matches_java(&tmp.path().join(java_bin()), major),
        "Java {major} не запускается"
    );
    fs::rename(tmp.path(), &target)?;
    Ok(bin)
}
pub fn whitelist(names: &[String], online: bool) -> Result<Vec<Value>> {
    names
        .iter()
        .map(|name| {
            crate::model::validate_player(name)?;
            let id = if online {
                let profile = catalog(&format!(
                    "https://api.minecraftservices.com/minecraft/profile/lookup/name/{name}"
                ))
                .with_context(|| format!("Не удалось проверить профиль {name}"))?;
                ensure!(
                    profile["name"]
                        .as_str()
                        .is_some_and(|s| s.eq_ignore_ascii_case(name)),
                    "Профиль другого игрока"
                );
                profile["id"]
                    .as_str()
                    .context("Нет UUID игрока")?
                    .to_owned()
            } else {
                chill_core::offline_id(name)
            };
            let uuid = uuid::Uuid::parse_str(&id)?;
            Ok(serde_json::json!({"uuid":uuid,"name":name}))
        })
        .collect()
}

/// Only UUIDs previously verified for this world may stand in for Mojang.
/// OfflinePlayer IDs are v3. They must never grant access to an online world.
pub(crate) fn game_whitelist(root: &Path, s: &Server) -> Result<(Vec<Value>, Vec<String>)> {
    let settings = &s.settings;
    if !settings.whitelist_enabled {
        return Ok(Default::default());
    }
    if !settings.online_mode {
        return Ok((whitelist(&settings.whitelist, false)?, vec![]));
    }
    let file = s.data(root).join("whitelist.json");
    let prior = json_file::<Vec<Value>>(&file).unwrap_or_default();
    let (entries, missing) = resolve_players(&settings.whitelist, &prior, |name| {
        Ok(whitelist(std::slice::from_ref(name), true)?.remove(0))
    })?;
    let mut warnings = Vec::new();
    if !missing.is_empty() {
        warnings.push(format!(
            "Не удалось подтвердить ники через Mojang ({}). Им пока закрыт вход. Проверь DNS и сеть, затем выполни chillctl restart {}.",
            missing.join(", "),s.name
        ));
    }
    Ok((entries, warnings))
}

fn resolve_players(
    names: &[String],
    prior: &[Value],
    mut lookup: impl FnMut(&String) -> Result<Value>,
) -> Result<(Vec<Value>, Vec<String>)> {
    let mut entries = Vec::new();
    let mut missing = Vec::new();
    let started = std::time::Instant::now();
    let mut failed = 0;
    for name in names {
        crate::model::validate_player(name)?;
        let cached = prior.iter().find_map(|v| {
            if !v["name"].as_str()?.eq_ignore_ascii_case(name) {
                return None;
            }
            let id = uuid::Uuid::parse_str(v["uuid"].as_str()?).ok()?;
            (id.get_version_num() == 4 && id.get_variant() == uuid::Variant::RFC4122)
                .then(|| serde_json::json!({"uuid":id,"name":name}))
        });
        if let Some(record) = cached {
            entries.push(record);
            continue;
        }
        // Bound time on a broken network even if hundreds of players are listed.
        if failed < 2 && started.elapsed().as_secs() < 12 {
            if let Ok(record) = lookup(name) {
                entries.push(record);
                failed = 0;
                continue;
            }
            failed += 1;
        }
        missing.push(name.clone());
    }
    Ok((entries, missing))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paperclip_reuses_only_verified_mojang_server_bytes() {
        use sha2::Digest;
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let create = |name: &str| {
            let s = Server::new(
                name.into(),
                Engine::Paper,
                "1.21.11".into(),
                &Default::default(),
            )
            .unwrap();
            s.save(root).unwrap();
            fs::create_dir(s.data(root)).unwrap();
            s
        };
        let first = create("test1");
        let next = create("nya1");
        let path = "cache/mojang_1.21.11.jar";
        fs::create_dir(first.data(root).join("cache")).unwrap();
        let original = vec![3; 110_000];
        let hash = hex::encode(sha2::Sha256::digest(&original));
        let jar = root.join("paper.jar");
        let mut archive = zip::ZipWriter::new(fs::File::create(&jar).unwrap());
        archive
            .start_file(
                "META-INF/download-context",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
        writeln!(
            archive,
            "{hash}\thttps://piston-data.mojang.com/example\tmojang_1.21.11.jar"
        )
        .unwrap();
        drop(archive.finish().unwrap());
        fs::write(first.data(root).join(path), vec![2; 110_000]).unwrap();
        seed_paperclip(root, &next, &jar).unwrap();
        assert!(!next.data(root).join(path).exists());
        fs::write(first.data(root).join(path), &original).unwrap();
        seed_paperclip(root, &next, &jar).unwrap();
        assert_eq!(fs::read(next.data(root).join(path)).unwrap(), original);
    }
    #[test]
    fn no_network_for_cached_players_and_no_offline_uuid_in_online_mode() {
        let names = [
            "Alex".into(),
            "B".into(),
            "Steve".into(),
            "D".into(),
            "E".into(),
        ];
        let prior = vec![
            serde_json::json!({"name":"alex","uuid":uuid::Uuid::new_v4()}),
            serde_json::json!({"name":"Steve","uuid":chill_core::offline_id("Steve")}),
            serde_json::json!({"name":"Removed","uuid":uuid::Uuid::new_v4()}),
            serde_json::json!({"name":"E","uuid":uuid::Uuid::new_v4()}),
        ];
        let mut calls = vec![];
        let (found, missing) = resolve_players(&names, &prior, |n| {
            calls.push(n.clone());
            bail!("DNS timeout")
        })
        .unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(found[0]["uuid"], prior[0]["uuid"]);
        assert_eq!(found[1]["uuid"], prior[3]["uuid"]);
        assert_eq!(missing, ["B", "Steve", "D"]);
        assert_eq!(calls, ["B", "Steve"]);
    }
    #[test]
    fn disabled_whitelist_never_requires_an_external_profile() {
        let s = Server::new(
            "one".into(),
            Engine::Paper,
            "1.21.11".into(),
            &crate::model::Changes {
                whitelist_enabled: Some(false),
                whitelist: Some(vec!["Alex".into()]),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            game_whitelist(tempfile::tempdir().unwrap().path(), &s).unwrap(),
            Default::default()
        );
    }
    #[test]
    fn safe_runtime() {
        assert_eq!(parse_major("1.8.0_202"), Some(8));
        assert_eq!(parse_major("21.0.13.1-1"), Some(21));
        assert!(safe_relative("bin/server/jvm.dll"));
        for bad in [
            "../bad", "/tmp/x", "foo//bar", "C:/tmp", "a\\b", "foo/.", "foo/../x",
        ] {
            assert!(!safe_relative(bad))
        }
        assert!(relative_link("lib/a", "../../etc/file").is_err());
        assert_eq!(
            relative_link("legal/s/NOTICE", "../b/N").unwrap(),
            PathBuf::from("legal/b/N")
        );
        assert!(!trusted("https://piston-meta.mojang.com@host/a"))
    }
}
