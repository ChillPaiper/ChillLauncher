//! Жизненный цикл игрового процесса. Намеренно не передаём пользователю shell или RCON.
use crate::{
    download, memory,
    model::{self, reject_symlink, save_json, write_atomic, Network, Server},
};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

#[cfg(target_os = "linux")]
fn bind_child(c: &mut Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: child before exec, only async-signal-safe syscalls; don't leave an unmanaged JVM on a daemon crash.
    let parent = std::process::id();
    unsafe {
        c.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0
                || libc::getppid() as u32 != parent
            {
                return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
            }
            Ok(())
        });
    }
}
#[cfg(not(target_os = "linux"))]
fn bind_child(_: &mut Command) {}

pub const IP_WARNING: &str = "Участники могут узнать внешний IP. Передавай код только друзьям.";
pub const OFFLINE_WARNING:&str="В режиме online-mode=false можно выдать себя за чужой ник. Используй его только с доверенными участниками.";

fn signed_profile(root: &Path, server: &Server) -> Result<chill_core::profile::Signed> {
    let key = server.dir(root).join("signing.key");
    if !key.try_exists()? {
        let mut seed = [0; 32];
        getrandom::fill(&mut seed)
            .map_err(|e| anyhow::anyhow!("Нет источника случайных чисел: {e}"))?;
        write_atomic(&key, &seed)?;
    }
    reject_symlink(&key)?;
    let seed: [u8; 32] = fs::read(&key)?
        .try_into()
        .ok()
        .context("Неверная длина ключа подписи")?;
    chill_core::profile::Profile {
        schema: 1,
        server_id: server.server_id.simple().to_string(),
        name: server.name.clone(),
        minecraft: server.version.clone(),
        engine: server.engine,
        online_mode: server.settings.online_mode,
        port: server.settings.port,
        mods: Vec::new(),
    }
    .sign(&seed)
}
// The public join code is a short fingerprint. Keep the registration key out of
// argv, player data, world backups, exported configs and the RPC operation log.
fn room_key(root: &Path, server: &Server, rotate: bool) -> Result<[u8; 32]> {
    let path = server.dir(root).join("room.key");
    if path.try_exists()? {
        reject_symlink(&path)?;
        if !rotate {
            ensure!(
                fs::metadata(&path)?.len() == 32,
                "Повреждён ключ комнаты. Используй chillctl revoke {} --all",
                server.name
            );
            return fs::read(&path)?
                .try_into()
                .ok()
                .context("Повреждён ключ комнаты");
        }
    }
    let mut key = [0; 32];
    getrandom::fill(&mut key).map_err(|e| anyhow::anyhow!("Нет источника случайных чисел: {e}"))?;
    write_atomic(&path, &key)?;
    Ok(key)
}

pub fn revoke(root: &Path, server: &Server) -> Result<()> {
    if server.dir(root).join("room.key").try_exists()? {
        room_key(root, server, true)?;
    }
    Ok(())
}

fn join_code(key: &[u8; 32]) -> String {
    hex::encode_upper(&Sha256::digest(key)[..10])
}

