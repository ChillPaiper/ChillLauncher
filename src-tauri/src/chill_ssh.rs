//! OpenSSH выполняет аутентификацию и сам проверяет known_hosts. При первом входе
//! он вызывает этот же бинарник как SSH_ASKPASS. Пароль передаётся по локальному
//! именованному каналу только на один запрос OpenSSH и никогда не входит в RPC.
use serde_json::Value;
use std::{
    env,
    io::{self, Read, Write},
    sync::{Arc, Mutex},
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;
use zeroize::Zeroizing;

const PATH: &str = "CHILL_SSH_CHANNEL";
const TOKEN: &str = "CHILL_SSH_TOKEN";
type Secret = Arc<Zeroizing<String>>;

#[derive(Default)]
struct Session {
    epoch: u64,
    deadline: Option<std::time::Instant>,
    timer: Option<tokio::task::JoinHandle<()>>,
    expired: bool,
    password: Option<(String, Secret)>,
}
static SESSION: Mutex<Session> = Mutex::new(Session {
    epoch: 0,
    deadline: None,
    timer: None,
    expired: false,
    password: None,
});

pub fn disconnect() {
    let mut state = SESSION.lock().unwrap();
    state.epoch = state.epoch.wrapping_add(1);
    state.password = None;
    state.expired = false;
    state.cancel_timer();
}

const GRACE: std::time::Duration = std::time::Duration::from_secs(180);
impl Session {
    fn cancel_timer(&mut self) {
        self.deadline = None;
        if let Some(task) = self.timer.take() {
            task.abort();
        }
    }
    fn expire(&mut self, now: std::time::Instant) -> bool {
        if self.deadline.is_some_and(|end| now >= end) {
            self.epoch = self.epoch.wrapping_add(1);
            self.password = None;
            self.deadline = None;
            self.expired = true;
            return true;
        }
        false
    }
}

// Expiry is enforced here too, even when WebView timers are suspended.
pub fn visibility(visible: bool) -> bool {
    let mut state = SESSION.lock().unwrap();
    let now = std::time::Instant::now();
    if state.expire(now) || state.expired {
        return false;
    }
    if visible {
        state.cancel_timer();
    } else if state.deadline.is_none() {
        let until = now + GRACE;
        state.deadline = Some(until);
        state.timer = Some(tokio::spawn(async move {
            tokio::time::sleep_until(tokio::time::Instant::from_std(until)).await;
            let mut session = SESSION.lock().unwrap();
            if session.deadline == Some(until) {
                session.expire(std::time::Instant::now());
            }
        }));
    }
    true
}

fn fingerprint(prompt: &str) -> Option<&str> {
    if !prompt.starts_with("The authenticity of host '")
        || !prompt.contains("Are you sure you want to continue connecting")
    {
        return None;
    }
    let (_, hash) = prompt.lines().nth(1)?.split_once(" key fingerprint is ")?;
    let hash = hash.strip_suffix('.')?;
    valid_fingerprint(hash).then_some(hash)
}
fn valid_fingerprint(hash: &str) -> bool {
    hash.strip_prefix("SHA256:").is_some_and(|s| {
        s.len() == 43
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'/'))
    })
}

/// Ранний выход до создания WebView. В окружении только адрес канала и одноразовый токен.
pub fn handle_askpass() {
    if let (Ok(path), Ok(token)) = (env::var(PATH), env::var(TOKEN)) {
        let prompt = env::args().nth(1).unwrap_or_default();
        if ask(&path, &token, &prompt).is_err() {
            std::process::exit(1);
        }
        std::process::exit(0);
    }
}
fn ask(path: &str, token: &str, prompt: &str) -> io::Result<()> {
    let denied = || io::Error::from(io::ErrorKind::PermissionDenied);
    let kind = if !prompt.contains(['\n', '\r']) && prompt.trim_end().ends_with("'s password:") {
        "password"
    } else {
        fingerprint(prompt).ok_or_else(denied)?
    };
    #[cfg(windows)]
    let mut channel = {
        use std::os::windows::fs::OpenOptionsExt;
        if !path.starts_with(r"\\.\pipe\cl-ask-") {
            return Err(denied());
        }
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .security_qos_flags(0) // SECURITY_ANONYMOUS
            .open(path)?
    };
    #[cfg(unix)]
    let mut channel = unix_client(path)?;
    writeln!(channel, "{token} {kind}")?;
    let mut len = [0; 2];
    channel.read_exact(&mut len)?;
    let n = u16::from_be_bytes(len) as usize;
    if !(1..=1024).contains(&n) {
        return Err(denied());
    }
    let mut response = Zeroizing::new(vec![0; n]);
    channel.read_exact(&mut response)?;
    channel.write_all(&[1])?;
    // Стандартный вывод этого служебного процесса — анонимный канал OpenSSH.
    let mut stdout = io::stdout().lock();
    stdout.write_all(&response)?;
    stdout.write_all(b"\n")?;
    stdout.flush()
}

#[cfg(unix)]
fn unix_client(path: &str) -> io::Result<std::os::unix::net::UnixStream> {
    let s = std::os::unix::net::UnixStream::connect(path)?;
    s.set_read_timeout(Some(std::time::Duration::from_secs(8)))?;
    Ok(s)
}

