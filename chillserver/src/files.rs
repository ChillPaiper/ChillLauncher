//! The only file namespace exposed by RPC is one server's data directory.
//! Walk through pinned directory descriptors, never through an untrusted
//! symlink. No names from a request are interpreted by a shell.
use crate::model::Server;
use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use chill_core::ssh::{FILE_CHUNK, FILE_LIMIT};
use serde::Deserialize;
use serde_json::{json, Value};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Instant;
use tempfile::NamedTempFile;
use uuid::Uuid;

const PAGE: usize = 1000;
const TEXT_LIMIT: usize = 128 << 10;
const CONFLICT: &str = "Файл или папка изменились. Обнови каталог и открой заново";
const EXISTS: &str = "Это имя уже занято. Выбери другое имя";
const CHANGED: &str = "Передача прервана. Обнови каталог и повтори";

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
enum Request {
    List {
        path: String,
        #[serde(default)]
        offset: usize,
    },
    Read {
        path: String,
    },
    Save {
        path: String,
        text: String,
        revision: String,
    },
    Rename {
        path: String,
        destination: String,
        revision: String,
    },
    Delete {
        path: String,
        revision: String,
        confirm: bool,
    },
    Mkdir {
        path: String,
    },
    Upload {
        path: String,
        transfer: Uuid,
        offset: u64,
        size: u64,
        data: String,
    },
    Download {
        path: String,
        offset: u64,
        revision: Option<String>,
        #[serde(default)]
        size: u64,
    },
}

fn component(name: &str) -> bool {
    !matches!(name, "" | "." | ".." | ".chillserver")
        && name.len() <= 255
        && !name.contains(['/', '\\', ':'])
        && !name.chars().any(char::is_control)
}
fn valid(path: &str) -> bool {
    path.len() <= 4096 && path.split('/').all(component)
}
fn editable(path: &str) -> bool {
    !matches!(path, "eula.txt" | "whitelist.json")
}
fn allowed(meta: &Metadata) -> bool {
    meta.is_dir() || (meta.is_file() && meta.nlink() == 1)
}
// ctime catches replacements with the original size, mode and mtime.
fn revision(m: &Metadata) -> String {
    format!(
        "{:x}-{:x}-{:x}-{:x}-{:x}",
        m.dev(),
        m.ino(),
        m.len(),
        m.ctime(),
        m.ctime_nsec()
    )
}

struct Dir(File);
impl Dir {
    fn open(path: &Path) -> Result<Self> {
        Ok(Self(
            OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(path)
                .context("Папка недоступна или является ссылкой")?,
        ))
    }
    fn path(&self) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{}", self.0.as_raw_fd()))
    }
    fn child(&self, path: &str) -> Result<Self> {
        ensure!(valid(path), "Некорректный путь к папке");
        let mut dir = Self(self.0.try_clone()?);
        for part in path.split('/') {
            dir = Self::open(&dir.path().join(part))?;
        }
        Ok(dir)
    }
    fn target(&self, path: &str) -> Result<Target> {
        ensure!(valid(path), "Некорректный путь файла");
        let (dir, name) = match path.rsplit_once('/') {
            Some((parent, name)) => (self.child(parent)?, name),
            None => (Self(self.0.try_clone()?), path),
        };
        Ok(Target {
            dir,
            name: name.into(),
        })
    }
    fn list(&self, path: &str, offset: usize, stopped: bool) -> Result<Value> {
        let dir = if path.is_empty() {
            self
        } else {
            &self.child(path)?
        };
        let mut entries = Vec::new();
        let mut skipped = 0usize;
        for row in fs::read_dir(dir.path())? {
            let item = row?;
            let Ok(name) = item.file_name().into_string() else {
                skipped += 1;
                continue;
            };
            let Ok(m) = fs::symlink_metadata(item.path()) else {
                skipped += 1;
                continue;
            };
            if !component(&name) || !allowed(&m) {
                skipped += 1;
                continue;
            }
            ensure!(entries.len() < 100_000, "В папке больше 100 000 файлов");
            entries.push((!m.is_dir(), name, m));
        }
        entries.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        let more = entries.len() > offset.saturating_add(PAGE);
        let rows: Vec<_> = entries
            .into_iter()
            .skip(offset)
            .take(PAGE)
            .map(|(_, name, m)| {
                json!({"dir":m.is_dir(), "size":if m.is_dir() { 0 } else { m.len() },
                "modified":m.mtime(), "revision":revision(&m),
                "writable":stopped && (!path.is_empty() || editable(&name)), "name":name})
            })
            .collect();
        Ok(json!({"entries":rows, "writable":stopped, "skipped":skipped, "has_more":more}))
    }
}