struct Room {
    code: String,
    fingerprint: String,
    process: Child,
    status: Arc<Mutex<Value>>,
    invitations: mpsc::Receiver<Value>,
}
impl Drop for Room {
    fn drop(&mut self) {
        drop(self.process.stdin.take());
        for _ in 0..30 {
            if matches!(self.process.try_wait(), Ok(Some(_))) {
                return;
            }
            thread::sleep(Duration::from_millis(100));
        }
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}
impl Room {
    fn open(root: &Path, server: &Server) -> Result<Self> {
        crate::network::prepare_rooms()?;
        let binary = std::env::current_exe()?.with_file_name("chill-rooms-host");
        let profile = signed_profile(root, server)?;
        let fingerprint = profile.verify()?;
        let mut cmd = Command::new(binary);
        let key = room_key(root, server, false)?;
        cmd.arg("--persistent");
        cmd.arg("--profile").arg(serde_json::to_string(&profile)?);
        cmd.arg("--port")
            .arg(server.settings.port.to_string())
            .arg("--coordinator-timeout")
            .arg(server.settings.coordinator_timeout.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        bind_child(&mut cmd);
        let mut process = cmd
            .spawn()
            .context("Установи пакет ChillServer с модулем chill-rooms-host")?;
        let output = process.stdout.take().unwrap();
        let state = Arc::new(Mutex::new(json!({"state":"connecting"})));
        let copy = state.clone();
        let (tx, rx) = mpsc::sync_channel(2);
        thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                let Ok(v) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if v["type"] == "invite" {
                    let _ = tx.try_send(v);
                } else {
                    let mut room = json!({"state":v["state"],"transport":v["transport"],"direct_peers":v["directPeers"],"error":v["error"]});
                    if let Some(route @ ("private" | "missing" | "public" | "direct")) =
                        v["route"].as_str()
                    {
                        room["route"] = json!(route);
                    }
                    *copy.lock().unwrap() = room;
                }
            }
            let mut last = copy.lock().unwrap();
            if last["state"] != "error" {
                *last = json!({"state":"closed"})
            }
        });
        let mut r = Self {
            code: join_code(&key),
            process,
            status: state,
            invitations: rx,
            fingerprint,
        };
        writeln!(
            r.process
                .stdin
                .as_mut()
                .context("Нет связи с модулем комнат")?,
            "{}",
            json!({"type":"register","secret":hex::encode(key)})
        )?;
        let until = Instant::now() + Duration::from_secs(40);
        while Instant::now() < until {
            let v = r.info();
            match v["state"].as_str() {
                Some("connected") => return Ok(r),
                Some("error" | "closed") => bail!("Комнаты недоступны: {}", v["error"]),
                _ => thread::sleep(Duration::from_millis(100)),
            }
        }
        bail!("Не удалось создать комнату. Проверь подключение к интернету")
    }
    fn info(&self) -> Value {
        self.status.lock().unwrap().clone()
    }
    fn invite(&mut self) -> Result<Value> {
        ensure!(
            self.info()["state"] == "connected",
            "Координатор недоступен. Новые входы запрещены"
        );
        let id = Uuid::new_v4().to_string();
        writeln!(
            self.process
                .stdin
                .as_mut()
                .context("Нет связи с модулем комнат")?,
            "{}",
            json!({"type":"invite","id":id})
        )?;
        let end = Instant::now() + Duration::from_secs(12);
        loop {
            let v = self
                .invitations
                .recv_timeout(end.saturating_duration_since(Instant::now()))
                .context("Координатор не подтвердил код")?;
            if v["id"] != id {
                continue;
            }
            ensure!(
                v["code"] == self.code,
                "Нельзя выдать приглашение: {}",
                v["error"]
            );
            let code = format!("CS-{}", self.code);
            return Ok(
                json!({"code":code,"fingerprint":&self.fingerprint[..20],"warning":IP_WARNING,"persistent":true,"expires_in_seconds":0}),
            );
        }
    }
}

