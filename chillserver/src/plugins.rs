//! Modrinth v2 and the same keyless CurseForge gateway as ChillLauncher.
//! Plugin code runs inside the JVM. Only the operator can opt into that risk.
//! Neither a CDN filename nor a manifest value ever chooses a filesystem path.
use crate::{
    download::curl,
    model::{json_file, reject_symlink, Server},
};
use anyhow::{bail, ensure, Context, Result};
use chill_core::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha512};
use std::{
    fs::{self, File},
    io::{self, Cursor, Read, Write},
    path::{Path, PathBuf},
    process::Stdio,
};

pub const TRUST_WARNING: &str = "Плагин выполняется с правами службы, включая доступ к мирам и ключам. Проверяй автора и обязательные зависимости. Они не устанавливаются автоматически.";
const MAX_JAR: u64 = 96 << 20;
const MAX_API: u64 = 8 << 20;
const API: &str = "https://api.modrinth.com/v2/";
const CDN: &str = "https://cdn.modrinth.com/data/";
const CF: &str = "https://download.chillpaiper.ru/mirror/v1/curseforge/";

const PAGE: usize = 20;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    #[default]
    Modrinth,
    Curseforge,
}

fn cf_id(id: &str) -> Option<u32> {
    let suffix = id.strip_prefix("cf-")?;
    let n: u32 = suffix.parse().ok()?;
    (n != 0 && n.to_string() == suffix).then_some(n)
}

fn icon(v: &Value, prefix: &str) -> String {
    v.as_str()
        .filter(|url| {
            url.starts_with(prefix)
                && url.len() <= 1024
                && url.bytes().all(|b| b.is_ascii_graphic() && b != b'\\')
        })
        .unwrap_or_default()
        .to_owned()
}

fn loaders(s: &Server) -> Result<&'static [&'static str]> {
    match s.engine {
        Engine::Paper => Ok(&["paper", "spigot", "bukkit"]),
        Engine::Purpur => Ok(&["purpur", "paper", "spigot", "bukkit"]),
        Engine::Vanilla => {
            bail!("Vanilla не поддерживает плагины. Создай отдельный мир Paper или Purpur.")
        }
    }
}

fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn text(v: &Value, len: usize) -> String {
    v.as_str()
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(len)
        .collect()
}

fn encode(value: &str) -> String {
    let mut result = String::new();
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            result.push(b as char)
        } else {
            result.push_str(&format!("%{b:02X}"));
        }
    }
    result
}

fn fetch(url: &str, limit: u64) -> Result<Vec<u8>> {
    ensure!(
        url.starts_with(API) || url.starts_with(CDN) || url.starts_with(CF),
        "Недопустимый источник плагина"
    );
    let mut command = curl(limit);
    // Keep the domain for certificate validation. This route shares CL's gateway,
    // whereas other downloads on this domain can use a different backend.
    let source = if url.starts_with(CF) {
        // Let curl honor normal DNS, HTTPS_PROXY and NO_PROXY settings.
        "CurseForge"
    } else {
        "Modrinth"
    };
    // No HTTP redirects, curl config, or automatic retries into the same output stream.
    let mut child = command
        .args(["--retry", "0", "--max-time", "60", "--url", url])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("Требуется curl")?;
    let mut bytes = Vec::new();
    let result = child
        .stdout
        .take()
        .unwrap()
        .take(limit + 1)
        .read_to_end(&mut bytes);
    if result.is_err() || bytes.len() as u64 > limit {
        let _ = child.kill();
    }
    let status = child.wait()?;
    result?;
    ensure!(status.success() && bytes.len() as u64<=limit, "Не удалось получить данные {source}. Проверь интернет, название проекта и доступ к каталогу.");
    Ok(bytes)
}

fn api(route: &str) -> Result<Value> {
    let bytes = fetch(&format!("{API}{route}"), MAX_API)?;
    serde_json::from_slice(&bytes).context("Некорректный ответ Modrinth")
}

pub fn search(s: &Server, query: &str, source: Source, offset: u32) -> Result<Value> {
    let categories: Vec<_> = loaders(s)?
        .iter()
        .map(|name| format!("categories:{name}"))
        .collect();
    let q = query.trim();
    let max_query = if source == Source::Curseforge {
        160
    } else {
        256
    };
    ensure!(
        q.len() <= max_query && !q.chars().any(char::is_control),
        "Укороти запрос поиска плагинов"
    );
    ensure!(offset <= 9976, "Недопустимый номер страницы каталога");
    if source == Source::Curseforge {
        let response = cf_api(&format!(
            "mods/search?classId=5&searchFilter={}&gameVersion={}&index={offset}",
            encode(q),
            encode(&s.version)
        ))?;
        return cf_results(&response);
    }
    let facets = json!([categories, [format!("versions:{}", s.version)]]);
    let order = if q.is_empty() {
        "downloads"
    } else {
        "relevance"
    };
    let response = api(&format!(
        "search?query={}&facets={}&limit={PAGE}&offset={offset}&index={order}",
        encode(q),
        encode(&facets.to_string())
    ))?;
    let mut hits = Vec::new();
    for project in response["hits"]
        .as_array()
        .context("Нет результатов каталога")?
        .iter()
        .take(PAGE)
    {
        let Some(id) = project["project_id"].as_str().filter(|s| valid_id(s)) else {
            continue;
        };
        let Some(slug) = project["slug"].as_str().filter(|s| valid_id(s)) else {
            continue;
        };
        hits.push(json!({"source":source,"project_id":id,"slug":slug,"title":text(&project["title"],100),
            "available":true,"icon_url":icon(&project["icon_url"], "https://cdn.modrinth.com/"),
            "author":text(&project["author"],80),"description":text(&project["description"],280),
            "downloads":project["downloads"].as_u64().unwrap_or(0),"url":format!("https://modrinth.com/plugin/{slug}")}));
    }
    Ok(Value::Array(hits))
}

