//! Копии остановленных серверов. Последовательное чтение, без запуска второго JVM.
use crate::download::{installed, Installed};
use crate::model::{json_file, reject_symlink, save_json, sha256, Server};
use anyhow::{bail, ensure, Context, Result};
use flate2::{read::GzDecoder, write::GzEncoder, Compression};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    path::{Component, Path},
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;
use walkdir::WalkDir;

#[derive(Serialize, Deserialize, Debug)]
pub struct Backup {
    pub backup_id: Uuid,
    pub created_unix: u64,
    pub server: Server,
    pub installation: Option<Installed>,
    pub archive_sha256: String,
    pub files: BTreeMap<String, String>,
}

fn included(p: &Path) -> bool {
    let Some(first) = p.components().next() else {
        return false;
    };
    let name = first.as_os_str().to_str().unwrap_or("");
    matches!(
        name,
        "world"
            | "world_nether"
            | "world_the_end"
            | "config"
            | "server.properties"
            | "whitelist.json"
            | "banned-ips.json"
            | "banned-players.json"
            | "ops.json"
            | "paper.yml"
            | "bukkit.yml"
            | "spigot.yml"
            | "purpur.yml"
            | "permissions.yml"
    ) && p.file_name().is_none_or(|f| f != "session.lock")
}
fn clean_path(p: &Path) -> Result<String> {
    ensure!(
        included(p) && p.components().all(|c| matches!(c, Component::Normal(_))),
        "Недопустимый путь в архиве"
    );
    let mut parts = Vec::new();
    for c in p.components() {
        let s = c.as_os_str().to_str().context("Путь не UTF-8")?;
        ensure!(
            !s.contains(['\\', ':', '\0']) && !s.ends_with(['.', ' ']),
            "Непереносимый путь мира"
        );
        parts.push(s);
    }
    Ok(parts.join("/"))
}
mod nbt;
use nbt::level;
fn region(f: &mut File) -> Result<()> {
    let len = f.metadata()?.len();
    ensure!(
        len >= 8192 && len % 4096 == 0,
        "Неверная длина файла региона"
    );
    let mut header = [0; 4096];
    f.read_exact(&mut header)?;
    let mut used = HashSet::new();
    for l in header.as_chunks::<4>().0 {
        let start = u32::from_be_bytes([0, l[0], l[1], l[2]]) as u64;
        let size = l[3] as u64;
        if start == 0 && size == 0 {
            continue;
        }
        ensure!(
            start >= 2 && size > 0 && (start + size) * 4096 <= len,
            "Сектор чанка вне файла"
        );
        ensure!(
            (start..start + size).all(|s| used.insert(s)),
            "Пересечение секторов чанков"
        );
        f.seek(SeekFrom::Start(start * 4096))?;
        let mut bytes = [0; 5];
        f.read_exact(&mut bytes)?;
        let n = u32::from_be_bytes(bytes[..4].try_into().unwrap()) as u64;
        ensure!(
            n >= 1
                && n + 4 <= size * 4096
                && matches!(bytes[4] & 127, 1..=4 | 127)
                && (bytes[4] & 128 == 0 || n == 1),
            "Некорректный размер или тип сжатия чанка"
        );
    }
    Ok(())
}
fn check_key(path: &Path) -> Result<()> {
    if path.file_name().is_some_and(|s| s == "level.dat") {
        level(File::open(path)?).with_context(|| format!("Повреждён {}", path.display()))?
    }
    if path.extension().is_some_and(|s| s == "mca") {
        region(&mut File::open(path)?)
            .with_context(|| format!("Повреждён регион {}", path.display()))?
    }
    Ok(())
}

