//! OpenSSH для RPC и отдельной установки проверенного пакета Debian.
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};

// Only binary transfers and the editor may exceed the original RPC limits.
// One request carries at most one base64-encoded block, never the entire world.
pub const FILE_CHUNK: usize = 2 << 20;
pub const FILE_LIMIT: u64 = 64 << 20;
pub const FILE_FRAME: usize = 3 << 20;
pub const REQUEST_LIMIT: usize = 16384;
pub const REPLY_LIMIT: usize = 1 << 20;

fn token(alias: &str) -> bool {
    (1..=128).contains(&alias.len())
        && alias.as_bytes()[0].is_ascii_alphanumeric()
        && alias
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
}
fn destination(value: &str) -> Option<(&str, Option<u16>)> {
    let (host, port) = match value.split_once(':') {
        Some((host, port)) if port.bytes().all(|c| c.is_ascii_digit()) => {
            (host, Some(port.parse::<u16>().ok().filter(|v| *v != 0)?))
        }
        Some(_) => return None,
        None => (value, None),
    };
    let valid = match host.split_once('@') {
        Some((user, addr)) => token(user) && token(addr),
        None => token(host),
    };
    valid.then_some((host, port))
}
pub fn alias_ok(alias: &str) -> bool {
    destination(alias).is_some()
}

pub fn send(alias: &str, request: &Value) -> Result<Value> {
    send_with(alias, request, |cmd| {
        cmd.args(["-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=yes"]);
    })
}

fn command(alias: &str, configure: impl FnOnce(&mut Command)) -> Result<Command> {
    let (address, port) =
        destination(alias).context("Укажи профиль OpenSSH или логин@адрес:порт")?;
    #[cfg(windows)]
    let mut cmd = {
        let system = std::env::var_os("SystemRoot")
            .map(std::path::PathBuf::from)
            .context("Не найден системный каталог Windows")?
            .join("System32/OpenSSH/ssh.exe");
        Command::new(if system.is_file() {
            system
        } else {
            "ssh.exe".into()
        })
    };
    #[cfg(not(windows))]
    let mut cmd = Command::new("ssh");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    if let Some(port) = port {
        cmd.arg("-p").arg(port.to_string());
    }
    configure(&mut cmd);
    cmd.env("LC_ALL", "C").args([
        "-T",
        "-o",
        "ClearAllForwardings=yes",
        "-o",
        "ForwardAgent=no",
        "-o",
        "ConnectTimeout=12",
        "-o",
        "ServerAliveInterval=20",
        "-o",
        "ServerAliveCountMax=3",
        "--",
        address,
    ]);
    Ok(cmd)
}
/// CL подключает свой SSH_ASKPASS. CLI всегда использует пакетный режим OpenSSH.
pub fn send_with(
    alias: &str,
    request: &Value,
    configure: impl FnOnce(&mut Command),
) -> Result<Value> {
    let payload = serde_json::to_vec(request)?;
    let files = request["request"]["action"] == "files";
    let max_request = if files { FILE_FRAME } else { REQUEST_LIMIT };
    let max_reply = if files { FILE_FRAME } else { REPLY_LIMIT };
    ensure!(
        payload.len() < max_request
            && request["protocol"] == 1
            && request["operation_id"].is_string(),
        "Неверный запрос управления"
    );
    let mut child = command(alias, configure)?
        .args(["chillctl", "rpc"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("Нужен клиент OpenSSH")?;
    // Удалённая сторона может печатать произвольный текст. Не отдаём его в UI,
    // ограничиваем память и читаем отдельно, чтобы заполненный stderr не блокировал SSH.
    let mut stderr = child.stderr.take().unwrap();
    let diagnostics = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stderr.by_ref().take(16384).read_to_end(&mut bytes);
        let _ = std::io::copy(&mut stderr, &mut std::io::sink());
        bytes
    });
    let result = (|| -> Result<Value> {
        let mut input = child.stdin.take().unwrap();
        input.write_all(&payload)?;
        input.write_all(b"\n")?;
        drop(input);
        let mut output = Vec::new();
        BufReader::new(child.stdout.take().unwrap())
            .take(max_reply as u64 + 1)
            .read_until(b'\n', &mut output)?;
        ensure!(
            output.len() <= max_reply && !output.is_empty(),
            "Нет ответа от ChillServer. Проверь на сервере команду chillctl status."
        );
        let response: Value = serde_json::from_slice(&output)?;
        ensure!(
            response["operation_id"] == request["operation_id"] && response["protocol"] == 1,
            "Неверный номер ответа"
        );
        Ok(response)
    })();
    if result.is_err() {
        let _ = child.kill();
    }
    let _ = child.wait();
    if let Ok(bytes) = diagnostics.join() {
        if result.is_err() {
            if let Some(reason) = explain(&String::from_utf8_lossy(&bytes)) {
                anyhow::bail!(reason);
            }
        }
    }
    result
}