struct Broker {
    path: String,
    token: String,
    #[cfg(windows)]
    listener: tokio::net::windows::named_pipe::NamedPipeServer,
    #[cfg(unix)]
    listener: tokio::net::UnixListener,
}
impl Broker {
    fn new() -> io::Result<Self> {
        let id = Uuid::new_v4();
        #[cfg(windows)]
        let (path, listener) = {
            let path = format!(r"\\.\pipe\cl-ask-{id}");
            let listener = tokio::net::windows::named_pipe::ServerOptions::new()
                .first_pipe_instance(true)
                .reject_remote_clients(true)
                .create(&path)?;
            (path, listener)
        };
        #[cfg(unix)]
        let (path, listener) = {
            use std::os::unix::fs::DirBuilderExt;
            let dir = format!("/tmp/cl-ask-{id}");
            std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
            let path = format!("{dir}/sock");
            let listener = tokio::net::UnixListener::bind(&path).inspect_err(|_| {
                let _ = std::fs::remove_dir(&dir);
            })?;
            (path, listener)
        };
        Ok(Self {
            path,
            listener,
            token: Uuid::new_v4().simple().to_string(),
        })
    }

    async fn serve(
        &mut self,
        epoch: u64,
        password: Option<&str>,
        trust: Option<&str>,
        pending: &mut Option<String>,
    ) -> io::Result<()> {
        // Максимум два вызова SSH_ASKPASS: новый ключ хоста, затем один пароль.
        for first in [true, false] {
            #[cfg(windows)]
            let mut channel = {
                self.listener.connect().await?;
                &mut self.listener
            };
            #[cfg(unix)]
            let (mut channel, _) = self.listener.accept().await?;
            let mut bytes = vec![];
            tokio::io::BufReader::new(AsyncReadExt::take(&mut channel, 128))
                .read_until(b'\n', &mut bytes)
                .await?;
            let Some((token, kind)) = std::str::from_utf8(&bytes)
                .ok()
                .and_then(|line| line.trim_end().split_once(' '))
            else {
                return Ok(());
            };
            let same_token = token.len() == self.token.len()
                && token
                    .bytes()
                    .zip(self.token.bytes())
                    .fold(0u8, |acc, (a, b)| acc | (a ^ b))
                    == 0;
            if !same_token || SESSION.lock().unwrap().epoch != epoch {
                return Ok(());
            }
            let answer = if first && valid_fingerprint(kind) {
                if trust == Some(kind) {
                    kind
                } else {
                    *pending = Some(kind.to_owned());
                    "no"
                }
            } else if kind == "password" {
                password.unwrap_or_default()
            } else {
                ""
            };
            channel.write_u16(answer.len() as u16).await?;
            channel.write_all(answer.as_bytes()).await?;
            channel.read_u8().await?;
            if kind == "password" || pending.is_some() || password.is_none() {
                break;
            }
            // Сохраняем имя канала занятым, пока OpenSSH запускает второй ASKPASS.
            // У завершённого экземпляра Windows может остаться ожидающее чтение.
            #[cfg(windows)]
            {
                self.listener = tokio::net::windows::named_pipe::ServerOptions::new()
                    .reject_remote_clients(true)
                    .create(&self.path)?;
            }
        }
        Ok(())
    }
}
#[cfg(unix)]
impl Drop for Broker {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        if let Some(dir) = std::path::Path::new(&self.path).parent() {
            let _ = std::fs::remove_dir(dir);
        }
    }
}

pub async fn send(
    host: String,
    payload: Value,
    password: Option<String>,
    trust: Option<String>,
) -> Result<Value, String> {
    operate(host, payload, password, trust, None).await
}

struct Bundle {
    bytes: Vec<u8>,
    digest: &'static str,
    sudo: Zeroizing<String>,
}
pub async fn install(
    host: String,
    password: Option<String>,
    trust: Option<String>,
    bytes: Vec<u8>,
    digest: &'static str,
    sudo: Zeroizing<String>,
) -> Result<Value, String> {
    operate(
        host,
        Value::Null,
        password,
        trust,
        Some(Bundle {
            bytes,
            digest,
            sudo,
        }),
    )
    .await
}