fn cf_api(route: &str) -> Result<Value> {
    let bytes = fetch(&format!("{CF}{route}"), MAX_API)?;
    let mut envelope: Value =
        serde_json::from_slice(&bytes).context("Некорректный ответ CurseForge")?;
    Ok(envelope
        .get_mut("data")
        .context("В ответе CurseForge нет данных")?
        .take())
}

fn cf_number(v: &Value) -> Option<u32> {
    u32::try_from(v.as_u64()?).ok().filter(|n| *n > 0)
}

fn cf_plugin(project: &Value) -> bool {
    project["gameId"] == 432 && project["classId"] == 5
}

fn cf_results(response: &Value) -> Result<Value> {
    let mut hits = vec![];
    // The gateway's page has 24 entries. Use only 20 to match the Modrinth
    // page size and request the remaining entries at the next offset.
    for project in response
        .as_array()
        .context("Нет результатов CurseForge")?
        .iter()
        .take(PAGE)
    {
        if !cf_plugin(project) {
            continue;
        }
        let Some(id) = cf_number(&project["id"]) else {
            continue;
        };
        let Some(slug) = project["slug"].as_str().filter(|s| valid_id(s)) else {
            continue;
        };
        hits.push(json!({
            "source":Source::Curseforge,"project_id":format!("cf-{id}"),"slug":slug,
            "title":text(&project["name"],100),"author":text(&project["authors"][0]["name"],80),
            "description":text(&project["summary"],280),
            "downloads":project["downloadCount"].as_u64().unwrap_or_default(),
            "available":project["allowModDistribution"] != false,
            "icon_url":icon(&project["logo"]["thumbnailUrl"],"https://media.forgecdn.net/"),
            "url":format!("https://www.curseforge.com/minecraft/bukkit-plugins/{slug}")
        }));
    }
    Ok(Value::Array(hits))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    project_id: String,
    slug: String,
    title: String,
    version: String,
    version_id: String,
    sha512: String,
    dependencies: Vec<String>,
}
impl Entry {
    fn filename(&self) -> String {
        format!("chill-{}.jar", self.project_id)
    }
    fn matches(&self, id: &str) -> bool {
        self.project_id == id
            || (cf_id(&self.project_id).is_none()
                && cf_id(id).is_none()
                && self.slug.eq_ignore_ascii_case(id))
    }
    fn row(&self, enabled: bool, integrity: &str) -> Value {
        let mut row = json!(self);
        row["source"] = json!(if cf_id(&self.project_id).is_some() {
            Source::Curseforge
        } else {
            Source::Modrinth
        });
        row["file"] = json!(if enabled {
            self.filename()
        } else {
            format!("{}.disabled", self.filename())
        });
        row["enabled"] = json!(enabled);
        row["managed"] = json!(true);
        row["integrity"] = json!(integrity);
        row
    }
    fn result(&self) -> Value {
        let mut warnings = Vec::new();
        if !self.dependencies.is_empty() {
            warnings.push(format!(
                "Проверь обязательные зависимости и установи их отдельно: {}",
                self.dependencies.join(", ")
            ));
        }
        json!({"plugin":self.row(true,"ok"),"warnings":warnings})
    }
}

fn compatible<'a>(s: &Server, id: &str, versions: &'a Value) -> Result<&'a Value> {
    let preferred = loaders(s)?;
    versions
        .as_array()
        .context("Нет списка версий Modrinth")?
        .iter()
        .filter(|v| {
            v["project_id"] == id
                && v["version_type"] == "release"
                && v["game_versions"]
                    .as_array()
                    .is_some_and(|names| names.iter().any(|name| name == &s.version))
                && v["loaders"].as_array().is_some_and(|names| {
                    names
                        .iter()
                        .any(|name| name.as_str().is_some_and(|l| preferred.contains(&l)))
                })
        })
        .max_by_key(|v| v["date_published"].as_str().unwrap_or(""))
        .with_context(|| {
            format!(
                "Нет стабильного плагина под {} {}",
                s.engine.name(),
                s.version
            )
        })
}

struct Artifact {
    entry: Entry,
    url: String,
    size: u64,
}