struct Target {
    dir: Dir,
    name: String,
}
impl Target {
    fn path(&self) -> PathBuf {
        self.dir.path().join(&self.name)
    }
    fn check(&self, rev: &str) -> Result<Metadata> {
        let m = fs::symlink_metadata(self.path()).context(CONFLICT)?;
        ensure!(allowed(&m) && revision(&m) == rev, "{CONFLICT}");
        Ok(m)
    }
    fn vacant(&self) -> Result<()> {
        match fs::symlink_metadata(self.path()) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
            Ok(_) => bail!(EXISTS),
        }
    }
    fn open(&self) -> Result<(File, Metadata)> {
        let m = fs::symlink_metadata(self.path()).context("Файл больше недоступен")?;
        ensure!(m.is_file() && allowed(&m), "Выбери обычный файл без ссылок");
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY)
            .open(self.path())?;
        let info = file.metadata()?;
        ensure!(
            allowed(&info) && m.dev() == info.dev() && m.ino() == info.ino(),
            "{CONFLICT}"
        );
        Ok((file, info))
    }
    fn text(&self) -> Result<Value> {
        let (mut file, meta) = self.open()?;
        let truncated = meta.len() > TEXT_LIMIT as u64;
        let size = meta.len().min(TEXT_LIMIT as u64);
        file.seek(SeekFrom::Start(meta.len() - size))?;
        let mut bytes = vec![0; size as usize];
        file.read_exact(&mut bytes).context(CONFLICT)?;
        let mut slice = bytes.as_slice();
        if truncated {
            // A tail can begin in the middle of a multi-byte UTF-8 character.
            for _ in 0..3 {
                if slice.first().is_some_and(|b| b & 0xc0 == 0x80) {
                    slice = &slice[1..];
                }
            }
        }
        ensure!(
            !slice.contains(&0),
            "Двоичный файл. Скачай его на компьютер"
        );
        let text = std::str::from_utf8(slice)
            .context("Для просмотра нужен текст в UTF-8. Скачай файл на компьютер")?;
        Ok(json!({"text":text,"revision":revision(&meta),"truncated":truncated}))
    }
    fn save(&self, text: &str, rev: &str) -> Result<Value> {
        ensure!(
            text.len() <= TEXT_LIMIT && !text.contains('\0'),
            "Для редактора нужен текст до 128 КиБ"
        );
        let mut tmp = NamedTempFile::new_in(self.dir.path())?;
        tmp.write_all(text.as_bytes())?;
        tmp.as_file().sync_all()?;
        let file = if rev.is_empty() {
            tmp.persist_noclobber(self.path()).context(EXISTS)?
        } else {
            let m = self.check(rev)?;
            ensure!(
                m.is_file() && m.len() <= TEXT_LIMIT as u64,
                "Этот файл нельзя изменить в редакторе"
            );
            tmp.persist(self.path())?
        };
        Ok(json!({"ok":true,"revision":revision(&file.metadata()?)}))
    }
    fn rename(&self, dest: &Self, rev: &str) -> Result<()> {
        use std::ffi::CString;
        let old = CString::new(self.name.as_str())?;
        let new = CString::new(dest.name.as_str())?;
        self.check(rev)?;
        // SAFETY: both descriptors and single-component C strings live through the syscall.
        let result = unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                self.dir.0.as_raw_fd(),
                old.as_ptr(),
                dest.dir.0.as_raw_fd(),
                new.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        if result != 0 {
            let error = std::io::Error::last_os_error();
            ensure!(error.kind() != ErrorKind::AlreadyExists, "{EXISTS}");
            return Err(error.into());
        }
        Ok(())
    }
}

// The daemon owns a bounded number of open, in-progress transfers. Descriptors
// are dropped after a disconnect. Neither file bytes nor replies are journaled.
struct PendingUpload {
    server_id: Uuid,
    path: String,
    parent: (u64, u64),
    size: u64,
    modified: Instant,
    tmp: NamedTempFile,
}
#[derive(Default)]
pub(crate) struct Transfers(std::collections::HashMap<Uuid, PendingUpload>);

impl Transfers {
    pub fn expire(&mut self) {
        self.0
            .retain(|_, upload| upload.modified.elapsed().as_secs() < 120);
    }