pub fn create(root: &Path, s: &Server) -> Result<Backup> {
    let data = s.data(root);
    ensure!(
        data.join("world/level.dat").is_file(),
        "Нет world/level.dat. Сначала создай и штатно останови мир"
    );
    reject_symlink(&data)?;
    let dir = s.dir(root).join("backups");
    fs::create_dir_all(&dir)?;
    reject_symlink(&dir)?;
    let tmp = tempfile::tempdir_in(&dir)?;
    let path = tmp.path().join("world.tar.gz");
    let mut tar = tar::Builder::new(GzEncoder::new(File::create(&path)?, Compression::fast()));
    let mut files = BTreeMap::new();
    for entry in WalkDir::new(&data)
        .min_depth(1)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| included(e.path().strip_prefix(&data).unwrap()))
    {
        let entry = entry?;
        let file = entry.path();
        if entry.file_type().is_dir() {
            continue;
        }
        ensure!(
            entry.file_type().is_file(),
            "Копирование ссылок и спецфайлов запрещено"
        );
        let key = clean_path(file.strip_prefix(&data)?)?;
        check_key(file)?;
        files.insert(key.clone(), sha256(file)?);
        tar.append_file(&key, &mut File::open(file)?)?;
    }
    tar.into_inner()?.finish()?.sync_all()?;
    let b = Backup {
        backup_id: Uuid::new_v4(),
        created_unix: SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
        server: s.clone(),
        installation: installed(root, s)?,
        archive_sha256: sha256(&path)?,
        files,
    };
    ensure!(
        b.files.contains_key("world/level.dat"),
        "Отсутствует level.dat"
    );
    save_json(&tmp.path().join("backup.json"), &b)?;
    read_archive(&path, &b, None)?;
    fs::rename(tmp.path(), dir.join(b.backup_id.to_string()))?;
    Ok(b)
}
// Cap both the gzip stream (including metadata) and expanded file bodies.
const MAX_UNPACKED: u64 = 64 * 1024 * 1024 * 1024;
const MAX_ENTRIES:usize=200_000;
fn read_archive(path: &Path, b: &Backup, out: Option<&Path>) -> Result<()> {
    ensure!(
        sha256(path)? == b.archive_sha256,
        "SHA-256 архива не совпадает"
    );
    ensure!(
        b.files.contains_key("world/level.dat"),
        "Нет level.dat в описании"
    );
    ensure!(b.files.len()<=MAX_ENTRIES,"В копии слишком много файлов");
    let limit=MAX_UNPACKED + 512*1024*1024;
    let mut archive = tar::Archive::new(GzDecoder::new(File::open(path)?).take(limit+1));
    let mut remaining=MAX_UNPACKED;
    let mut seen = HashSet::new();
    for item in archive.entries()? {
        let mut item = item?;
        ensure!(
            item.header().entry_type().is_file(),
            "В архиве разрешены только обычные файлы"
        );
        let key = clean_path(&item.path()?)?;
        let size=item.size();
        remaining=remaining.checked_sub(size).context("Распакованная копия превышает 64 ГиБ")?;
        let expected = b.files.get(&key).context("Неизвестный файл")?;
        ensure!(seen.insert(key.clone()), "Дублированный путь в архиве");
        let mut h = Sha256::new();
        if let Some(base) = out {
            let target = base.join(&key);
            fs::create_dir_all(target.parent().unwrap())?;
            let mut f = File::create_new(&target)?;
            let mut buf=[0;65536];
            let mut copied=0u64;
            loop {
                let n=item.read(&mut buf)?;
                if n==0{break;}
                std::io::Write::write_all(&mut f,&buf[..n])?;
                h.update(&buf[..n]);
                copied+=n as u64;
            }
            ensure!(copied==size,"Неполный файл копии");
            f.sync_all()?;
            check_key(&target)?;
        } else {
            io::copy(&mut item, &mut h)?;
        }
        ensure!(
            hex::encode(h.finalize()) == *expected,
            "Повреждён файл {key}"
        );
    }
    ensure!(seen.len() == b.files.len(), "В архиве недостаёт файлов");
    let mut gzip = archive.into_inner();
    io::copy(&mut gzip, &mut io::sink())?;
    ensure!(gzip.limit()>0,"Превышен лимит распаковки архива");
    Ok(())
}
pub fn read(root: &Path, s: &Server, id: Uuid, out: Option<&Path>) -> Result<Backup> {
    let dir = s.dir(root).join("backups").join(id.to_string());
    reject_symlink(&dir)?;
    let b: Backup = json_file(&dir.join("backup.json"))?;
    ensure!(
        b.backup_id == id
            && b.server.server_id == s.server_id
            && b.server.engine == s.engine
            && b.server.version == s.version,
        "Архив другого сервера или ядра"
    );
    ensure!(
        installed(root, s)?.map(|x| x.sha256) == b.installation.as_ref().map(|x| x.sha256.clone()),
        "Сборка JAR отличается от сохранённой"
    );
    read_archive(&dir.join("world.tar.gz"), &b, out)?;
    Ok(b)
}
pub fn restore(root: &Path, s: &Server, id: Uuid) -> Result<Option<String>> {
    // Конфигурация доступа берётся из действующей записи, чтобы откат не возвращал отозванные права.
    let dir = s.dir(root);
    let staging = tempfile::tempdir_in(&dir)?;
    read(root, s, id, Some(staging.path()))?;
    let current = s.data(root);
    let old_name = format!("before-restore-{}", Uuid::new_v4());
    let old = dir.join(&old_name);
    let had_data = current.try_exists()?;
    for name in [
        "whitelist.json",
        "ops.json",
        "banned-ips.json",
        "banned-players.json",
    ] {
        let target = staging.path().join(name);
        if target.try_exists()? {
            fs::remove_file(&target)?
        }
        if current.join(name).try_exists()? {
            reject_symlink(&current.join(name))?;
            fs::copy(current.join(name), target)?;
        }
    }
    if had_data {
        reject_symlink(&current)?;
        // Do not execute code from a backup or silently lose installed plugins.
        let plugins = current.join("plugins");
        if plugins.try_exists()? {
            reject_symlink(&plugins)?;
            ensure!(plugins.is_dir(), "Ожидался каталог plugins");
            for entry in WalkDir::new(&plugins).follow_links(false) {
                let entry = entry?;
                let dst = staging.path().join(entry.path().strip_prefix(&current)?);
                if entry.file_type().is_dir() {
                    fs::create_dir_all(&dst)?;
                } else {
                    ensure!(
                        entry.file_type().is_file(),
                        "Ссылка или специальный файл в plugins"
                    );
                    fs::copy(entry.path(), dst)?;
                }
            }
        }
        fs::rename(&current, &old)?
    }
    if let Err(e) = fs::rename(staging.path(), &current) {
        if had_data {
            fs::rename(&old, &current)
                .with_context(|| format!("Старый мир остался в {old_name}"))?
        }
        bail!("Не удалось переключить каталог: {e}")
    }
    Ok(had_data.then_some(old_name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    fn fixture() -> (tempfile::TempDir, Server) {
        let d = tempfile::tempdir().unwrap();
        let s = Server::new(
            "one".into(),
            chill_core::Engine::Paper,
            "1.21.11".into(),
            &Default::default(),
        )
        .unwrap();
        s.save(d.path()).unwrap();
        let w = s.data(d.path()).join("world");
        fs::create_dir_all(w.join("region")).unwrap();
        let mut nbt = GzEncoder::new(
            File::create(w.join("level.dat")).unwrap(),
            Compression::fast(),
        );
        nbt.write_all(&[10, 0, 0, 10, 0, 4, b'D', b'a', b't', b'a', 0, 0])
            .unwrap();
        nbt.finish().unwrap();
        fs::write(w.join("region/r.0.0.mca"), vec![0; 8192]).unwrap();
        (d, s)
    }
    #[test]
    fn changing_server_type_first_saves_world_and_aborts_on_damaged_data() {
        use crate::control::{Action, Control, Request};
        let (d, s) = fixture();
        let root = d.path();
        let mut ctl = Control::open(root).unwrap();
        let set = |online_mode| Request {
            protocol: 1,
            operation_id: Uuid::new_v4(),
            request: Action::Set {
                name: s.name.clone(),
                settings: crate::model::Changes {
                    online_mode: Some(online_mode),
                    ..Default::default()
                },
            },
        };
        assert!(ctl.handle(&set(true)).result.unwrap()["auto_backup"].is_null());
        let changed = ctl.handle(&set(false)).result.unwrap();
        let id = Uuid::parse_str(changed["auto_backup"]["backup_id"].as_str().unwrap()).unwrap();
        let copy = read(root, &s, id, None).unwrap();
        assert!(copy.server.settings.online_mode);
        assert!(copy.files.contains_key("world/level.dat"));
        fs::write(s.data(root).join("world/level.dat"), "bad").unwrap();
        let error = ctl.handle(&set(true));
        assert!(!error.ok && error.error.unwrap().contains("Тип сервера не изменён"));
        assert!(
            !crate::model::lookup(root, &s.name)
                .unwrap()
                .settings
                .online_mode
        );
    }
    #[test]
    fn rollback_and_tamper() {
        let (d, s) = fixture();
        let root = d.path();
        let data = s.data(root);
        fs::write(data.join("world/x"), "first").unwrap();
        let b = create(root, &s).unwrap();
        fs::write(data.join("world/x"), "second").unwrap();
        let old = restore(root, &s, b.backup_id).unwrap().unwrap();
        assert_eq!(fs::read(data.join("world/x")).unwrap(), b"first");
        assert_eq!(
            fs::read(s.dir(root).join(old).join("world/x")).unwrap(),
            b"second"
        );
        let path = s
            .dir(root)
            .join("backups")
            .join(b.backup_id.to_string())
            .join("world.tar.gz");
        fs::write(path, b"tamper").unwrap();
        assert!(restore(root, &s, b.backup_id).is_err());
        assert_eq!(fs::read(data.join("world/x")).unwrap(), b"first");
    }
    #[test]
    fn bad_regions_and_level() {
        let (d, s) = fixture();
        let w = s.data(d.path()).join("world");
        let mut mca = vec![0; 8192];
        mca[2] = 2;
        mca[3] = 1;
        fs::write(w.join("region/r.0.0.mca"), mca).unwrap();
        assert!(create(d.path(), &s).is_err());
        assert!(level(&b"bad"[..]).is_err());
        assert!(clean_path(Path::new("world/../../oops")).is_err());
        assert!(clean_path(Path::new("/world/data")).is_err());
    }
}