fn select(s: &Server, project: &Value, versions: &Value) -> Result<Artifact> {
    let id = project["id"]
        .as_str()
        .filter(|id| valid_id(id))
        .context("Некорректный ID проекта")?;
    let slug = project["slug"]
        .as_str()
        .filter(|id| valid_id(id))
        .context("Некорректное имя проекта")?;
    let release = compatible(s, id, versions)?;
    let vid = release["id"]
        .as_str()
        .filter(|v| valid_id(v))
        .context("Некорректный ID версии")?;
    let files = release["files"]
        .as_array()
        .context("У плагина нет файлов")?;
    let file = files
        .iter()
        .find(|f| f["primary"] == true)
        .or_else(|| {
            if files.len() == 1 {
                files.first()
            } else {
                None
            }
        })
        .context("Не удалось определить основной JAR")?;
    let size = file["size"]
        .as_u64()
        .filter(|n| (1..=MAX_JAR).contains(n))
        .context("Размер JAR вне лимита 96 МиБ")?;
    let hash = file["hashes"]["sha512"]
        .as_str()
        .filter(|v| v.len() == 128 && v.bytes().all(|b| b.is_ascii_hexdigit()))
        .context("Modrinth не предоставил SHA-512 плагина")?
        .to_ascii_lowercase();
    let url = file["url"].as_str().context("Нет URL плагина")?;
    let tail = url
        .strip_prefix(&format!("{CDN}{id}/versions/"))
        .context("JAR должен быть на CDN этого проекта")?;
    let (version_component, file_component) =
        tail.split_once('/').context("Неверный путь плагина")?;
    ensure!(
        !version_component.is_empty()
            && !matches!(version_component, "." | "..")
            && !file_component.contains('/')
            && url.len() <= 2048
            && url
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.~+%()/:".contains(&b))
            && file_component.to_ascii_lowercase().ends_with(".jar")
            && file["filename"]
                .as_str()
                .is_some_and(|s| s.to_ascii_lowercase().ends_with(".jar")),
        "Недопустимый адрес JAR"
    );
    let mut dependencies = Vec::new();
    for d in release["dependencies"]
        .as_array()
        .context("Нет сведений о зависимостях")?
    {
        if d["dependency_type"] == "required" {
            let dep = d["project_id"]
                .as_str()
                .or_else(|| d["version_id"].as_str())
                .filter(|v| valid_id(v))
                .unwrap_or("см. Modrinth");
            if !dependencies.iter().any(|s| s == dep) {
                dependencies.push(dep.to_owned())
            }
            ensure!(
                dependencies.len() <= 128,
                "Слишком много обязательных зависимостей"
            );
        }
    }
    let entry = Entry {
        project_id: id.into(),
        slug: slug.into(),
        title: text(&project["title"], 100),
        version: text(&release["version_number"], 120),
        version_id: vid.into(),
        sha512: hash,
        dependencies,
    };
    Ok(Artifact {
        entry,
        url: url.into(),
        size,
    })
}

fn cf_select(
    s: &Server,
    id: u32,
    project: &Value,
    files: &Value,
) -> Result<(Entry, chill_core::Artifact)> {
    loaders(s)?;
    ensure!(
        cf_plugin(project) && project["id"] == id,
        "Не тот проект Bukkit на CurseForge"
    );
    ensure!(
        project["allowModDistribution"] != false,
        "Автор разрешает загрузку только через CurseForge"
    );
    let slug = project["slug"]
        .as_str()
        .filter(|v| valid_id(v))
        .context("Некорректное имя проекта CurseForge")?;
    let file = files
        .as_array()
        .context("Нет списка файлов CurseForge")?
        .iter()
        .filter(|f| {
            f["isAvailable"] == true
                && f["releaseType"] == 1
                && f["gameId"] == 432
                && f["modId"] == id
                && cf_number(&f["id"]).is_some()
                && f["fileName"]
                    .as_str()
                    .is_some_and(|n| n.to_ascii_lowercase().ends_with(".jar"))
                && f["gameVersions"]
                    .as_array()
                    .is_some_and(|versions| versions.iter().any(|v| v == &s.version))
        })
        .max_by_key(|f| f["fileDate"].as_str().unwrap_or(""))
        .with_context(|| format!("Нет стабильного плагина Bukkit для Minecraft {}", s.version))?;
    let file_id = cf_number(&file["id"]).context("Нет ID файла CurseForge")?;
    let hash = file["hashes"]
        .as_array()
        .and_then(|hashes| hashes.iter().find(|h| h["algo"] == 1))
        .and_then(|h| h["value"].as_str())
        .context("CurseForge не предоставил SHA-1 плагина")?;
    let artifact = chill_core::Artifact {
        url: format!("{CF}download/{id}/{file_id}"),
        bytes: Some(file["fileLength"].as_u64().context("Нет размера JAR")?),
        hash: chill_core::Checksum::Sha1(hash.into()),
    };
    artifact.validate(MAX_JAR)?;
    let mut dependencies = Vec::new();
    for d in file["dependencies"]
        .as_array()
        .context("Нет сведений о зависимостях")?
    {
        if d["relationType"] == 3 {
            let dep = cf_number(&d["modId"]).context("Неверный ID зависимости CurseForge")?;
            let key = format!("cf-{dep}");
            if !dependencies.contains(&key) {
                dependencies.push(key);
            }
            ensure!(
                dependencies.len() <= 128,
                "Слишком много обязательных зависимостей"
            );
        }
    }
    let entry = Entry {
        project_id: format!("cf-{id}"),
        slug: slug.into(),
        title: text(&project["name"], 100),
        version: text(&file["displayName"], 120),
        version_id: file_id.to_string(),
        sha512: String::new(),
        dependencies,
    };
    Ok((entry, artifact))
}