    pub fn handle(
        &mut self,
        root: &Path,
        server: &Server,
        stopped: bool,
        value: &Value,
    ) -> Result<Value> {
        use Request::*;
        let request =
            Request::deserialize(value).context("Проверь параметры операции с файлами")?;
        let base = Dir::open(root)?.child(&format!("servers/{}", server.server_id))?;
        let data = base.path().join("data");
        let writing = !matches!(request, List { .. } | Read { .. } | Download { .. });
        if writing {
            ensure!(stopped, "Останови сервер перед изменением файлов");
            if let Some(path) = value["path"].as_str() {
                ensure!(editable(path), "Этот файл управляется в настройках сервера");
            }
        }
        if matches!(fs::symlink_metadata(&data), Err(e) if e.kind()==ErrorKind::NotFound) {
            if matches!(&request,List{path,..} if path.is_empty()) {
                return Ok(json!({"entries":[],"writable":stopped,"skipped":0,"has_more":false}));
            }
            ensure!(writing, "Сервер ещё не создал папку данных");
            fs::create_dir(&data)?;
        }
        let dir = Dir::open(&data)?;
        match request {
            List { path, offset } => return dir.list(&path, offset, stopped),
            Read { path } => return dir.target(&path)?.text(),
            Save {
                path,
                text,
                revision,
            } => return dir.target(&path)?.save(&text, &revision),
            Rename {
                path,
                destination,
                revision,
            } => {
                ensure!(editable(&destination), "Это имя зарезервировано сервером");
                dir.target(&path)?
                    .rename(&dir.target(&destination)?, &revision)?;
            }
            Delete {
                path,
                revision,
                confirm,
            } => {
                ensure!(confirm, "Подтверди удаление");
                let target = dir.target(&path)?;
                if target.check(&revision)?.is_dir() {
                    fs::remove_dir(target.path()).context("Удалить можно только пустую папку")?;
                } else {
                    fs::remove_file(target.path())?;
                }
            }
            Mkdir { path } => {
                let target = dir.target(&path)?;
                target.vacant()?;
                fs::create_dir(target.path())?;
            }
            Download {
                path,
                offset,
                revision: prev,
                size,
            } => {
                let (mut file, meta) = dir.target(&path)?.open()?;
                // For live logs we freeze the initial length and tolerate appends
                // to that inode. For other files we require an unchanged revision.
                let rev = if path.ends_with(".log") {
                    format!("{}:{}", meta.dev(), meta.ino())
                } else {
                    revision(&meta)
                };
                let size = if offset == 0 {
                    meta.len()
                } else {
                    ensure!(
                        prev.as_deref() == Some(&rev) && size <= meta.len(),
                        "{CONFLICT}"
                    );
                    size
                };
                ensure!(size <= FILE_LIMIT, "Для скачивания выбери файл до 64 МиБ");
                ensure!(offset <= size, "{CHANGED}");
                let mut buf = vec![0; (size - offset).min(FILE_CHUNK as u64) as usize];
                file.seek(SeekFrom::Start(offset))?;
                file.read_exact(&mut buf).context(CONFLICT)?;
                let after = file.metadata()?;
                ensure!(
                    allowed(&after)
                        && (revision(&meta) == revision(&after)
                            || (path.ends_with(".log") && after.len() >= size)),
                    "{CONFLICT}"
                );
                return Ok(json!({"data":STANDARD.encode(buf),"size":size,"revision":rev}));
            }
            Upload {
                path,
                transfer,
                offset,
                size,
                data,
            } => {
                ensure!(size <= FILE_LIMIT, "Для загрузки выбери файл до 64 МиБ");
                let buf = STANDARD.decode(data).context("Передан повреждённый блок")?;
                ensure!(
                    offset <= size && buf.len() == (size - offset).min(FILE_CHUNK as u64) as usize,
                    "{CHANGED}"
                );
                let target = dir.target(&path)?;
                target.vacant()?;
                let parent = target.dir.0.metadata()?;
                let identity = (parent.dev(), parent.ino());
                let mut upload = if offset == 0 {
                    ensure!(self.0.len() < 4, "Подожди завершения других загрузок");
                    PendingUpload {
                        server_id: server.server_id,
                        path: path.clone(),
                        parent: identity,
                        size,
                        tmp: NamedTempFile::new_in(root)?,
                        modified: Instant::now(),
                    }
                } else {
                    self.0.remove(&transfer).context(CHANGED)?
                };
                ensure!(
                    upload.server_id == server.server_id
                        && upload.parent == identity
                        && upload.path == path
                        && upload.size == size
                        && upload.tmp.as_file().metadata()?.len() == offset,
                    "{CHANGED}"
                );
                upload.tmp.write_all(&buf)?;
                if offset + buf.len() as u64 == size {
                    upload.tmp.as_file().sync_all()?;
                    upload
                        .tmp
                        .persist_noclobber(target.path())
                        .context(EXISTS)?;
                } else {
                    upload.modified = Instant::now();
                    self.0.insert(transfer, upload);
                }
            }
        }
        Ok(json!({"ok":true}))
    }
}
