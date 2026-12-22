use anyhow::{bail, ensure, Context, Result};
use chillserver::control::{Action, Control, Reply, Request};
use clap::{CommandFactory, Parser, Subcommand};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use uuid::Uuid;
mod display;
#[cfg(unix)]
mod service;
mod wizard;

#[derive(Parser)]
#[command(
    name = "chillctl",
    version,
    about = "ChillServer • управление мирами Minecraft Java",
    after_help = "Мастер создания → chillctl create test1 --interactive\nВ одну строку → chillctl create test1 --engine paper --version 1.21.11 --heap 1536"
)]
struct Cli {
    /// Хранилище серверов, Java и копий
    #[arg(long, env = "CHILLSERVER_HOME", global = true)]
    home: Option<PathBuf>,
    /// Путь к Unix-сокету systemd
    #[arg(long, env = "CHILLSERVER_SOCKET", global = true)]
    socket: Option<PathBuf>,
    /// Имя доверенного профиля OpenSSH
    #[arg(long, global = true)]
    ssh: Option<String>,
    /// Ответ API с protocol и operation_id
    #[arg(long, global = true)]
    json: bool,
    /// Повторить запрос после обрыва с тем же UUID
    #[arg(long, global = true)]
    operation_id: Option<Uuid>,
    #[command(subcommand)]
    cmd: Option<Mode>,
}
#[derive(Subcommand)]
enum Mode {
    #[command(flatten)]
    Core(Action),
    /// Включить ChillServer и комнаты на Debian, при необходимости добавить оператора
    #[cfg(unix)]
    Setup {
        #[arg(long)]
        operator: Option<String>,
        #[arg(long, hide = true)]
        rooms: bool,
    },
    /// Управление службой Debian и её автозапуском
    #[cfg(unix)]
    Service {
        #[arg(default_value="status",value_parser=["start","stop","restart","enable","disable","status"])]
        action: String,
        #[arg(long)]
        rooms: bool,
    },
    /// Принять один JSON-запрос из stdin, в том числе через ограниченный SSH
    Rpc,
    /// Локальная служба без HTTP и открытых управляющих портов
    #[cfg(unix)]
    Daemon {
        #[arg(long, hide = true)]
        auto: bool,
    },
    /// Запуск в текущем терминале. Введи stop для сохранения мира.
    Run { name: String },
}