fn download(s: &Server, id: &str) -> Result<(Entry, Vec<u8>)> {
    if let Some(id) = cf_id(id) {
        let project = cf_api(&format!("mods/{id}"))?;
        let files = cf_api(&format!(
            "mods/{id}/files?gameVersion={}",
            encode(&s.version)
        ))?;
        let (mut entry, artifact) = cf_select(s, id, &project, &files)?;
        let bytes = fetch(&artifact.url, artifact.bytes.context("Нет размера JAR")?)?;
        artifact.verify(&bytes)?;
        check_manifest(&bytes)?;
        // All installed plugins share one integrity and restore format, even
        // when the publisher only provides SHA-1 for the original download.
        entry.sha512 = hex::encode(Sha512::digest(&bytes));
        return Ok((entry, bytes));
    }
    let project = api(&format!("project/{id}"))?;
    let pid = project["id"]
        .as_str()
        .filter(|v| valid_id(v))
        .context("Неверный ID проекта")?;
    ensure!(
        pid == id
            || project["slug"]
                .as_str()
                .is_some_and(|v| v.eq_ignore_ascii_case(id)),
        "Запрошен другой проект"
    );
    let versions = api(&format!(
        "project/{pid}/version?game_versions={}&loaders={}",
        encode(&json!([s.version]).to_string()),
        encode(&json!(loaders(s)?).to_string())
    ))?;
    let file = select(s, &project, &versions)?;
    let bytes = fetch(&file.url, file.size)?;
    ensure!(
        bytes.len() as u64 == file.size,
        "Размер плагина не совпал с описанием"
    );
    check_jar(&bytes, &file.entry.sha512)?;
    Ok((file.entry, bytes))
}

fn check_jar(bytes: &[u8], expected: &str) -> Result<()> {
    ensure!(
        hex::encode(Sha512::digest(bytes)) == expected,
        "Неверная SHA-512 плагина"
    );
    check_manifest(bytes)
}

fn check_manifest(bytes: &[u8]) -> Result<()> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).context("Некорректный JAR")?;
    for name in ["plugin.yml", "paper-plugin.yml"] {
        if let Ok(mut file) = archive.by_name(name) {
            ensure!(
                !file.is_dir() && file.size() > 0 && file.size() <= 256 * 1024,
                "Недопустимый манифест плагина"
            );
            let mut manifest = String::new();
            (&mut file)
                .take(256 * 1024 + 1)
                .read_to_string(&mut manifest)?;
            ensure!(
                manifest.len() <= 256 * 1024 && !manifest.trim().is_empty(),
                "Повреждён манифест плагина"
            );
            return Ok(());
        }
    }
    bail!("В JAR нет plugin.yml или paper-plugin.yml")
}

fn exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(!meta.is_symlink(), "Ссылка недопустима в каталоге плагинов");
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn folder(root: &Path, s: &Server, create: bool) -> Result<PathBuf> {
    loaders(s)?;
    s.check_origin(root)?;
    let data = s.data(root);
    let plugins = data.join("plugins");
    for path in [&data, &plugins, &plugins.join(".chillserver")] {
        if exists(path)? {
            ensure!(path.is_dir(), "Вместо каталога плагинов найден файл")
        } else if create {
            fs::create_dir(path)?;
        } else {
            break;
        }
    }
    Ok(plugins)
}

fn manifest(dir: &Path, id: &str) -> PathBuf {
    dir.join(".chillserver").join(format!("chill-{id}.json"))
}

fn metadata(dir: &Path, filename: &str) -> Result<Option<Entry>> {
    let Some(id) = filename
        .strip_prefix("chill-")
        .and_then(|f| f.strip_suffix(".jar"))
        .filter(|id| valid_id(id))
    else {
        return Ok(None);
    };
    let path = manifest(dir, id);
    if !exists(&path)? {
        return Ok(None);
    }
    ensure!(
        path.is_file() && fs::metadata(&path)?.len() <= 64 * 1024,
        "Неверное описание плагина"
    );
    let item: Entry = json_file(&path)?;
    ensure!(
        item.project_id == id
            && valid_id(&item.slug)
            && valid_id(&item.version_id)
            && item.sha512.len() == 128
            && item.sha512.bytes().all(|b| b.is_ascii_hexdigit()),
        "Неверное описание плагина"
    );
    Ok(Some(item))
}

fn integrity(path: &Path, entry: &Entry) -> Result<&'static str> {
    reject_symlink(path)?;
    if !path.is_file() || fs::metadata(path)?.len() > MAX_JAR {
        return Ok("changed");
    }
    let mut hash = Sha512::new();
    io::copy(&mut File::open(path)?.take(MAX_JAR + 1), &mut hash)?;
    Ok(if hex::encode(hash.finalize()) == entry.sha512 {
        "ok"
    } else {
        "changed"
    })
}

