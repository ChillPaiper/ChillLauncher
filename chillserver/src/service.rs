//! Fixed local systemd operations. None of these commands are exposed via RPC.
use anyhow::{bail, ensure, Context, Result};
use std::path::Path;
use std::process::Command;
pub const SOCKET: &str = "/run/chillserver/control.sock";

fn system(args: &[&str]) -> Result<()> {
    let status = Command::new("/usr/bin/systemctl")
        .args(args)
        .status()
        .context("Нужен systemd")?;
    ensure!(
        status.success(),
        "Не удалось выполнить systemctl {}. Проверь права и журнал службы.",
        args.join(" ")
    );
    Ok(())
}
pub fn state() -> String {
    Command::new("/usr/bin/systemctl")
        .args(["is-active", "chillserver.service"])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".into())
}
pub fn service(action: &str, rooms: bool) -> Result<bool> {
    let unit = if rooms {
        "chillserver-tun.service"
    } else {
        "chillserver.service"
    };
    if action == "status" {
        return Ok(Command::new("/usr/bin/systemctl")
            .args(["--no-pager", "status", unit])
            .status()?
            .success());
    }
    ensure!(
        matches!(action, "start" | "stop" | "restart" | "enable" | "disable"),
        "Неизвестное действие"
    );
    system(&[action, unit])?;
    println!("{unit}  ·  {action}  ·  готово");
    Ok(true)
}
pub fn setup(operator: Option<&str>, rooms: bool) -> Result<bool> {
    ensure!(
        Path::new("/usr/lib/systemd/system/chillserver.service").is_file(),
        "Сначала установи пакет ChillServer для Debian"
    );
    // SAFETY: geteuid has no preconditions or side effects.
    ensure!(
        unsafe { libc::geteuid() } == 0,
        "Нужны права администратора. Запусти sudo chillctl setup"
    );
    if let Some(user) = operator {
        ensure!(
            !user.is_empty()
                && user.len() <= 64
                && !user.starts_with('-')
                && user
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-.".contains(&c)),
            "Укажи логин без пробелов"
        );
        if user != "root" {
            ensure!(
                Command::new("/usr/sbin/usermod")
                    .args(["-aG", "chill-admin", user])
                    .status()?
                    .success(),
                "Проверь имя пользователя"
            );
            println!("Доступ для {user} выдан. Открой новый сеанс после настройки.");
        }
    }
    system(&["daemon-reload"])?;
    let active = state() == "active";
    if active {
        let reply = super::unix::dispatch(
            Path::new(""),
            Path::new(SOCKET),
            true,
            &super::Request {
                protocol: 1,
                operation_id: uuid::Uuid::new_v4(),
                request: super::Action::List,
            },
        )?;
        let rows = reply
            .result
            .as_ref()
            .and_then(|v| v.as_array())
            .context("Невозможно проверить состояние миров")?;
        if let Some(s) = rows.iter().find(|s| s["state"] != "stopped") {
            bail!("Работает мир {}. Перед обновлением службы выполни chillctl stop {} и повтори setup",s["name"].as_str().unwrap_or("?"),s["name"].as_str().unwrap_or("?"))
        }
    }
    // On upgrade a running oneshot may still own the old 10.10.0.1 interface.
    // Recreate only after proving that no world is using it. A route conflict
    // or a host without TUN must not block other game connection modes.
    let tunnel = system(&["restart", "chillserver-tun.service"]);
    if active {
        system(&["restart", "chillserver.service"])?;
    }
    system(&["enable", "--now", "chillserver.service"])?;
    for _ in 0..60 {
        if Path::new(SOCKET).exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    ensure!(
        Path::new(SOCKET).exists(),
        "Не появился сокет. Проверь chillctl service status"
    );
    println!("ChillServer запущен. Проверка → chillctl status");
    println!("Каталог серверов → /var/lib/chillserver/servers/");
    println!("Файлы мира → /var/lib/chillserver/servers/<UUID>/data/ · точный путь в chillctl status ИМЯ");
    if let Err(e) = tunnel {
        if rooms {
            return Err(e);
        }
        eprintln!("Комнаты недоступны. Проверь chillctl service status --rooms");
    }
    Ok(true)
}