fn user_home() -> Result<PathBuf> {
    if cfg!(windows) {
        return Ok(
            PathBuf::from(std::env::var_os("LOCALAPPDATA").context("Задай --home")?)
                .join("ChillServer"),
        );
    }
    if let Some(s) = std::env::var_os("XDG_DATA_HOME") {
        return Ok(PathBuf::from(s).join("chillserver"));
    }
    Ok(
        PathBuf::from(std::env::var_os("HOME").context("Задай --home")?)
            .join(".local/share/chillserver"),
    )
}
fn read_line(reader: impl BufRead, limit: usize) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    reader.take(limit as u64 + 1).read_until(b'\n', &mut buf)?;
    ensure!(
        !buf.is_empty() && buf.len() <= limit,
        "Некорректная длина запроса или ответа"
    );
    Ok(buf)
}
fn read_request(reader: impl BufRead) -> Result<Request> {
    let buf = read_line(reader, chill_core::ssh::FILE_FRAME)?;
    let req: Request = serde_json::from_slice(&buf)?;
    ensure!(
        buf.len() <= chill_core::ssh::REQUEST_LIMIT || matches!(req.request, Action::Files { .. }),
        "Слишком большой запрос управления"
    );
    Ok(req)
}
fn send(w: &mut impl Write, v: &impl serde::Serialize) -> Result<()> {
    serde_json::to_writer(&mut *w, v)?;
    w.write_all(b"\n")?;
    w.flush()?;
    Ok(())
}
#[cfg(unix)]
mod unix {
    use super::*;
    use std::{
        fs,
        io::BufReader,
        os::unix::{
            fs::{FileTypeExt, PermissionsExt},
            net::{UnixListener, UnixStream},
        },
        thread,
        time::{Duration, Instant},
    };
    struct SocketGuard(PathBuf);
    impl Drop for SocketGuard {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }
    pub fn daemon(root: &Path, socket: &Path, auto: bool) -> Result<()> {
        let mut state = Control::open(root)?;
        if let Ok(meta) = fs::symlink_metadata(socket) {
            ensure!(meta.file_type().is_socket(), "Путь уже занят другим файлом");
            match UnixStream::connect(socket) {
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                    fs::remove_file(socket)?
                }
                _ => bail!("Сокет занят или недоступен"),
            }
        }
        let listener = UnixListener::bind(socket)?;
        let _guard = SocketGuard(socket.to_owned());
        fs::set_permissions(
            socket,
            fs::Permissions::from_mode(if auto { 0o600 } else { 0o660 }),
        )?;
        listener.set_nonblocking(true)?;
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        for sig in [signal_hook::consts::SIGTERM, signal_hook::consts::SIGINT] {
            signal_hook::flag::register(sig, stop.clone())?;
        }
        // A client sending a partial frame or not reading a reply must never
        // hold the daemon's state lock or stop management of the running JVM.
        use std::sync::{Arc, mpsc};
        let (tx,rx) = mpsc::sync_channel::<(Request,mpsc::SyncSender<Reply>)>(12);
        let slots = Arc::new(());
        let mut last = Instant::now();
        while !stop.load(std::sync::atomic::Ordering::Acquire) {
            state.reap()?;
            if state.game.is_some() || Arc::strong_count(&slots)>1 {
                last = Instant::now();
            }
            if auto && last.elapsed() > Duration::from_secs(60) { break; }
            match listener.accept() {
                Ok((stream,_)) if Arc::strong_count(&slots)<=12 => {
                    let slot=slots.clone();
                    let sender=tx.clone();
                    if let Err(e) = thread::Builder::new().name("control-io".into()).spawn(move || {
                        let _slot=slot;
                        let _=exchange(stream,sender);
                    }) { eprintln!("Не удалось открыть сессию управления: {e}"); }
                }
                Ok(_) => (), // saturated, close this connection without buffering
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted) => (),
                Err(e)=>return Err(e.into()),
            }
            // Serialize mutations and idempotency records, but keep socket I/O off
            // this thread. Child wait and LAN announcements run independently.
            if let Ok((r,reply))=rx.recv_timeout(Duration::from_millis(40)) {
                let _ = reply.send(state.handle(&r));
                last=Instant::now();
            }
        }
        state.shutdown()
    }
    fn exchange(mut stream:UnixStream, sender:std::sync::mpsc::SyncSender<(Request,std::sync::mpsc::SyncSender<Reply>)>) -> Result<()> {
        let until=Instant::now()+Duration::from_secs(5);
        let mut input=Vec::new();
        let mut buf=[0u8;16384];
        while input.len() <= chill_core::ssh::FILE_FRAME {
            let time=until.checked_duration_since(Instant::now()).context("Время чтения истекло")?;
            stream.set_read_timeout(Some(time))?;
            let max=(chill_core::ssh::FILE_FRAME+1-input.len()).min(buf.len());
            let n=std::io::Read::read(&mut stream,&mut buf[..max])?;
            if n==0 {break}
            input.extend_from_slice(&buf[..n]);
            if buf[..n].contains(&b'\n') {break}
        }
        let answer=match read_request(input.as_slice()){
            Err(e)=>Reply::from_result(Uuid::nil(),Err(e)),
            Ok(r)=>{
                let (reply,rx)=std::sync::mpsc::sync_channel(1);
                sender.try_send((r,reply)).map_err(|_|anyhow::anyhow!("Служба занята"))?;
                rx.recv_timeout(Duration::from_secs(1800))?
            }
        };
        stream.set_write_timeout(Some(Duration::from_secs(5)))?;
        let mut output=std::io::BufWriter::new(&mut stream);
        send(&mut output,&answer)
    }
    fn talk(mut s: UnixStream, r: &Request) -> Result<Reply> {
        s.set_read_timeout(Some(Duration::from_secs(1800)))?;
        send(&mut s, r)?;
        let limit = if matches!(r.request, Action::Files { .. }) {
            chill_core::ssh::FILE_FRAME
        } else {
            chill_core::ssh::REPLY_LIMIT
        };
        let answer: Reply = serde_json::from_slice(&read_line(BufReader::new(s), limit)?)?;
        ensure!(
            answer.operation_id == r.operation_id && answer.protocol == 1,
            "Некорректный ответ службы"
        );
        Ok(answer)
    }
    pub fn dispatch(root: &Path, socket: &Path, required: bool, r: &Request) -> Result<Reply> {
        // Keep the shared lock until the daemon replies, including RPC over SSH.
        // A package upgrade takes the exclusive lock and only restarts an idle
        // daemon. On a fresh host the file may not exist until the first upgrade.
        let _upgrade_guard = if socket == Path::new(service::SOCKET)
            && matches!(r.request, Action::Start { .. } | Action::Restart { .. })
        {
            match fs::File::open("/run/chillserver-upgrade.lock") {
                Ok(file) => {
                    file.try_lock_shared().context(
                        "ChillServer обновляется. Повтори запуск через несколько секунд",
                    )?;
                    Some(file)
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(e.into()),
            }
        } else {
            None
        };
        if let Ok(s) = UnixStream::connect(socket) {
            return talk(s, r);
        }
        ensure!(
            !required,
            "Нет связи с {}. Проверь chillctl service status и права группы chill-admin",
            socket.display()
        );
        if !matches!(r.request, Action::Start { .. } | Action::Restart { .. }) {
            return Ok(Control::open(root)?.handle(r));
        }
        use std::{
            os::unix::process::CommandExt,
            process::{Command, Stdio},
        };
        fs::create_dir_all(root)?;
        let mut cmd = Command::new(std::env::current_exe()?);
        cmd.arg("--home")
            .arg(root)
            .args(["daemon", "--auto"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // SAFETY: создаётся отдельный сеанс для переживания выхода из SSH, без shell.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut daemon = cmd.spawn()?;
        for _ in 0..100 {
            if let Ok(s) = UnixStream::connect(socket) {
                return talk(s, r);
            }
            if daemon.try_wait()?.is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        bail!("Не удалось поднять службу. Запусти chillctl daemon для диагностики.")
    }
}
fn foreground(root: &Path, name: String) -> Result<bool> {
    let mut state = Control::open(root)?;
    let result = state.handle(&Request {
        protocol: 1,
        operation_id: Uuid::new_v4(),
        request: Action::Start { name: name.clone() },
    });
    if !result.ok {
        bail!("{}", result.error.unwrap_or_default())
    }
    display::process(&name, &result.result.unwrap());
    eprintln!("Для сохранения и остановки введи stop.");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if line.trim() == "stop" {
                break;
            }
        }
        let _ = tx.send(());
    });
    let mut reported = false;
    loop {
        if rx
            .recv_timeout(std::time::Duration::from_millis(250))
            .is_ok()
        {
            state.shutdown()?;
            return Ok(true);
        }
        state.reap()?;
        let Some(g) = state.game.as_mut() else {
            bail!("Java завершилась. Запроси chillctl logs {name}")
        };
        if !reported && g.ready() {
            eprintln!(
                "Готово · ready · {}",
                g.status()["address"].as_str().unwrap_or_default()
            );
            reported = true
        }
    }
}
fn run() -> Result<bool> {
    #[cfg(unix)]
    unsafe {
        libc::umask(0o077);
    }
    let cli = Cli::parse();
    let Some(mode) = cli.cmd else {
        Cli::command().print_help()?;
        return Ok(true);
    };
    #[cfg(unix)]
    let managed = cli.home.is_none()
        && matches!(mode, Mode::Core(_) | Mode::Rpc)
        && (Path::new(service::SOCKET).exists()
            || (cli.socket.is_none()
                && Path::new("/usr/lib/systemd/system/chillserver.service").exists()));
    #[cfg(unix)]
    let required = managed || cli.socket.is_some();
    // RPC clients talk only to the selected socket or SSH. They have no local
    // data directory and can run from a systemd unit without HOME.
    #[cfg(unix)]
    if matches!(mode, Mode::Setup { .. } | Mode::Service { .. }) {
        ensure!(cli.ssh.is_none() && cli.socket.as_deref().is_none_or(|s|s==Path::new(service::SOCKET)) && cli.home.is_none() && !cli.json,"Команда выполняется только локально для системной службы. Убери --home, --socket, --ssh, --json и переменные CHILLSERVER_HOME/CHILLSERVER_SOCKET");
        return match mode {
            Mode::Setup { operator, rooms } => service::setup(operator.as_deref(), rooms),
            Mode::Service { action, rooms } => service::service(&action, rooms),
            _ => unreachable!(),
        };
    }
    let root = match cli.home {
        Some(p) => p,
        None if cli.ssh.is_some() => PathBuf::new(),
        #[cfg(unix)]
        None if required && matches!(mode, Mode::Core(_) | Mode::Rpc) => PathBuf::new(),
        None => user_home()?,
    };
    #[cfg(unix)]
    let socket = cli.socket.unwrap_or_else(|| {
        if managed {
            "/run/chillserver/control.sock".into()
        } else {
            root.join("control.sock")
        }
    });
    #[cfg(windows)]
    {
        ensure!(
            cli.socket.is_none(),
            "Локальный фоновый процесс Windows запланирован отдельно"
        );
    }
    if cli.ssh.is_some() && !matches!(mode, Mode::Core(_)) {
        bail!("По SSH передаются только команды управления")
    }
    let rpc = matches!(mode, Mode::Rpc);
    let mut req = match mode {
        #[cfg(unix)]
        Mode::Setup { .. } | Mode::Service { .. } => unreachable!(),
        #[cfg(unix)]
        Mode::Daemon { auto } => {
            unix::daemon(&root, &socket, auto)?;
            return Ok(true);
        }
        Mode::Run { name } => {
            ensure!(!cli.json, "Для интерактивного запуска убери --json");
            return foreground(&root, name);
        }
        Mode::Rpc => match read_request(std::io::stdin().lock()) {
            Ok(r) => r,
            Err(e) => {
                send(
                    &mut std::io::stdout().lock(),
                    &Reply::from_result(Uuid::nil(), Err(e)),
                )?;
                return Ok(false);
            }
        },
        Mode::Core(a) => Request {
            protocol: 1,
            operation_id: cli.operation_id.unwrap_or_else(Uuid::new_v4),
            request: a,
        },
    };
    if matches!(req.request, Action::Invite { .. }) && !rpc {
        eprintln!("{}", chillserver::game::IP_WARNING);
    }
    let interactive = matches!(
        &req.request,
        Action::Term { command: None, .. } | Action::Logs { alltime: true, .. }
    );
    let dispatch = |r: &Request| -> Result<Reply> {
        if let Some(alias) = &cli.ssh {
            return Ok(serde_json::from_value(chill_core::ssh::send(
                alias,
                &serde_json::to_value(r)?,
            )?)?);
        }
        #[cfg(unix)]
        {
            unix::dispatch(&root, &socket, required, r)
        }
        #[cfg(windows)]
        {
            Ok(Control::open(&root)?.handle(r))
        }
    };
    if !rpc
        && matches!(
            req.request,
            Action::Create {
                interactive: true,
                ..
            }
        )
    {
        ensure!(!cli.json, "Для мастера убери --json");
        let Some(next) = wizard::create(req, dispatch)? else {
            return Ok(true);
        };
        req = next;
    }
    if !rpc && !cli.json && std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        if let Action::Delete {
            name,
            confirm: false,
            server_id,
        } = &req.request
        {
            let Some(id) = wizard::confirm_delete(name, *server_id, dispatch)? else {
                return Ok(true);
            };
            req.request = Action::Delete {
                name: name.clone(),
                confirm: true,
                server_id: Some(id),
            };
        }
    }
    #[cfg(windows)]
    if cli.ssh.is_none() {
        if let Action::Start { name } | Action::Restart { name } = &req.request {
            ensure!(
                !rpc && !cli.json,
                "Фоновый запуск через RPC доступен на Debian"
            );
            return foreground(&root, name.clone());
        }
    }
    if !rpc && interactive {
        ensure!(
            !cli.json,
            "Для живой консоли убери --json. Для машинного чтения доступна команда tail"
        );
        return follow(&req.request, dispatch, cli.ssh.is_some());
    }
    #[cfg(unix)]
    if managed
        && cli.ssh.is_none()
        && !rpc
        && matches!(req.request, Action::Status { name: None })
        && !socket.exists()
    {
        let status = service::state();
        if cli.json {
            let reply = Reply::from_result(
                req.operation_id,
                Ok(serde_json::json!({"service":status,"running":false})),
            );
            send(&mut std::io::stdout().lock(), &reply)?
        } else if status == "active" {
            println!("ChillServer  ·  служба запущена, управляющий сокет недоступен.\nПроверь членство в группе chill-admin. Администратор может добавить пользователя командой sudo chillctl setup --operator ИМЯ. Затем войди по SSH заново.");
        } else {
            println!("ChillServer  ·  служба недоступна ({status})\nЗапуск → sudo chillctl setup\nДиагностика → chillctl service status");
        }
        return Ok(true);
    }
    if !rpc && matches!(req.request, Action::PluginInstall { .. }) {
        eprintln!("{}", chillserver::plugins::TRUST_WARNING)
    }
    let reply = match dispatch(&req) {
        Ok(reply) => reply,
        Err(e) if cli.json || rpc => Reply::from_result(req.operation_id, Err(e)),
        Err(e) => return Err(e),
    };
    if cli.json || rpc {
        send(&mut std::io::stdout().lock(), &reply)?
    } else if let Some(err) = reply.error {
        eprintln!("Ошибка: {err}")
    } else if let Some(value) = reply.result {
        #[cfg(unix)]
        if managed && cli.ssh.is_none() && matches!(req.request, Action::Status { name: None }) {
            println!("Служба     работает  ·  systemd")
        }
        display::show(&req.request, &value)
    }
    Ok(reply.ok)
}

