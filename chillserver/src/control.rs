use crate::{
    backup, download,
    game::{self, Game},
    memory,
    model::{self, Changes, Server},
};
use anyhow::{bail, ensure, Context, Result};
use chill_core::{validate_name, Engine};
use clap::Subcommand;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
};
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize, Subcommand)]
#[serde(tag = "action", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Action {
    /// Создать сервер. Добавь -i, чтобы настроить и запустить его по шагам
    Create {
        name: String,
        /// Открыть мастер. Согласие с EULA, установка и запуск по выбору
        #[arg(short = 'i', long)]
        #[serde(skip)]
        interactive: bool,
        #[arg(long, default_value = "paper")]
        engine: Engine,
        #[arg(long = "version", default_value = "1.21.11")]
        version: String,
        #[command(flatten)]
        #[serde(default)]
        settings: Changes,
    },
    /// Вывести имена и состояние всех серверов
    List,
    /// Состояние ChillServer и всех миров или подробности одного сервера
    Status { name: Option<String> },
    /// Включить игру по домашней сети. Работающий мир сохранится и перезапустится
    Lan {
        name: String,
        #[arg(long)]
        ip: Option<std::net::Ipv4Addr>,
    },
    /// Каталог открывается через RPC. Пути и содержимое не передаются в аргументах shell.
    #[command(skip)]
    Files {
        name: String,
        server_id: Uuid,
        params: Value,
    },
    /// Показать установленные плагины Paper или Purpur
    Plugins { name: String },
    /// Популярные или найденные плагины для ядра и версии сервера
    PluginSearch {
        name: String,
        #[arg(default_value = "")]
        #[serde(default)]
        query: String,
        #[arg(long, value_enum, default_value = "modrinth")]
        #[serde(default)]
        source: crate::plugins::Source,
        /// Пропустить указанное число результатов (по 20 на странице)
        #[arg(long, default_value_t = 0)]
        #[serde(default)]
        offset: u32,
    },
    /// Установить плагин по ID или slug Modrinth либо cf-ID из каталога CurseForge
    PluginInstall {
        name: String,
        project: String,
        #[arg(long)]
        trust: bool,
    },
    /// Отключить установленный плагин, сохранив JAR
    PluginRemove { name: String, project: String },
    /// Полностью удалить управляемый плагин и его описание
    PluginDelete { name: String, project: String },
    /// Консоль Minecraft, /exit для отсоединения. Можно передать одну команду в кавычках
    #[command(visible_alias = "command")]
    Term {
        name: Option<String>,
        command: Option<String>,
    },
    #[command(hide = true)]
    Tail {
        name: String,
        #[arg(long)]
        cursor: Option<String>,
        #[arg(long, default_value_t = 50)]
        lines: usize,
    },
    /// Переименовать сервер с сохранением server_id
    Rename { name: String, new_name: String },
    /// Переместить остановленный сервер и его копии в корзину
    Delete {
        name: String,
        /// Подтвердить удаление без ввода имени
        #[arg(long)]
        #[serde(default)]
        confirm: bool,
        /// Защититься от совпадения имени с другим сервером
        #[arg(long)]
        server_id: Option<Uuid>,
    },
    /// Показать серверы в корзине и их UUID
    Trash,
    /// Вернуть сервер из корзины по UUID из chillctl trash
    Undelete { server_id: Uuid },
    /// Проверить память и конфигурацию без изменения машины
    Check { name: String },
    /// Доступные версии с официального сайта
    Versions { engine: Engine },
    /// Загрузить и проверить серверный JAR и Java. Мир не запускается.
    Install { name: String },
    /// Принять Minecraft EULA только после прочтения https://www.minecraft.net/en-us/eula
    Eula {
        name: String,
        #[arg(long)]
        accept: bool,
    },
    /// Изменить настройки остановленного мира, кроме ядра и версии
    Set {
        name: String,
        #[command(flatten)]
        settings: Changes,
    },
    /// Добавить игрока в белый список при остановленном мире
    Allow { name: String, player: String },
    /// Удалить игрока. При активной игре использовать revoke.
    Disallow { name: String, player: String },
    /// Запустить мир. На Debian работает в фоне, на Windows — в текущем окне.
    Start { name: String },
    /// Штатная остановка с сохранением мира через stdin Minecraft
    Stop { name: String },
    /// Сохранить и заново запустить
    Restart { name: String },
    /// Показать последние строки консоли
    Logs {
        name: Option<String>,
        /// Следить за новыми строками до Ctrl+C
        #[arg(long, short = 'f', visible_alias = "follow")]
        #[serde(skip)]
        alltime: bool,
        #[arg(long, default_value_t = 35)]
        lines: usize,
    },
    /// Получить постоянный код комнаты для друзей
    Invite {
        name: String,
        #[arg(long, hide = true)]
        #[serde(default)]
        ack_ip: bool,
        /// Отключить гостей комнаты и выпустить новый код без перезапуска Minecraft
        #[arg(long)]
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        rotate: bool,
    },
    /// Аннулировать код комнаты, отключить гостей и остановить мир
    Revoke {
        name: String,
        #[arg(long)]
        all: bool,
    },
    /// Сделать проверенную копию остановленного мира
    Backup { name: String },
    /// Вывести ID и время создания копий
    Backups { name: String },
    /// Проверить контрольные суммы копии
    Verify { name: String, backup_id: Uuid },
    /// Проверить копию. С --confirm восстановить в отдельной папке и переключить мир.
    Restore {
        name: String,
        backup_id: Uuid,
        #[arg(long)]
        confirm: bool,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub protocol: u8,
    pub operation_id: Uuid,
    pub request: Action,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Reply {
    pub protocol: u8,
    pub operation_id: Uuid,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}
impl Reply {
    pub fn from_result(id: Uuid, result: Result<Value>) -> Self {
        let (result, error) = match result {
            Ok(v) => (Some(v), None),
            Err(e) => (None, Some(format!("{e:#}"))),
        };
        Self {
            protocol: 1,
            operation_id: id,
            ok: error.is_none(),
            result,
            error,
        }
    }
}
#[derive(Serialize, Deserialize)]
struct Record {
    hash: String,
    reply: Option<Reply>,
}
pub struct Control {
    root: PathBuf,
    _lock: File,
    pub game: Option<Game>,
    #[cfg(target_os = "linux")]
    transfers: crate::files::Transfers,
    last_exit: Option<(Uuid, String)>,
    records_since_cleanup: u32,
}
// Only prune complete operation records. An unfinished operation may still
// need reconciliation after a crash and must never be replayed automatically.
fn prune_operations(root:&Path) {
    let Ok(items)=fs::read_dir(root.join("operations")) else{return};
    let mut records:Vec<_>=items.flatten().filter_map(|e|{
        let p=e.path();
        if p.extension()?.to_str()? != "json" || !e.file_type().ok()?.is_file()
            || Uuid::parse_str(p.file_stem()?.to_str()?).is_err() {return None}
        Some((e.metadata().ok()?.modified().ok()?,p))
    }).collect();
    records.sort_unstable_by_key(|r|std::cmp::Reverse(r.0));
    for (i,(modified,path)) in records.into_iter().enumerate() {
        let age=modified.elapsed().unwrap_or_default().as_secs();
        if (age>30*86400 || (i>=4096 && age>86400))
            && model::json_file::<Record>(&path).is_ok_and(|v|v.reply.is_some()) {
            let _=fs::remove_file(path);
        }
    }
}
impl Control {
    pub fn open(path: &Path) -> Result<Self> {
        fs::create_dir_all(path)?;
        model::reject_symlink(path)?;
        let root = path.canonicalize()?;
        for key in ["servers", "operations", "jars", "runtime"] {
            let d = root.join(key);
            fs::create_dir_all(&d)?;
            model::reject_symlink(&d)?;
        }
        let lock = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(root.join(".lock"))?;
        lock.try_lock()
            .context("Каталог уже занят. Подключись к запущенной службе")?;
        prune_operations(&root);
        Ok(Self {
            root,
            _lock: lock,
            game: None,
            #[cfg(target_os = "linux")]
            transfers: Default::default(),
            last_exit: None,
            records_since_cleanup: 0,
        })
    }
    /// Метку "начато" сохраняем до изменения мира. После сбоя неопределённую операцию повторно не выполняем.
    pub fn handle(&mut self, req: &Request) -> Reply {
        match self.checked(req) {
            Ok(reply) => reply,
            Err(e) => Reply::from_result(req.operation_id, Err(e)),
        }
    }
    fn checked(&mut self, r: &Request) -> Result<Reply> {
        ensure!(
            r.protocol == 1 && !r.operation_id.is_nil(),
            "Нужен протокол 1 и непустой UUID операции"
        );
        self.reap()?;
        if matches!(
            r.request,
            Action::List
                | Action::Files { .. }
                | Action::Trash
                | Action::Delete { confirm: false, .. }
                | Action::Check { .. }
                | Action::Versions { .. }
                | Action::Status { .. }
                | Action::Logs { .. }
                | Action::Tail { .. }
                | Action::PluginSearch { .. }
                | Action::Plugins { .. }
                | Action::Verify { .. }
                | Action::Backups { .. }
                | Action::Invite { rotate: false, .. }
                | Action::Restore { confirm: false, .. }
        ) {
            return Ok(Reply::from_result(r.operation_id, self.apply(&r.request)));
        }
        let path = self
            .root
            .join("operations")
            .join(format!("{}.json", r.operation_id));
        let hash = hex::encode(Sha256::digest(serde_json::to_vec(&r.request)?));
        if path.try_exists()? {
            let old: Record = model::json_file(&path)?;
            ensure!(
                old.hash == hash,
                "Этот operation_id уже занят другим запросом"
            );
            return old
                .reply
                .context("Операция была прервана. Сверь status перед новым запросом");
        }
        self.records_since_cleanup+=1;
        if self.records_since_cleanup>=128 {
            prune_operations(&self.root);
            self.records_since_cleanup=0;
        }
        let mut record = Record { hash, reply: None };
        model::save_json(&path, &record)?;
        let reply = Reply::from_result(r.operation_id, self.apply(&r.request));
        record.reply = Some(if matches!(r.request, Action::Invite { .. }) && reply.ok {
            // Код не попадает в журнал. Повторный rpc с тем же ID не выпускает новый.
            Reply::from_result(
                r.operation_id,
                Ok(json!({"issued":true,"code_omitted":true})),
            )
        } else {
            reply.clone()
        });
        model::save_json(&path, &record)?;
        Ok(reply)
    }
    pub fn reap(&mut self) -> Result<()> {
        #[cfg(target_os = "linux")]
        self.transfers.expire();
        if let Some(game) = self.game.as_mut() {
            if let Some(exit) = game.exited()? {
                self.last_exit = Some((game.id, exit));
                self.game = None;
            }
        }
        Ok(())
    }
    pub fn shutdown(&mut self) -> Result<()> {
        if let Some(g) = self.game.as_mut() {
            g.stop()?
        }
        self.reap()
    }
    fn stopped(&self, id: Uuid) -> Result<()> {
        ensure!(
            !self.game.as_ref().is_some_and(|g| g.id == id),
            "Сначала штатно останови этот сервер"
        );
        Ok(())
    }
    fn status(&mut self, s: &Server) -> Value {
        let mut state = json!({"state":"stopped"});
        if let Some(g) = self.game.as_mut().filter(|g| g.id == s.server_id) {
            state = g.status()
        } else if let Some((_, why)) = self.last_exit.as_ref().filter(|(id, _)| *id == s.server_id)
        {
            state["last_exit"] = json!(why)
        }
        state
    }
    fn apply(&mut self, action: &Action) -> Result<Value> {
        use Action::*;
        let root = self.root.clone();
        let name = match action {
            Create {
                name,
                engine,
                version,
                settings,
                ..
            } => {
                let s = Server::new(name.clone(), *engine, version.clone(), settings)?;
                ensure!(
                    !model::list(&root)?.iter().any(|e| e.name == *name),
                    "Имя уже занято на этом компьютере"
                );
                s.save(&root)?;
                return Ok(json!({"server":s,"warnings":s.warnings()}));
            }
            Trash => {
                let servers = model::trash(&root)?.into_iter().map(|s|
                    json!({"name":s.name,"server_id":s.server_id,"engine":s.engine,"version":s.version})
                ).collect::<Vec<_>>();
                return Ok(json!(servers));
            }
            Undelete { server_id } => {
                let s = model::trash(&root)?
                    .into_iter()
                    .find(|s| s.server_id == *server_id)
                    .context("Сервер с этим UUID не найден. Проверь chillctl trash")?;
                ensure!(!model::list(&root)?.iter().any(|e| e.name == s.name),
                    "Имя {} уже занято. Переименуй текущий сервер через chillctl rename {} НОВОЕ_ИМЯ", s.name, s.name);
                model::move_to_trash(&root, s.server_id, false)?;
                return Ok(json!({"name":s.name,"server_id":s.server_id}));
            }
            List | Status { name: None } => {
                let mut servers = Vec::new();
                for s in model::list(&root)? {
                    let state = self.status(&s);
                    servers.push(json!({"name":s.name,"server_id":s.server_id,"engine":s.engine,"version":s.version,"heap_mib":s.settings.heap_mib,"state":state["state"],"network":s.settings.network,"address":state["address"],"service_version":env!("CARGO_PKG_VERSION")}))
                }
                if matches!(action, Status { .. }) {
                    return Ok(
                        json!({"servers":servers,"version":env!("CARGO_PKG_VERSION"),"service_version":env!("CARGO_PKG_VERSION"),"root":root,"memory":memory::read(),"cpu_available":crate::network::cpu_count(),"lan_ip":crate::network::lan(None).ok(),"rooms_supported":cfg!(target_os = "linux"),"tun":crate::network::rooms_ready()}),
                    );
                }
                return Ok(json!(servers));
            }
            Versions { engine } => return Ok(json!(download::versions(*engine)?)),
            Install { name }
            | Eula { name, .. }
            | Set { name, .. }
            | Allow { name, .. }
            | Disallow { name, .. }
            | Start { name }
            | Stop { name }
            | Restart { name }
            | Status { name: Some(name) }
            | Logs {
                name: Some(name), ..
            }
            | Term {
                name: Some(name), ..
            }
            | Tail { name, .. }
            | Lan { name, .. }
            | Files { name, .. }
            | Plugins { name }
            | PluginSearch { name, .. }
            | PluginInstall { name, .. }
            | PluginRemove { name, .. }
            | PluginDelete { name, .. }
            | Check { name }
            | Rename { name, .. }
            | Delete { name, .. }
            | Invite { name, .. }
            | Revoke { name, .. }
            | Backup { name }
            | Backups { name }
            | Verify { name, .. }
            | Restore { name, .. } => name,
            Logs { name: None, .. } | Term { name: None, .. } => {
                let servers = model::list(&root)?;
                let target = servers
                    .iter()
                    .find(|s| self.game.as_ref().is_some_and(|g| g.id == s.server_id))
                    .or_else(|| {
                        if servers.len() == 1 {
                            servers.first()
                        } else {
                            None
                        }
                    })
                    .context("Укажи имя мира из chillctl list")?;
                let mut selected = action.clone();
                if let Logs { name, .. } | Term { name, .. } = &mut selected {
                    *name = Some(target.name.clone())
                }
                return self.apply(&selected);
            }
        };
        let mut s = model::lookup(&root, name)?;
        match action {
            Files {
                server_id, params, ..
            } => {
                ensure!(
                    *server_id == s.server_id,
                    "Мир изменился. Открой сервер заново"
                );
                #[cfg(target_os = "linux")]
                {
                    let stopped = self.stopped(s.server_id).is_ok();
                    return self.transfers.handle(&root, &s, stopped, params);
                }
                #[cfg(not(target_os = "linux"))]
                {
                    let _ = params;
                    bail!("Для управления файлами нужна служба ChillServer на Linux")
                }
            }
            Plugins { .. } => return crate::plugins::list(&root, &s),
            PluginSearch {
                query,
                source,
                offset,
                ..
            } => return crate::plugins::search(&s, query, *source, *offset),
            Tail { cursor, lines, .. } => {
                let mut out = game::tail(&root, &s, cursor.as_deref(), *lines)?;
                out["state"] = self.status(&s)["state"].clone();
                return Ok(out);
            }
            Term { command, .. } => {
                let command = command.as_deref().context("Укажи команду Minecraft")?;
                self.game
                    .as_mut()
                    .filter(|g| g.id == s.server_id)
                    .context("Сервер остановлен")?
                    .command(command)?;
                return Ok(json!({"sent":true}));
            }
            Lan { ip, .. } => {
                let address = crate::network::lan(*ip)?;
                let old = s.clone();
                s.settings.network = model::Network::Lan;
                s.settings.lan_ip = *ip;
                let active = self.game.as_ref().is_some_and(|g| g.id == s.server_id);
                if active
                    && self.status(&s)["address"] == format!("{}:{}", address, s.settings.port)
                    && old.settings.network == model::Network::Lan
                {
                    return Ok(json!({"server":s,"process":self.status(&s),"lan_ip":address}));
                }
                if active {
                    self.shutdown()?;
                }
                if let Err(e) = (|| -> Result<()> {
                    s.save(&root)?;
                    if active {
                        self.game = Some(Game::spawn(&root, &s)?);
                    }
                    Ok(())
                })() {
                    old.save(&root)?;
                    if active {
                        self.game = Some(
                            Game::spawn(&root, &old)
                                .context("Настройки возвращены, повторный запуск не удался")?,
                        );
                    }
                    bail!("Не удалось открыть LAN, настройки возвращены: {e:#}")
                }
                return Ok(json!({"server":s,"process":self.status(&s),"lan_ip":address}));
            }
            Status { .. } => {
                return Ok(
                    json!({"server":s,"process":self.status(&s),"installation":download::installed(&root,&s)?,"path":s.data(&root),"memory":memory::read(),"lan_ip":crate::network::lan(s.settings.lan_ip).ok(),"cpu_available":crate::network::cpu_count(),"service_version":env!("CARGO_PKG_VERSION")}),
                )
            }
            Check { .. } => return Ok(game::preflight(&s)),
            Logs { lines, .. } => return Ok(json!(game::logs(&root, &s, *lines)?)),
            Start { .. } | Restart { .. } => {
                if let Some(g) = self.game.as_mut() {
                    ensure!(
                        g.id == s.server_id,
                        "На этом узле уже работает другой сервер"
                    );
                    if matches!(action, Start { .. }) {
                        return Ok(self.status(&s));
                    }
                    self.shutdown()?;
                }
                let before_start = game::preflight(&s);
                self.game = Some(Game::spawn(&root, &s)?);
                let mut status = self.status(&s);
                status["preflight"] = before_start;
                return Ok(status);
            }
            Stop { .. } | Revoke { .. } => {
                if matches!(action, Revoke { all: false, .. }) {
                    bail!("Укажи --all. Все гости отключатся, сервер сохранится и остановится")
                }
                if self.game.as_ref().is_some_and(|g| g.id == s.server_id) {
                    self.shutdown()?
                }
                if matches!(action, Revoke { .. }) {
                    game::revoke(&root, &s)?;
                }
                return Ok(self.status(&s));
            }
            Invite { rotate, .. } => {
                ensure!(s.settings.network == model::Network::Rooms,
                    "Выбери «Через комнаты» в настройках или выполни chillctl set {name} --network rooms");
                ensure!(!s.settings.whitelist_enabled || !s.settings.whitelist.is_empty(),
                    "Белый список пуст. В настройках доступа добавь игроков или выключи белый список.");
                return self
                    .game
                    .as_mut()
                    .filter(|g| g.id == s.server_id)
                    .context("Сервер остановлен")?
                    .invite(&root, &s, *rotate);
            }
            Backups { .. } => {
                let dir = s.dir(&root).join("backups");
                let mut rows = Vec::new();
                if dir.try_exists()? {
                    model::reject_symlink(&dir)?;
                    for e in fs::read_dir(dir)? {
                        let p = e?;
                        if !p.file_type()?.is_dir()
                            || Uuid::parse_str(&p.file_name().to_string_lossy()).is_err()
                        {
                            continue;
                        }
                        match model::json_file::<backup::Backup>(&p.path().join("backup.json")) {
                            Ok(b) if b.server.server_id==s.server_id && p.file_name()==std::ffi::OsStr::new(&b.backup_id.to_string()) => rows.push(backup_info(&b)),
                            _=>eprintln!("Пропущена повреждённая копия {}",p.path().display()),
                        }
                    }
                }
                rows.sort_by_key(|r| r["created_unix"].as_u64());
                return Ok(json!(rows));
            }
            Verify { backup_id, .. }
            | Restore {
                backup_id,
                confirm: false,
                ..
            } => {
                let b = backup::read(&root, &s, *backup_id, None)?;
                let mut v = backup_info(&b);
                if matches!(action, Restore { .. }) {
                    v["warning"]=json!("Изменения после снимка останутся в предыдущем каталоге. Для восстановления добавь --confirm")
                }
                return Ok(v);
            }
            _ => self.stopped(s.server_id)?,
        }
        match action {
            Delete {
                confirm, server_id, ..
            } => {
                ensure!(
                    *confirm,
                    "Для перемещения в корзину выполни chillctl delete {name} --confirm"
                );
                ensure!(
                    server_id.is_none_or(|id| id == s.server_id),
                    "Сервер с этим именем изменился. Обнови список и выбери его заново"
                );
                model::move_to_trash(&root, s.server_id, true)?;
                return Ok(json!({"name":s.name,"server_id":s.server_id}));
            }
            PluginInstall { project, trust, .. } => {
                return crate::plugins::install(&root, &s, project, *trust)
            }
            PluginRemove { project, .. } => return crate::plugins::remove(&root, &s, project),
            PluginDelete { project, .. } => return crate::plugins::delete(&root, &s, project),
            Install { .. } => {
                let i = download::install(&root, &s)?;
                let java = download::java(&root, i.java_major)?;
                return Ok(json!({"installation":i,"java":java}));
            }
            Eula { accept, .. } => {
                ensure!(
                    *accept,
                    "Прочитай {} и укажи --accept, если согласен",
                    model::EULA
                );
                s.eula_accepted = true
            }
            Rename { new_name, .. } => {
                validate_name(new_name)?;
                ensure!(
                    !model::list(&root)?
                        .iter()
                        .any(|e| e.name == *new_name && e.server_id != s.server_id),
                    "Имя уже занято"
                );
                s.name = new_name.clone()
            }
            Set { settings, .. } => {
                let before = s.clone();
                s.configure(settings)?;
                if s.settings.online_mode != before.settings.online_mode
                    && before.data(&root).join("world/level.dat").try_exists()?
                {
                    let snapshot = backup::create(&root, &before)
                        .context("Не удалось создать копию мира. Тип сервера не изменён")?;
                    s.save(&root)?;
                    return Ok(
                        json!({"server":s,"warnings":s.warnings(),"auto_backup":backup_info(&snapshot)}),
                    );
                }
            }
            Allow { player, .. } | Disallow { player, .. } => {
                model::validate_player(player)?;
                s.settings
                    .whitelist
                    .retain(|n| !n.eq_ignore_ascii_case(player));
                if matches!(action, Allow { .. }) {
                    s.settings.whitelist.push(player.clone())
                }
            }
            Backup { .. } => return Ok(backup_info(&backup::create(&root, &s)?)),
            Restore {
                backup_id,
                confirm: true,
                ..
            } => {
                let old = backup::restore(&root, &s, *backup_id)?;
                return Ok(json!({"restored":backup_id,"previous_dir":old}));
            }
            _ => unreachable!(),
        }
        s.save(&root)?;
        Ok(json!({"server":s,"warnings":s.warnings()}))
    }
}
fn backup_info(b: &backup::Backup) -> Value {
    json!({"backup_id":b.backup_id,"created_unix":b.created_unix,"archive_sha256":b.archive_sha256,"files":b.files.len()})
}