pub struct Game {
    pub id: Uuid,
    child: Child,
    addr: SocketAddr,
    loaded: Arc<AtomicBool>,
    stopping: bool,
    ready: bool,
    warnings: Vec<String>,
    room: Option<Room>,
    announcement: Option<crate::network::Announcement>,
}
impl Game {
    pub fn spawn(root: &Path, s: &Server) -> Result<Self> {
        ensure!(
            s.eula_accepted,
            "Открой {} и прими условия через chillctl eula {} --accept",
            model::EULA,
            s.name
        );
        s.check_origin(root)?;
        let installed = download::install(root, s)?;
        let bin = download::java(root, installed.java_major)?;
        let jar = download::jar_path(root, &installed)?;
        let data = s.data(root);
        fs::create_dir_all(&data)?;
        reject_symlink(&data)?;
        download::seed_paperclip(root, s, &jar)?;
        let (whitelist, warnings) = download::game_whitelist(root, s)?;
        let settings = data.join("server.properties");
        let old = if settings.try_exists()? {
            reject_symlink(&settings)?;
            ensure!(
                fs::metadata(&settings)?.len() < 1024 * 1024,
                "server.properties слишком велик"
            );
            fs::read_to_string(&settings)?
        } else {
            String::new()
        };
        let room = if s.settings.network == Network::Rooms {
            Some(Room::open(root, s)?)
        } else {
            None
        };
        let host = s.host()?;
        let addr = SocketAddr::from((host, s.settings.port));
        let announcement = if s.settings.network == Network::Lan {
            crate::network::Announcement::new(host, s.settings.port, &s.name).ok()
        } else {
            None
        };
        drop(
            TcpListener::bind(addr)
                .with_context(|| format!("Порт занят или недоступен интерфейс {addr}"))?,
        );
        write_atomic(&settings, s.properties(&old, host).as_bytes())?;
        write_atomic(&data.join("eula.txt"), b"eula=true\n")?;
        if s.settings.whitelist_enabled {
            save_json(&data.join("whitelist.json"), &whitelist)?;
        }
        let log = log_path(root, s);
        if log.try_exists()? {
            reject_symlink(&log)?;
            if fs::metadata(&log)?.len() > 8 << 20 {
                fs::rename(&log, s.dir(root).join("previous.log"))?;
            }
        }
        let stdout = OpenOptions::new().create(true).append(true).open(&log)?;
        let stderr = stdout.try_clone()?;
        let mut cmd = Command::new(bin);
        crate::network::limit_cpu(&mut cmd, s.settings.cpu)?;
        cmd.current_dir(&data)
            .arg("-Xms512M")
            .arg(format!("-Xmx{}M", s.settings.heap_mib))
            .arg("-Djava.awt.headless=true")
            .arg("-jar")
            .arg(jar)
            .arg("nogui")
            .env_remove("JAVA_TOOL_OPTIONS")
            .env_remove("_JAVA_OPTIONS")
            .env_remove("JDK_JAVA_OPTIONS")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::from(stderr));
        bind_child(&mut cmd);
        let mut child = cmd.spawn().context("Не удалось запустить Java")?;
        let input = child.stdout.take().unwrap();
        let loaded = Arc::new(AtomicBool::new(false));
        let flag = loaded.clone();
        thread::spawn(move || collect_output(input, stdout, flag));
        Ok(Self {
            id: s.server_id,
            child,
            addr,
            loaded,
            stopping: false,
            ready: false,
            warnings,
            room,
            announcement,
        })
    }
    pub fn tick(&mut self) {
        if self.announcement.is_some() && self.ready() {
            if let Some(a) = self.announcement.as_mut() {
                a.tick()
            }
        }
    }
    pub fn command(&mut self, line: &str) -> Result<()> {
        ensure!(!self.stopping, "Сервер уже останавливается");
        ensure!(
            line.len() <= 2048 && !line.chars().any(|c| c.is_control()),
            "Команда должна быть одной строкой до 2048 байт"
        );
        let text = line.trim().trim_start_matches('/').trim();
        ensure!(!text.is_empty(), "Пустая команда");
        let pipe = self
            .child
            .stdin
            .as_mut()
            .context("Консоль Java недоступна")?;
        writeln!(pipe, "{text}")?;
        pipe.flush()?;
        if text.eq_ignore_ascii_case("stop") {
            self.stopping = true
        }
        Ok(())
    }
    pub fn exited(&mut self) -> Result<Option<String>> {
        Ok(self.child.try_wait()?.map(|s| s.to_string()))
    }
    pub fn ready(&mut self) -> bool {
        if !self.ready && !self.stopping && self.loaded.load(Ordering::Acquire) {
            let mut probe = self.addr;
            if probe.ip().is_unspecified() {
                probe.set_ip(std::net::Ipv4Addr::LOCALHOST.into());
            }
            self.ready = TcpStream::connect_timeout(&probe, Duration::from_millis(400)).is_ok()
        }
        self.ready && !self.stopping
    }
    pub fn status(&mut self) -> Value {
        let state = if self.stopping {
            "stopping"
        } else if self.ready() {
            "ready"
        } else {
            "starting"
        };
        json!({"state":state,"warnings":self.warnings,"announcing":self.announcement.is_some(),"pid":self.child.id(),"address":self.addr.to_string(),"room":self.room.as_ref().map(Room::info)})
    }
    pub fn invite(&mut self, root: &Path, server: &Server, rotate: bool) -> Result<Value> {
        ensure!(self.ready(), "Сервер ещё не готов");
        ensure!(
            server.settings.network == Network::Rooms && self.addr.ip() == server.host()?,
            "Выбери «Через комнаты» и перезапусти мир"
        );
        if rotate {
            // Write atomically before closing sessions. A failed disk write must
            // leave the previous room usable; never resurrect a revoked code.
            room_key(root, server, true)?;
            drop(self.room.take());
        }
        if self
            .room
            .as_ref()
            .is_none_or(|r| matches!(r.info()["state"].as_str(), Some("error" | "closed")))
        {
            drop(self.room.take());
            self.room = Some(Room::open(root, server)?);
        }
        self.room
            .as_mut()
            .context("Не удалось создать комнату")?
            .invite()
    }
    pub fn stop(&mut self) -> Result<()> {
        if !self.stopping && self.exited()?.is_none() {
            let input = self
                .child
                .stdin
                .as_mut()
                .context("Нет управляющего потока Java")?;
            writeln!(input, "stop")?;
            input.flush()?;
            self.stopping = true;
        }
        let until = Instant::now() + Duration::from_secs(75);
        while self.exited()?.is_none() {
            ensure!(
                Instant::now() < until,
                "Java ещё сохраняет мир. Принудительное завершение не выполнялось"
            );
            thread::sleep(Duration::from_millis(150))
        }
        Ok(())
    }
}
fn collect_output(input: impl Read, mut log: File, loaded: Arc<AtomicBool>) {
    let mut reader = BufReader::new(input);
    let mut line = Vec::new();
    loop {
        line.clear();
        if !matches!((&mut reader).take(64*1024).read_until(b'\n',&mut line),Ok(n) if n>0) {
            break;
        }
        if String::from_utf8_lossy(&line).contains("Done (") {
            loaded.store(true, Ordering::Release)
        }
        // Даже при заполненном диске продолжаем читать stdout, чтобы не блокировать JVM.
        let _ = log.write_all(&line);
    }
}
fn log_path(root: &Path, s: &Server) -> std::path::PathBuf {
    s.dir(root).join("console.log")
}
pub fn logs(root: &Path, s: &Server, n: usize) -> Result<Vec<String>> {
    let file = log_path(root, s);
    if !file.try_exists()? {
        return Ok(Vec::new());
    }
    reject_symlink(&file)?;
    let mut f = File::open(file)?;
    let end = f.metadata()?.len();
    f.seek(SeekFrom::Start(end.saturating_sub(65536)))?;
    let mut data = Vec::new();
    f.take(65536).read_to_end(&mut data)?;
    let mut lines = String::from_utf8_lossy(&data)
        .lines()
        .rev()
        .take(n.clamp(1, 300))
        .map(|s| s.chars().filter(|ch| !ch.is_control()).collect::<String>())
        .collect::<Vec<_>>();
    lines.reverse();
    Ok(lines)
}
pub fn preflight(s: &Server) -> Value {
    let m = memory::read();
    let mut warnings = s
        .warnings()
        .into_iter()
        .map(String::from)
        .collect::<Vec<_>>();
    if let Some(w) = m.warning(s.settings.heap_mib) {
        warnings.push(w)
    }
    json!({"available":m,"cpu_available":crate::network::cpu_count(),"settings":s.settings,"heap_mib":s.settings.heap_mib,"warnings":warnings})
}