fn follow(
    action: &Action,
    dispatch: impl Fn(&Request) -> Result<Reply>,
    remote: bool,
) -> Result<bool> {
    use std::{
        sync::mpsc::{self, RecvTimeoutError},
        time::Duration,
    };
    let fetch = |action| -> Result<serde_json::Value> {
        let r = dispatch(&Request {
            protocol: 1,
            operation_id: Uuid::new_v4(),
            request: action,
        })?;
        if let Some(error) = r.error {
            bail!("{error}")
        }
        r.result.context("Служба не вернула данные")
    };
    let (name, lines, interactive) = match action {
        Action::Logs { name, lines, .. } => (name, *lines, false),
        Action::Term { name, .. } => (name, 35, true),
        _ => unreachable!(),
    };
    let name = if let Some(n) = name {
        n.clone()
    } else {
        let list = fetch(Action::List)?;
        let rows = list.as_array().context("Нет списка")?;
        rows.iter()
            .find(|r| r["state"] != "stopped")
            .or_else(|| if rows.len() == 1 { rows.first() } else { None })
            .and_then(|r| r["name"].as_str())
            .context("Укажи имя мира из chillctl list")?
            .to_owned()
    };
    let (tx, rx) = mpsc::channel::<String>();
    if interactive {
        eprintln!("Консоль Minecraft · {name} · /exit для выхода без остановки мира. Примеры: list, say Привет, save-all");
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
    } else {
        drop(tx);
        eprintln!("Логи · {name} · Ctrl+C для выхода");
    }
    let mut cursor = None;
    let delay = Duration::from_millis(if remote { 1800 } else { 320 });
    loop {
        let q = Action::Tail {
            name: name.clone(),
            cursor,
            lines,
        };
        let answer = fetch(q.clone())?;
        display::show(&q, &answer);
        std::io::stdout().flush()?;
        cursor = Some(
            answer["cursor"]
                .as_str()
                .context("Обнови ChillServer на хосте")?
                .to_owned(),
        );
        if !interactive {
            std::thread::sleep(delay);
            continue;
        }
        if answer["state"] == "stopped" {
            bail!("Мир остановлен. Запусти chillctl start {name}")
        }
        match rx.recv_timeout(delay) {
            Ok(input) => {
                let line = input.trim();
                if matches!(line, "/exit" | "/detach" | ":q") {
                    return Ok(true);
                }
                if !line.is_empty() {
                    fetch(Action::Term {
                        name: Some(name.clone()),
                        command: Some(line.to_owned()),
                    })?;
                    if line.trim_start_matches('/').eq_ignore_ascii_case("stop") {
                        return Ok(true);
                    }
                    std::thread::sleep(Duration::from_millis(100))
                }
            }
            Err(RecvTimeoutError::Disconnected) => return Ok(true),
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}
fn main() -> std::process::ExitCode {
    match run() {
        Ok(true) => std::process::ExitCode::SUCCESS,
        Ok(false) => std::process::ExitCode::FAILURE,
        Err(e) => {
            eprintln!("chillctl: {e:#}");
            std::process::ExitCode::FAILURE
        }
    }
}
