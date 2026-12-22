use anyhow::{bail, ensure, Context, Result};
use chill_core::{validate_name, validate_version, Engine};
use clap::{Args, ValueEnum};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use uuid::Uuid;

pub const HOST: &str = "10.100.10.1";
pub const ROOM_CAPACITY: u8 = 253;
pub const EULA: &str = "https://www.minecraft.net/en-us/eula";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Network {
    #[cfg_attr(not(target_os = "linux"), default)]
    #[value(hide = true)]
    Local,
    #[value(hide = true)]
    Lan,
    #[cfg_attr(target_os = "linux", default)]
    #[serde(alias = "tickets")]
    #[value(alias = "tickets")]
    Rooms,
    Public,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Server {
    pub server_id: Uuid,
    pub name: String,
    pub engine: Engine,
    pub version: String,
    pub settings: Settings,
    pub eula_accepted: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    #[serde(default)]
    pub cpu: u16,
    #[serde(default)]
    pub lan_ip: Option<std::net::Ipv4Addr>,
    pub heap_mib: u32,
    pub port: u16,
    pub online_mode: bool,
    pub network: Network,
    pub view_distance: u8,
    pub simulation_distance: u8,
    pub max_players: u8,
    pub coordinator_timeout: u32,
    #[serde(default = "whitelist_default")]
    pub whitelist_enabled: bool,
    pub whitelist: Vec<String>,
}
// Older versions always enforced the list, including an empty one.
fn whitelist_default() -> bool {
    true
}
#[derive(Debug, Default, Args, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct Changes {
    /// Максимальная куча Java в МиБ
    #[arg(long)]
    pub heap: Option<u32>,
    /// Сколько логических процессоров использовать. 0 — все доступные
    #[arg(long, visible_alias = "cores")]
    pub cpu: Option<u16>,
    /// Частный IPv4 интерфейса LAN. 0.0.0.0 возвращает автовыбор
    #[arg(long)]
    pub lan_ip: Option<std::net::Ipv4Addr>,
    /// Заменить белый список (ники через запятую)
    #[arg(long, value_delimiter = ',')]
    pub whitelist: Option<Vec<String>>,
    /// Ограничить вход белым списком в любом режиме подключения
    #[arg(long, action=clap::ArgAction::Set)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub whitelist_enabled: Option<bool>,
    #[arg(long)]
    pub port: Option<u16>,
    /// Тип сервера. true — лицензия, false — пиратский
    #[arg(long,action=clap::ArgAction::Set)]
    pub online_mode: Option<bool>,
    /// rooms — через комнаты ChillLauncher, public — публичный адрес
    #[arg(long, value_enum)]
    pub network: Option<Network>,
    #[arg(long)]
    pub view_distance: Option<u8>,
    #[arg(long)]
    pub simulation_distance: Option<u8>,
    #[arg(long)]
    pub max_players: Option<u8>,
    /// Через сколько секунд без координатора закрыть сессию. 0 — без таймера.
    #[arg(long, hide = true)]
    pub coordinator_timeout: Option<u32>,
}
impl Server {
    pub fn new(name: String, engine: Engine, version: String, changes: &Changes) -> Result<Self> {
        let mut s = Self {
            server_id: Uuid::new_v4(),
            name,
            engine,
            version,
            eula_accepted: false,
            settings: Settings {
                cpu: 0,
                lan_ip: None,
                heap_mib: engine.heap(),
                port: 25565,
                online_mode: true,
                network: Network::default(),
                view_distance: 6,
                simulation_distance: 4,
                max_players: 2,
                coordinator_timeout: 0,
                whitelist_enabled: true,
                whitelist: Vec::new(),
            },
        };
        s.configure(changes)?;
        Ok(s)
    }
    pub fn configure(&mut self, c: &Changes) -> Result<()> {
        let opt = &mut self.settings;
        if let Some(v) = c.heap {
            opt.heap_mib = v
        }
        if let Some(v) = c.cpu {
            opt.cpu = v;
        }
        if let Some(v) = c.lan_ip {
            opt.lan_ip = (!v.is_unspecified()).then_some(v);
        }
        if let Some(v) = &c.whitelist {
            opt.whitelist = v.clone();
        }
        if let Some(v) = c.whitelist_enabled {
            opt.whitelist_enabled = v;
        }
        if let Some(v) = c.port {
            opt.port = v
        }
        if let Some(v) = c.network {
            opt.network = v
        }
        if let Some(v) = c.view_distance {
            opt.view_distance = v
        }
        if let Some(v) = c.simulation_distance {
            opt.simulation_distance = v
        }
        if let Some(v) = c.max_players {
            opt.max_players = v
        }
        if let Some(v) = c.online_mode {
            opt.online_mode = v
        }
        if let Some(v) = c.coordinator_timeout {
            opt.coordinator_timeout = v
        }
        ensure!(opt.network != Network::Rooms || opt.max_players <= ROOM_CAPACITY,
            "В комнате помещается до {ROOM_CAPACITY} игроков. Укажи --max-players {ROOM_CAPACITY} или меньше");
        self.validate()
    }
    pub fn validate(&self) -> Result<()> {
        validate_name(&self.name)?;
        validate_version(&self.version)?;
        let s = &self.settings;
        ensure!(
            (1024..=262144).contains(&s.heap_mib),
            "Размер кучи от 1024 до 262144 МиБ"
        );
        ensure!(
            s.port >= 1024 && !matches!(s.port, 3389 | 5985 | 5986),
            "Недопустимый игровой порт"
        );
        ensure!(
            (2..=32).contains(&s.view_distance) && (3..=32).contains(&s.simulation_distance),
            "Проверь дальность обзора (2–32) и симуляции (3–32)"
        );
        ensure!(s.max_players > 0, "Нужен хотя бы один слот");
        if let Some(ip) = s.lan_ip {
            ensure!(
                crate::network::private(ip),
                "Укажи частный IPv4 компьютера в локальной сети"
            )
        }
        validate_whitelist(&s.whitelist)
    }
    pub fn host(&self) -> Result<std::net::Ipv4Addr> {
        match self.settings.network {
            Network::Local => Ok(std::net::Ipv4Addr::LOCALHOST),
            Network::Rooms => Ok(HOST.parse()?),
            Network::Public => Ok(std::net::Ipv4Addr::UNSPECIFIED),
            Network::Lan => crate::network::lan(self.settings.lan_ip),
        }
    }
    pub fn warnings(&self) -> Vec<&'static str> {
        let mut warnings = Vec::new();
        if self.engine == Engine::Vanilla {
            warnings.push(
                "Vanilla может требовать больше памяти. Ориентир 2048–2560 МиБ плюс расход JVM.",
            )
        }
        if self.settings.heap_mib == 1024 {
            warnings.push(
                "1024 МиБ — только пробный запуск. При генерации мира памяти может не хватить.",
            )
        }
        if !self.settings.online_mode {
            warnings.push("На пиратском сервере игрок может выбрать чужой ник.")
        }
        if !self.settings.whitelist_enabled {
            warnings.push(if self.settings.network == Network::Rooms {
                "Белый список выключен. Войти может любой игрок с кодом комнаты."
            } else {
                "Белый список выключен. Войти может любой игрок, которому доступен адрес сервера."
            })
        } else if self.settings.whitelist.is_empty() {
            warnings.push("Белый список пуст. До входа выполни allow с ником игрока.")
        }
        warnings
    }
    pub fn dir(&self, root: &Path) -> PathBuf {
        root.join("servers").join(self.server_id.to_string())
    }
    pub fn data(&self, root: &Path) -> PathBuf {
        self.dir(root).join("data")
    }
    pub fn save(&self, root: &Path) -> Result<()> {
        self.validate()?;
        let dir = self.dir(root);
        fs::create_dir_all(&dir)?;
        reject_symlink(&dir)?;
        let lock = dir.join("origin.json");
        let identity = serde_json::json!({"server_id":self.server_id,"engine":self.engine,"version":self.version});
        if lock.try_exists()? {
            ensure!(
                json_file::<serde_json::Value>(&lock)? == identity,
                "Менять ядро или версию поверх мира нельзя. Нужна отдельная миграция и копия."
            );
        } else {
            ensure!(
                !dir.join("server.json").try_exists()? && !dir.join("data").try_exists()?,
                "Нет исходного описания мира"
            );
            save_json(&lock, &identity)?;
        }
        save_json(&dir.join("server.json"), self)
    }
    pub fn check_origin(&self, root: &Path) -> Result<()> {
        self.check_origin_at(&self.dir(root))
    }
    fn check_origin_at(&self, dir: &Path) -> Result<()> {
        self.validate()?;
        let identity: serde_json::Value = json_file(&dir.join("origin.json"))?;
        ensure!(
            identity
                == serde_json::json!({"server_id":self.server_id,"engine":self.engine,"version":self.version}),
            "Запрещена незаметная смена ядра или версии. Сначала сделай копию и перенеси мир."
        );
        Ok(())
    }
    pub fn properties(&self, old: &str, host: std::net::Ipv4Addr) -> String {
        let s = &self.settings;
        let pairs = [
            ("server-ip", host.to_string()),
            ("server-port", s.port.to_string()),
            ("level-name", "world".into()),
            ("white-list", s.whitelist_enabled.to_string()),
            ("enforce-whitelist", s.whitelist_enabled.to_string()),
            ("online-mode", s.online_mode.to_string()),
            ("enforce-secure-profile", s.online_mode.to_string()),
            ("enable-rcon", "false".into()),
            ("enable-query", "false".into()),
            ("enable-jmx-monitoring", "false".into()),
            ("management-server-enabled", "false".into()),
            // Legacy rooms may have been created with more slots than the subnet has addresses.
            (
                "max-players",
                if s.network == Network::Rooms {
                    s.max_players.min(ROOM_CAPACITY)
                } else {
                    s.max_players
                }
                .to_string(),
            ),
            ("view-distance", s.view_distance.to_string()),
            ("simulation-distance", s.simulation_distance.to_string()),
        ];
        // Не принимаем продолжения строк и экранированные ключи из произвольного properties.
        let mut result = String::new();
        for line in old.lines() {
            let Some((key, _)) = line.split_once('=') else {
                continue;
            };
            if !key.is_empty()
                && key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
                && !pairs.iter().any(|(k, _)| *k == key)
                && !line.ends_with('\\')
                && !key.starts_with("rcon.")
            {
                result.push_str(line);
                result.push('\n')
            }
        }
        for (k, v) in pairs {
            result.push_str(&format!("{k}={v}\n"))
        }
        result
    }
}
pub fn validate_player(n: &str) -> Result<()> {
    ensure!(
        (1..=16).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
        "Ник должен содержать от 1 до 16 латинских букв, цифр или знаков _"
    );
    Ok(())
}
pub fn validate_whitelist(players: &[String]) -> Result<()> {
    ensure!(
        players.len() <= 500,
        "В белом списке может быть до 500 игроков"
    );
    let mut names = std::collections::HashSet::new();
    for name in players {
        validate_player(name)?;
        ensure!(
            names.insert(name.to_ascii_lowercase()),
            "Ник {name} повторяется в белом списке"
        );
    }
    Ok(())
}
pub fn list(root: &Path) -> Result<Vec<Server>> {
    let list = scan(&root.join("servers"))?;
    ensure!(
        !list.windows(2).any(|p| p[0].name == p[1].name),
        "Обнаружены два сервера с одним именем"
    );
    Ok(list)
}
pub fn trash(root: &Path) -> Result<Vec<Server>> {
    scan(&root.join("trash"))
}
fn scan(dir: &Path) -> Result<Vec<Server>> {
    if !dir.try_exists()? {
        return Ok(Vec::new());
    }
    reject_symlink(dir)?;
    let mut list = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if Uuid::parse_str(&entry.file_name().to_string_lossy()).is_err() {
            continue;
        }
        reject_symlink(&path)?;
        if !path.join("server.json").try_exists()? {
            continue;
        }
        let loaded = (|| -> Result<Server> {
            let s: Server = json_file(&path.join("server.json"))?;
            ensure!(path == dir.join(s.server_id.to_string()), "Несовпадение ID в каталоге сервера");
            s.check_origin_at(&path)?;
            Ok(s)
        })();
        let s = match loaded {
            Ok(s)=>s,
            Err(e)=>{
                eprintln!("Пропущена повреждённая запись {}: {e}",path.display());
                continue;
            }
        };
        list.push(s);
    }
    list.sort_by(|a, b| (&a.name, a.server_id).cmp(&(&b.name, b.server_id)));
    Ok(list)
}
// Both directories belong to a single, locked Control. One rename moves the
// entire instance, including backups and plugins, without following its files.
pub(crate) fn move_to_trash(root: &Path, id: Uuid, deleting: bool) -> Result<()> {
    let live = root.join("servers");
    let trash = root.join("trash");
    if deleting {
        fs::create_dir_all(&trash)?;
    }
    reject_symlink(&live)?;
    reject_symlink(&trash)?;
    let (from, to) = if deleting {
        (live, trash)
    } else {
        (trash, live)
    };
    let src = from.join(id.to_string());
    let dest = to.join(id.to_string());
    reject_symlink(&src)?;
    match fs::symlink_metadata(&dest) {
        Ok(_) => bail!("Каталог с ID {id} уже существует. Проверь chillctl trash и chillctl list"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        Err(e) => return Err(e.into()),
    }
    fs::rename(src, dest).context("Не удалось переместить каталог сервера")?;
    #[cfg(unix)]
    for dir in [to, from] {
        fs::File::open(dir)?.sync_all()?;
    }
    Ok(())
}
pub fn lookup(root: &Path, name: &str) -> Result<Server> {
    validate_name(name)?;
    list(root)?
        .into_iter()
        .find(|s| s.name == name)
        .with_context(|| format!("Сервер {name} не найден"))
}
pub fn reject_symlink(path: &Path) -> Result<()> {
    if fs::symlink_metadata(path)?.file_type().is_symlink() {
        bail!("Недопустимая ссылка: {}", path.display())
    }
    Ok(())
}
pub fn json_file<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    reject_symlink(path)?;
    let m = fs::metadata(path)?;
    ensure!(
        m.is_file() && m.len() <= 8 << 20,
        "Недопустимый файл настроек"
    );
    serde_json::from_slice(&fs::read(path)?).with_context(|| format!("Ошибка в {}", path.display()))
}
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().context("Нет родительского каталога")?;
    fs::create_dir_all(parent)?;
    reject_symlink(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|e| e.error)?;
    #[cfg(unix)]
    fs::File::open(parent)?.sync_all()?;
    Ok(())
}
pub fn save_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    write_atomic(path, &serde_json::to_vec_pretty(value)?)
}
pub fn sha256(path: &Path) -> Result<String> {
    reject_symlink(path)?;
    let mut file = fs::File::open(path)?;
    let mut hash = Sha256::new();
    std::io::copy(&mut file, &mut hash)?;
    Ok(hex::encode(hash.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_and_identity() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Server::new(
            "world_a-1".into(),
            Engine::Paper,
            "1.21.11".into(),
            &Changes::default(),
        )
        .unwrap();
        assert_eq!(s.settings.heap_mib, 1536);
        assert_eq!(s.settings.coordinator_timeout, 0);
        s.save(dir.path()).unwrap();
        let id = s.server_id;
        s.name = "x".into();
        s.save(dir.path()).unwrap();
        assert_eq!(lookup(dir.path(), "x").unwrap().server_id, id);
        s.engine = Engine::Vanilla;
        assert!(s.save(dir.path()).is_err());
    }
    #[test]
    fn room_whitelist_can_be_toggled_without_losing_names() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Server::new(
            "room".into(),
            Engine::Paper,
            "1.21.11".into(),
            &Changes {
                network: Some(Network::Rooms),
                whitelist_enabled: Some(false),
                ..Default::default()
            },
        )
        .unwrap();
        s.save(dir.path()).unwrap();
        let props = s.properties(
            "server-ip=10.10.0.1\nwhite-list=true\nenforce-whitelist=true\n",
            s.host().unwrap(),
        );
        assert!(props.contains("white-list=false\n"));
        assert!(props.contains("enforce-whitelist=false\n"));
        assert!(props.contains("server-ip=10.100.10.1\n"));
        assert_eq!(props.matches("server-ip=").count(), 1);
        assert!(props.contains("online-mode=true\n"));
        s.configure(&Changes {
            whitelist_enabled: Some(true),
            whitelist: Some(vec!["Alex".into()]),
            ..Default::default()
        })
        .unwrap();
        let props = s.properties(&props, s.host().unwrap());
        assert!(props.contains("white-list=true\n"));
        assert!(props.contains("enforce-whitelist=true\n"));
        s.configure(&Changes {
            whitelist_enabled: Some(false),
            ..Default::default()
        })
        .unwrap();
        s.save(dir.path()).unwrap();
        let reloaded = lookup(dir.path(), "room").unwrap().settings;
        assert!(!reloaded.whitelist_enabled);
        assert_eq!(reloaded.whitelist, ["Alex"]);
    }
    #[test]
    fn properties_cannot_weaken_network_policy() {
        let s = Server::new(
            "test".into(),
            Engine::Vanilla,
            "1.21.11".into(),
            &Changes {
                online_mode: Some(false),
                network: Some(Network::Rooms),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(s.settings.heap_mib, 2048);
        let props=s.properties("server-ip=0.0.0.0\nenable-rcon=true\nrcon.password=x\nmotd=hi\na=\\\nserver-ip=other\n",s.host().unwrap());
        assert!(
            props.contains("server-ip=10.100.10.1\n")
                && props.contains("online-mode=false\n")
                && props.contains("enable-rcon=false\n")
                && props.contains("motd=hi\n")
        );
        assert!(!props.contains("0.0.0.0") && !props.contains("password"));
        assert_eq!(s.properties(&props, s.host().unwrap()), props);
    }
}