pub fn list(root: &Path, s: &Server) -> Result<Value> {
    let dir = folder(root, s, false)?;
    let mut rows = Vec::new();
    if dir.is_dir() {
        for file in fs::read_dir(&dir)? {
            let file = file?;
            if !file.file_type()?.is_file() {
                continue;
            }
            let name = file.file_name().to_string_lossy().to_string();
            let base = name.strip_suffix(".disabled").unwrap_or(&name);
            if !base.to_ascii_lowercase().ends_with(".jar") {
                continue;
            }
            let enabled = name == base;
            let row = if let Some(entry) = metadata(&dir, base)? {
                entry.row(enabled, integrity(&file.path(), &entry)?)
            } else {
                let clean: String = name.chars().filter(|c| !c.is_control()).collect();
                json!({"project_id":null,"slug":null,"title":clean,"version":null,"version_id":null,
                    "file":clean,"sha512":null,"enabled":enabled,"managed":false,"integrity":"unknown","dependencies":[]})
            };
            rows.push(row);
        }
    }
    rows.sort_by(|a, b| a["file"].as_str().cmp(&b["file"].as_str()));
    Ok(Value::Array(rows))
}

fn find(dir: &Path, id: &str) -> Result<Option<Entry>> {
    if !dir.is_dir() {
        return Ok(None);
    }
    for file in fs::read_dir(dir)? {
        let file = file?;
        if !file.file_type()?.is_file() {
            continue;
        }
        let name = file.file_name();
        let Some(name) = name.to_str() else { continue };
        if let Some(item) = metadata(dir, name.strip_suffix(".disabled").unwrap_or(name))? {
            if item.matches(id) {
                return Ok(Some(item));
            }
        }
    }
    Ok(None)
}

fn check_duplicate(dir: &Path, entry: &Entry) -> Result<()> {
    // Both catalogs can publish the same JAR under different project IDs.
    for item in fs::read_dir(dir)? {
        let item = item?;
        if !item.file_type()?.is_file() {
            continue;
        }
        let name = item.file_name();
        let Some(name) = name.to_str() else { continue };
        if let Some(other) = metadata(dir, name)? {
            ensure!(
                other.sha512 != entry.sha512 && !other.slug.eq_ignore_ascii_case(&entry.slug),
                "Плагин уже установлен из другого каталога ({})",
                other.project_id
            );
        }
    }
    Ok(())
}

fn store(dir: &Path, entry: &Entry, bytes: &[u8]) -> Result<()> {
    let meta = manifest(dir, &entry.project_id);
    let target = dir.join(entry.filename());
    ensure!(
        !exists(&target)? && !exists(&target.with_extension("jar.disabled"))? && !exists(&meta)?,
        "Имя плагина или его описания уже занято. Файлы оставлены на месте."
    );
    check_duplicate(dir, entry)?;
    let mut jar = tempfile::NamedTempFile::new_in(dir)?;
    jar.write_all(bytes)?;
    jar.as_file().sync_all()?;
    let mut info = tempfile::NamedTempFile::new_in(meta.parent().unwrap())?;
    info.write_all(&serde_json::to_vec_pretty(entry)?)?;
    info.as_file().sync_all()?;
    info.persist_noclobber(&meta).map_err(|e| e.error)?;
    if let Err(e) = jar.persist_noclobber(&target) {
        let _ = fs::remove_file(meta);
        return Err(e.error.into());
    }
    Ok(())
}

fn move_jar(from: &Path, to: &Path) -> Result<()> {
    reject_symlink(from)?;
    ensure!(
        from.is_file() && !exists(to)?,
        "Исходный JAR отсутствует или имя занято"
    );
    fs::hard_link(from, to).context("Не удалось создать файл плагина без перезаписи")?;
    if let Err(err) = fs::remove_file(from) {
        let _ = fs::remove_file(to);
        return Err(err.into());
    }
    Ok(())
}

pub fn install(root: &Path, s: &Server, project: &str, trust: bool) -> Result<Value> {
    loaders(s)?;
    ensure!(
        trust,
        "{TRUST_WARNING} Для установки подтверди доверие через --trust."
    );
    ensure!(
        valid_id(project),
        "Укажи ID или slug Modrinth либо cf-ID из CurseForge"
    );
    let dir = folder(root, s, true)?;
    if let Some(entry) = find(&dir, project)? {
        let path = dir.join(entry.filename());
        let disabled = path.with_extension("jar.disabled");
        ensure!(
            !exists(&path)? && exists(&disabled)?,
            "Плагин уже установлен или имя занято"
        );
        ensure!(
            integrity(&disabled, &entry)? == "ok",
            "Контрольная сумма отключённого плагина изменилась"
        );
        check_duplicate(&dir, &entry)?;
        move_jar(&disabled, &path)?;
        return Ok(entry.result());
    }
    let (entry, bytes) = download(s, project)?;
    store(&dir, &entry, &bytes)?;
    Ok(entry.result())
}