/// Cursor includes file identity and byte offset. It survives identical log lines
/// and detects replacement after a restart. No persistent SSH session is needed.
pub fn tail(root: &Path, s: &Server, cursor: Option<&str>, lines: usize) -> Result<Value> {
    let path = log_path(root, s);
    if !path.try_exists()? {
        return Ok(json!({"cursor":"empty","lines":[]}));
    }
    reject_symlink(&path)?;
    let mut f = File::open(&path)?;
    let info = f.metadata()?;
    ensure!(info.is_file(), "Некорректный файл консоли");
    #[cfg(unix)]
    let file_id = {
        use std::os::unix::fs::MetadataExt;
        info.ino()
    };
    #[cfg(not(unix))]
    let file_id = info
        .created()
        .ok()
        .and_then(|d| d.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |t| t.as_nanos() as u64);
    let len = info.len();
    let pos = cursor.and_then(|c| c.split_once(':')).and_then(|(key, n)| {
        if key.parse::<u64>().ok() != Some(file_id) {
            return None;
        }
        n.parse::<u64>().ok().filter(|x| *x <= len)
    });
    let offset = pos.unwrap_or_else(|| {
        if cursor.is_none() {
            len.saturating_sub(65536)
        } else {
            0
        }
    });
    f.seek(SeekFrom::Start(offset))?;
    let mut bytes = Vec::new();
    f.take((len - offset).min(65536)).read_to_end(&mut bytes)?;
    let end = bytes.iter().rposition(|b| *b == b'\n').map_or_else(
        || if bytes.len() == 65536 { bytes.len() } else { 0 },
        |i| i + 1,
    );
    let chunk = String::from_utf8_lossy(&bytes[..end]);
    let mut recent = chunk
        .lines()
        .map(|l| l.chars().filter(|c| !c.is_control()).collect::<String>())
        .collect::<Vec<_>>();
    if cursor.is_none() {
        if offset > 0 && !recent.is_empty() {
            recent.remove(0);
        }
        recent.drain(0..recent.len().saturating_sub(lines.min(300)));
    }
    Ok(json!({"cursor":format!("{}:{}",file_id,offset+end as u64),"lines":recent}))
}