fn explain(stderr: &str) -> Option<&'static str> {
    let text = stderr.to_ascii_lowercase();
    Some(
        if text.contains("host identification has changed") || text.contains("key has changed") {
            "Ключ SSH сервера изменился. Соединение заблокировано. Сверь отпечаток с владельцем сервера и проверь known_hosts."
        } else if text.contains("ssh_askpass:") {
            "OpenSSH не смог вызвать лаунчер. Верни имя ChillLauncher-CS.exe и проверь путь к нему."
        } else if text.contains("host key verification failed") {
            "Не удалось проверить ключ сервера. Проверь known_hosts и версию OpenSSH."
        } else if text.contains("connection refused") {
            "Сервер отклонил соединение. Проверь порт и службу SSH."
        } else if text.contains("timed out") || text.contains("no route to host") {
            "Сервер SSH недоступен. Проверь адрес, порт и соединение с сетью."
        } else if text.contains("could not resolve hostname") {
            "Не найден адрес сервера. Проверь имя хоста или профиль OpenSSH."
        } else if text.contains("chillctl") && text.contains("not found") {
            "SSH подключён. Нажми «Установить на хост» для установки ChillServer."
        } else if text.contains("permission denied (") {
            if text.contains("password") {
                "SSH отклонил вход. Проверь логин и пароль или выбери вход по ключу."
            } else {
                "Сервер не предложил вход по паролю. Проверь логин и SSH-ключ. Для root пароль часто запрещён."
            }
        } else if text.contains("permission denied") {
            "Нет доступа к ChillServer. Администратор может выдать доступ через установку в лаунчере."
        } else {
            return None;
        },
    )
}
#[test]
fn no_shell_in_profile() {
    assert!(alias_ok("debian-laptop_2"));
    assert_eq!(
        destination("alex@192.168.1.5:2200"),
        Some(("alex@192.168.1.5", Some(2200)))
    );
    assert!(alias_ok("user@host"));
    for s in [
        "-oProxyCommand=foo",
        "user@@host",
        "user@-host",
        "host:0",
        "host:65536",
        "user@ip:22 -L",
        "a\nb",
        "host;echo",
        "/file",
        "",
    ] {
        assert!(!alias_ok(s))
    }
}

/// Only the bundled Debian installer is supported. The remote shell command
/// contains no credentials, arbitrary paths or launcher-provided arguments.
pub fn install_with(
    alias: &str,
    package: &[u8],
    digest: &str,
    sudo_password: &str,
    configure: impl FnOnce(&mut Command),
) -> Result<Value> {
    use sha2::{Digest, Sha256};
    ensure!(
        package.starts_with(b"!<arch>\n")
            && package.len() <= 64 << 20
            && hex::encode(Sha256::digest(package)) == digest,
        "Пакет ChillServer не совпадает с этой сборкой лаунчера. Распакуй архив целиком."
    );
    ensure!(
        sudo_password.len() <= 1024 && !sudo_password.contains(['\n', '\r', '\0']),
        "Проверь пароль sudo"
    );
    let script = include_str!("install-debian.sh").replace("\r\n", "\n");
    let quoted = script.replace('\'', r"'\''");
    let mut child = command(alias, configure)?
        .arg(format!("/bin/sh -c '{quoted}' chillserver {digest}"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("Нужен клиент OpenSSH")?;
    let mut stderr = child.stderr.take().unwrap();
    let err = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stderr.by_ref().take(16384).read_to_end(&mut bytes);
        let _ = std::io::copy(&mut stderr, &mut std::io::sink());
        bytes
    });
    let mut stdout = child.stdout.take().unwrap();
    let out = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.by_ref().take(1024).read_to_end(&mut bytes);
        let _ = std::io::copy(&mut stdout, &mut std::io::sink());
        bytes
    });
    let write = (|| -> std::io::Result<()> {
        let mut input = child.stdin.take().unwrap();
        input.write_all(sudo_password.as_bytes())?;
        input.write_all(b"\n")?;
        input.write_all(package)
    })();
    let status = child.wait()?;
    let reply = out.join().unwrap_or_default();
    let diagnostics = err.join().unwrap_or_default();
    if status.success() && write.is_ok() && reply == b"CHILL_INSTALLED\n" {
        return Ok(serde_json::json!({"ok":true,"result":{"installed":true}}));
    }
    let error = match status.code() {
        Some(41) => "Для этой сборки нужен Debian x64 с systemd.",
        Some(42) => "Нужны права root или sudo. Проверь пароль администратора.",
        Some(43) => "Проверка пакета на сервере не прошла. Повтори загрузку.",
        Some(44) => "На хосте уже стоит более новая версия ChillServer.",
        Some(45) => "Останови запущенные миры перед обновлением ChillServer.",
        Some(46) => "Не удалось установить пакет. Проверь свободное место и доступность репозиториев Debian.",
        Some(47) => "Не удалось запустить службу ChillServer. Проверь журнал службы на хосте.",
        _ => explain(&String::from_utf8_lossy(&diagnostics)).unwrap_or("Не удалось подтвердить установку. Проверь соединение и подключись снова."),
    };
    anyhow::bail!(error)
}