pub fn remove(root: &Path, s: &Server, project: &str) -> Result<Value> {
    ensure!(
        valid_id(project),
        "Укажи ID или slug Modrinth либо cf-ID из CurseForge"
    );
    let dir = folder(root, s, false)?;
    let entry = find(&dir, project)?.context("Плагин отсутствует или установлен вручную")?;
    let path = dir.join(entry.filename());
    let disabled = path.with_extension("jar.disabled");
    ensure!(exists(&path)?, "Плагин уже отключён");
    ensure!(
        integrity(&path, &entry)? == "ok",
        "Файл изменён вручную. Плагин оставлен на месте."
    );
    move_jar(&path, &disabled)?;
    Ok(
        json!({"plugin":entry.row(false,"ok"),"disabled_file":format!("{}.disabled",entry.filename())}),
    )
}

pub fn delete(root: &Path, s: &Server, project: &str) -> Result<Value> {
    ensure!(
        valid_id(project),
        "Укажи ID или slug Modrinth либо cf-ID из CurseForge"
    );
    let dir = folder(root, s, false)?;
    let entry = find(&dir, project)?.context("Плагин отсутствует или установлен вручную")?;
    let path = dir.join(entry.filename());
    let disabled = path.with_extension("jar.disabled");
    let has_enabled = exists(&path)?;
    let has_disabled = exists(&disabled)?;
    ensure!(has_enabled || has_disabled, "Файл плагина не найден");
    if has_enabled {
        ensure!(path.is_file(), "Вместо файла плагина найден каталог");
        fs::remove_file(&path)?;
    }
    if has_disabled {
        ensure!(disabled.is_file(), "Вместо файла плагина найден каталог");
        fs::remove_file(&disabled)?;
    }
    let meta = manifest(&dir, &entry.project_id);
    if exists(&meta)? {
        ensure!(meta.is_file(), "Некорректное описание плагина");
        fs::remove_file(&meta)?;
    }
    Ok(json!({"deleted": entry.project_id, "file": entry.filename()}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Changes;

    fn world(engine: Engine) -> Server {
        Server::new(
            "plugins".into(),
            engine,
            "1.21.11".into(),
            &Changes::default(),
        )
        .unwrap()
    }

    fn jar(path: &str) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        writer
            .start_file(path, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer
            .write_all(b"name: MockPlugin\nmain: example.Test\nversion: 1.0\n")
            .unwrap();
        writer.finish().unwrap().into_inner()
    }

    fn fixture() -> (Value, Value, Vec<u8>) {
        let data = jar("paper-plugin.yml");
        let project = json!({"id":"pId100","slug":"one-plugin","title":"One plugin"});
        let versions = json!([{"id":"myVersion","version_type":"release","version_number":"v0.1",
            "game_versions":["1.21.11"],"loaders":["paper"],"project_id":"pId100",
            "date_published":"2026-01-01","files":[{"primary":true,"url":"https://cdn.modrinth.com/data/pId100/versions/myVersion/One%20Plugin-0.1.jar",
            "filename":"One Plugin-0.1.jar","size":data.len(),"hashes":{"sha512":hex::encode(Sha512::digest(&data))}}],
            "dependencies":[{"dependency_type":"required","project_id":"requiredLib"},{"dependency_type":"optional","project_id":"unneeded"}]}]);
        (project, versions, data)
    }

    #[test]
    fn catalog_sources_and_pagination() {
        use crate::control::Action;
        // Existing clients send only a name and a query.
        let query = json!({"action":"plugin-search","name":"test1","query":"voice"});
        let old: Action = serde_json::from_value(query.clone()).unwrap();
        assert!(matches!(
            old,
            Action::PluginSearch {
                source: Source::Modrinth,
                offset: 0,
                ..
            }
        ));
        let mut bad = query;
        bad["source"] = json!("anything");
        assert!(serde_json::from_value::<Action>(bad).is_err());
        assert!(search(&world(Engine::Paper), "", Source::Curseforge, 9977).is_err());
        for source in [Source::Modrinth, Source::Curseforge] {
            assert!(search(&world(Engine::Vanilla), "", source, 0).is_err());
        }
        let project = json!({"id":31043,"gameId":432,"classId":5,"name":"WorldEdit","slug":"worldedit",
            "authors":[{"name":"EngineHub"}],"logo":{"thumbnailUrl":"https://media.forgecdn.net/avatars/example.png"},
            "summary":"Editor","downloadCount":3000,"allowModDistribution":false});
        let row = cf_results(&json!([project])).unwrap();
        assert_eq!(row[0]["project_id"], "cf-31043");
        assert_eq!(row[0]["source"], "curseforge");
        assert_eq!(row[0]["available"], false);
        assert_eq!(row[0]["author"], "EngineHub");
        assert_eq!(row[0]["downloads"], 3000);
        assert_eq!(
            row[0]["icon_url"],
            "https://media.forgecdn.net/avatars/example.png"
        );
        let data = Value::Array(vec![project.clone(); 24]);
        assert_eq!(cf_results(&data).unwrap().as_array().unwrap().len(), PAGE);
        let mut other = project;
        other["classId"] = json!(6);
        assert_eq!(cf_results(&json!([other])).unwrap(), json!([]));
        assert_eq!(cf_id("cf-31043"), Some(31043));
        for bad in ["cf-0", "cf-010", "cf--9", "cf-1/2", "cf-4294967296"] {
            assert!(cf_id(bad).is_none());
        }
    }

    #[test]
    fn curseforge_checks_project_version_file_and_checksum() {
        let project =
            json!({"id":31043,"gameId":432,"classId":5,"name":"WorldEdit","slug":"worldedit"});
        let file = json!({"id":9187216,"gameId":432,"modId":31043,"releaseType":1,
            "fileName":"worldedit.jar","displayName":"7.4.6","isAvailable":true,
            "fileDate":"2026-10-15","gameVersions":["1.21.11"],"fileLength":3,
            "dependencies":[{"relationType":3,"modId":99},{"relationType":2,"modId":10}],
            "hashes":[{"algo":1,"value":"a9993e364706816aba3e25717850c26c9cd0d89d"}]});
        let server = world(Engine::Paper);
        let mut beta = file.clone();
        beta["releaseType"] = json!(2);
        beta["id"] = json!(123);
        beta["fileDate"] = json!("2026-11-15");
        let files = json!([beta, file]);
        let (entry, artifact) = cf_select(&server, 31043, &project, &files).unwrap();
        assert_eq!(entry.version_id, "9187216");
        assert_eq!(entry.dependencies, ["cf-99"]);
        assert_eq!(artifact.url, format!("{CF}download/31043/9187216"));
        artifact.verify(b"abc").unwrap();
        assert!(artifact.verify(b"def").is_err());
        assert!(check_manifest(b"abc").is_err());
        assert!(cf_select(&world(Engine::Vanilla), 31043, &project, &files).is_err());
        assert!(cf_select(&world(Engine::Purpur), 31043, &project, &files).is_ok());
        for (k, v) in [
            ("allowModDistribution", json!(false)),
            ("classId", json!(6)),
            ("gameId", json!(1)),
            ("id", json!(31044)),
        ] {
            let mut bad = project.clone();
            bad[k] = v;
            assert!(cf_select(&server, 31043, &bad, &files).is_err());
        }
        for (k, v) in [
            ("modId", json!(31044)),
            ("fileName", json!("fake.zip")),
            ("gameVersions", json!(["1.21.1"])),
            ("isAvailable", json!(false)),
            ("fileLength", json!(MAX_JAR + 1)),
            ("hashes", json!([])),
        ] {
            let mut bad = file.clone();
            bad[k] = v;
            assert!(cf_select(&server, 31043, &project, &json!([bad])).is_err());
        }
    }

    #[test]
    fn managed_catalog_entries_coexist_without_double_loading() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let s = world(Engine::Purpur);
        s.save(root).unwrap();
        let dir = folder(root, &s, true).unwrap();
        let (p, v, bytes) = fixture();
        let first = select(&s, &p, &v).unwrap().entry;
        store(&dir, &first, &bytes).unwrap();
        let mut second = first.clone();
        second.project_id = "cf-31043".to_owned();
        assert!(store(&dir, &second, &bytes).is_err());
        second.slug = "second".to_owned();
        let other = jar("plugin.yml");
        second.sha512 = hex::encode(Sha512::digest(&other));
        store(&dir, &second, &other).unwrap();
        let listing = list(root, &s).unwrap();
        assert_eq!(listing.as_array().unwrap().len(), 2);
        assert_eq!(listing[0]["source"], "curseforge");
        assert_eq!(listing[1]["source"], "modrinth");
        remove(root, &s, "cf-31043").unwrap();
        assert!(dir.join(first.filename()).is_file());
        let added = install(root, &s, "cf-31043", true).unwrap();
        assert_eq!(added["plugin"]["enabled"], true);
    }

    #[test]
    fn version_and_jar_match_target() {
        let (p, v, data) = fixture();
        let server = world(Engine::Paper);
        let release = select(&server, &p, &v).unwrap();
        assert_eq!(release.entry.dependencies, ["requiredLib"]);
        assert!(select(&world(Engine::Purpur), &p, &v).is_ok());
        assert!(select(&world(Engine::Vanilla), &p, &v).is_err());
        assert!(check_jar(&data, &release.entry.sha512).is_ok());
        assert!(check_jar(&data, "0000").is_err());
        let mod_jar = jar("fabric.mod.json");
        assert!(check_jar(&mod_jar, &hex::encode(Sha512::digest(&mod_jar))).is_err());
        let bukkit = jar("plugin.yml");
        check_jar(&bukkit, &hex::encode(Sha512::digest(&bukkit))).unwrap();
        for (field, val) in [
            ("loaders", json!(["fabric"])),
            ("game_versions", json!(["1.21.1"])),
            ("version_type", json!("beta")),
            ("project_id", json!("notOurs")),
        ] {
            let mut incompatible = v.clone();
            incompatible[0][field] = val;
            assert!(select(&server, &p, &incompatible).is_err());
        }
    }

    #[test]
    fn no_external_sources_or_escaping_ids() {
        let (p, v, _) = fixture();
        for url in [
            "https://cdn.modrinth.com@host/data/pId100/versions/myVersion/one.jar",
            "https://cdn.modrinth.com/data/other/versions/myVersion/one.jar",
            "https://cdn.modrinth.com/data/pId100/versions/../one.jar",
            "https://cdn.modrinth.com/data/pId100/versions/myVersion/../one.jar",
            "https://cdn.modrinth.com/data/pId100/versions/myVersion/one.zip",
            "http://cdn.modrinth.com/data/pId100/versions/myVersion/unsafe.jar",
        ] {
            let mut bad = v.clone();
            bad[0]["files"][0]["url"] = json!(url);
            assert!(select(&world(Engine::Paper), &p, &bad).is_err(), "{url}");
        }
        let d = tempfile::tempdir().unwrap();
        let server = world(Engine::Paper);
        assert!(install(d.path(), &server, "one-plugin", false)
            .unwrap_err()
            .to_string()
            .contains("--trust"));
        for bad in [
            "../bad",
            "",
            r"bad\path",
            "evil?url=",
            "one\nother",
            "--name/",
        ] {
            assert!(install(d.path(), &server, bad, true).is_err());
            assert!(remove(d.path(), &server, bad).is_err());
        }
        assert!(d.path().read_dir().unwrap().next().is_none());
        assert_eq!(encode("a b&c#%"), "a%20b%26c%23%25");
    }

    #[test]
    fn preserves_manual_files_and_disabled_plugin() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let server = world(Engine::Paper);
        server.save(root).unwrap();
        assert_eq!(list(root, &server).unwrap(), json!([]));
        assert!(!server.data(root).exists());
        let dir = folder(root, &server, true).unwrap();
        let (p, v, data) = fixture();
        let release = select(&server, &p, &v).unwrap();
        let entry = release.entry;
        let target = dir.join(entry.filename());
        let disabled = target.with_extension("jar.disabled");
        fs::write(&target, b"manual").unwrap();
        assert!(store(&dir, &entry, &data).is_err());
        assert!(remove(root, &server, "one-plugin").is_err());
        assert_eq!(list(root, &server).unwrap()[0]["managed"], false);
        assert_eq!(fs::read(&target).unwrap(), b"manual");
        fs::remove_file(&target).unwrap();
        store(&dir, &entry, &data).unwrap();
        let found = list(root, &server).unwrap();
        assert_eq!(found[0]["integrity"], "ok");
        assert_eq!(found[0]["enabled"], true);
        fs::write(&disabled, b"someone else's file").unwrap();
        assert!(remove(root, &server, "pId100").is_err());
        assert_eq!(fs::read(&disabled).unwrap(), b"someone else's file");
        fs::remove_file(&disabled).unwrap();
        let result = remove(root, &server, "one-plugin").unwrap();
        assert_eq!(result["plugin"]["enabled"], false);
        assert!(!target.exists());
        assert_eq!(fs::read(&disabled).unwrap(), data);
        assert!(install(root, &server, "pId100", false).is_err());
        let result = install(root, &server, "pId100", true).unwrap();
        assert_eq!(result["plugin"]["enabled"], true);
        assert_eq!(result["warnings"].as_array().unwrap().len(), 1);
        assert_eq!(fs::read(&target).unwrap(), data);
        fs::write(&target, b"manual change").unwrap();
        assert_eq!(list(root, &server).unwrap()[0]["integrity"], "changed");
        assert!(remove(root, &server, "pId100").is_err());
        assert_eq!(fs::read(&target).unwrap(), b"manual change");
    }

    #[test]
    fn deletes_managed_plugin_and_allows_reinstall() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let server = world(Engine::Paper);
        server.save(root).unwrap();
        let dir = folder(root, &server, true).unwrap();
        let (p, v, data) = fixture();
        let entry = select(&server, &p, &v).unwrap().entry;
        store(&dir, &entry, &data).unwrap();
        let target = dir.join(entry.filename());
        let meta = manifest(&dir, &entry.project_id);
        assert!(target.is_file() && meta.is_file());
        delete(root, &server, "one-plugin").unwrap();
        assert!(!target.exists() && !meta.exists());
        assert_eq!(list(root, &server).unwrap(), json!([]));
        store(&dir, &entry, &data).unwrap();
        let disabled = target.with_extension("jar.disabled");
        remove(root, &server, "pId100").unwrap();
        assert!(disabled.is_file());
        delete(root, &server, "pId100").unwrap();
        assert!(!disabled.exists() && !meta.exists());
        assert!(delete(root, &server, "missing").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn refuses_linked_plugin_directory() {
        let d = tempfile::tempdir().unwrap();
        let s = world(Engine::Paper);
        s.save(d.path()).unwrap();
        fs::create_dir(s.data(d.path())).unwrap();
        std::os::unix::fs::symlink(d.path(), s.data(d.path()).join("plugins")).unwrap();
        assert!(list(d.path(), &s).is_err());
    }
}