#[cfg(test)]
mod stream_tests {
    use super::*;
    #[test]
    fn room_code_is_bound_to_the_world_until_rotated() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let mut s = Server::new(
            "one".into(),
            chill_core::Engine::Paper,
            "1.21.11".into(),
            &Default::default(),
        )
        .unwrap();
        s.save(root).unwrap();
        let before = room_key(root, &s, false).unwrap();
        let code = join_code(&before);
        assert_eq!(code.len(), 20);
        assert!(code
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_lowercase()));
        s.name = "renamed".into();
        s.save(root).unwrap();
        let loaded = model::lookup(root, &s.name).unwrap();
        assert_eq!(room_key(root, &loaded, false).unwrap(), before);
        assert!(!serde_json::to_string(&loaded)
            .unwrap()
            .contains(&hex::encode(before)));
        let next = room_key(root, &s, true).unwrap();
        assert_ne!(join_code(&next), code);
        assert_eq!(room_key(root, &loaded, false).unwrap(), next);
        revoke(root, &s).unwrap();
        assert_ne!(room_key(root, &s, false).unwrap(), next);
    }

    #[test]
    fn cursor_waits_for_newline_and_preserves_duplicates() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let s = Server::new(
            "one".into(),
            chill_core::Engine::Paper,
            "1.21.11".into(),
            &Default::default(),
        )
        .unwrap();
        s.save(root).unwrap();
        let path = log_path(root, &s);
        fs::write(&path, "a\nb\nc\nне").unwrap();
        let first = tail(root, &s, None, 2).unwrap();
        assert_eq!(first["lines"], json!(["b", "c"]));
        OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all("т\nc\nc\n".as_bytes())
            .unwrap();
        let next = tail(root, &s, first["cursor"].as_str(), 2).unwrap();
        assert_eq!(next["lines"], json!(["нет", "c", "c"]));
        assert_eq!(
            tail(root, &s, next["cursor"].as_str(), 1).unwrap()["lines"],
            json!([])
        );
        fs::write(path, "new\n").unwrap();
        assert_eq!(
            tail(root, &s, next["cursor"].as_str(), 1).unwrap()["lines"],
            json!(["new"])
        );
    }
}