async fn operate(
    host: String,
    payload: Value,
    password: Option<String>,
    trust: Option<String>,
    package: Option<Bundle>,
) -> Result<Value, String> {
    let password = password.map(Zeroizing::new).map(Arc::new);
    let login = package.is_some() || payload["request"]["action"] == "list";
    if !login && (password.is_some() || trust.is_some()) {
        return Err("Сначала выполни вход по SSH".into());
    }
    if password
        .as_ref()
        .is_some_and(|s| s.is_empty() || s.len() > 1024 || s.contains(['\0', '\n', '\r']))
    {
        return Err("Укажи пароль SSH без перевода строки".into());
    }
    if trust.as_deref().is_some_and(|s| !valid_fingerprint(s)) {
        return Err("Неверный формат отпечатка SSH".into());
    }
    let (epoch, secret) = {
        let mut state = SESSION.lock().unwrap();
        if state.expire(std::time::Instant::now()) || state.expired {
            return Err("Сеанс завершён. Войди снова.".into());
        }
        if password.is_some() || state.password.as_ref().is_some_and(|(h, _)| h != &host) {
            state.password = None;
            state.epoch = state.epoch.wrapping_add(1);
        }
        (
            state.epoch,
            password.or_else(|| state.password.as_ref().map(|(_, s)| s.clone())),
        )
    };
    let mut broker = Broker::new().map_err(|_| "Не удалось открыть локальный канал SSH")?;
    let helper = env::current_exe().map_err(|_| "Не найден путь к лаунчеру")?;
    let token = broker.token.clone();
    let path = broker.path.clone();
    let by_password = secret.is_some();
    let destination = host.clone();
    let mut rpc = tokio::task::spawn_blocking(move || {
        let configure = |cmd: &mut std::process::Command| {
            // Win32 OpenSSH 9.5 не запускает SSH_ASKPASS по абсолютному пути с
            // кириллицей. Передаём каталог через CreateProcessW, имя — с явным .\.
            #[cfg(windows)]
            let helper = if !helper.as_os_str().is_ascii() {
                cmd.current_dir(helper.parent().unwrap());
                std::path::Path::new(".").join(helper.file_name().unwrap())
            } else {
                helper
            };
            cmd.env(PATH, path)
                .env(TOKEN, token)
                .env("SSH_ASKPASS", helper)
                .env("SSH_ASKPASS_REQUIRE", "force")
                .env("DISPLAY", ":0")
                .args([
                    "-oBatchMode=no",
                    "-oNumberOfPasswordPrompts=1",
                    "-oControlPath=none",
                    "-oFingerprintHash=sha256",
                    "-oVerifyHostKeyDNS=no",
                    "-oUpdateHostKeys=no",
                    "-oKbdInteractiveAuthentication=no",
                    "-oForwardX11=no",
                ])
                .arg(if login {
                    "-oStrictHostKeyChecking=ask"
                } else {
                    "-oStrictHostKeyChecking=yes"
                });
            if by_password {
                // Не передаём пароль промежуточному хосту из правила ProxyJump.
                cmd.args([
                    "-oProxyCommand=none",
                    "-oPreferredAuthentications=password",
                    "-oPasswordAuthentication=yes",
                    "-oPubkeyAuthentication=no",
                ]);
            } else {
                cmd.args([
                    "-oPreferredAuthentications=publickey",
                    "-oPasswordAuthentication=no",
                ]);
            }
        };
        match package {
            Some(data) => chill_core::ssh::install_with(
                &destination,
                &data.bytes,
                data.digest,
                &data.sudo,
                configure,
            ),
            None => chill_core::ssh::send_with(&destination, &payload, configure),
        }
        .map_err(|e| e.to_string())
    });
    let mut pending = None;
    let result = tokio::select! {
        result = &mut rpc => result,
        _ = tokio::time::timeout(std::time::Duration::from_secs(30),
            broker.serve(epoch, secret.as_ref().map(|p|p.as_str()), trust.as_deref(), &mut pending)) => {
            drop(broker);
            rpc.await
        }
    };
    let mut state = SESSION.lock().unwrap();
    if state.epoch != epoch {
        return Err("Подключение отменено".into());
    }
    if let Some(fingerprint) = pending {
        return Err(if trust.is_some() {
            "Отпечаток SSH не совпал. Соединение заблокировано.".into()
        } else {
            format!("SSH_TRUST {fingerprint}")
        });
    }
    let reply = result.map_err(|_| "Ошибка SSH")??;
    if login && reply["ok"] == true {
        state.password = secret.map(|s| (host, s));
    }
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn session_expires_at_three_minutes() {
        let now = std::time::Instant::now();
        let mut session = Session {
            epoch: 5,
            timer: None,
            expired: false,
            deadline: Some(now + GRACE),
            password: Some((
                "test".into(),
                Arc::new(Zeroizing::new("example".to_string())),
            )),
        };
        assert!(!session.expire(now + std::time::Duration::from_secs(179)));
        assert!(session.password.is_some());
        assert!(session.expire(now + std::time::Duration::from_secs(180)));
        assert!(session.password.is_none());
        assert_eq!(session.epoch, 6);
        assert!(!session.expire(now + GRACE));
    }
    #[test]
    fn only_a_real_host_prompt_returns_a_fingerprint() {
        let hash = "SHA256:KjExDMjlnvNMrAWHc2NsHiF88sxUhlBZd6JbJHvY97g";
        let p = format!("The authenticity of host 'demo' can't be established.\nED25519 key fingerprint is {hash}.\nAre you sure you want to continue connecting (yes/no/[fingerprint])? ");
        assert_eq!(fingerprint(&p), Some(hash));
        assert_eq!(fingerprint("Password:"), None);
        assert_eq!(fingerprint(&p.replace("SHA256", "MD5")), None);
        assert_eq!(fingerprint(&p.replace("SHA256:", "SHA256:X")), None);
    }
}
