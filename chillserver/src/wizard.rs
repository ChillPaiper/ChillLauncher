//! Interactive prompts live in the CLI. The daemon only sees ordinary RPCs.
use crate::display;
use anyhow::{bail, ensure, Context, Result};
use chill_core::{validate_name, validate_version, Engine};
use chillserver::{
    control::{Action, Reply, Request},
    model::{validate_whitelist, Network, Server, EULA},
};
use serde_json::Value;
use std::{fmt::Display, io::Write, net::Ipv4Addr, str::FromStr};
use uuid::Uuid;

fn request(request: Action) -> Request {
    Request {
        protocol: 1,
        operation_id: Uuid::new_v4(),
        request,
    }
}

fn result(reply: Reply) -> Result<Value> {
    if let Some(error) = reply.error {
        bail!("{error}")
    }
    reply.result.context("Служба не вернула данные")
}

fn line(label: &str) -> Result<String> {
    print!("{label}  › ");
    std::io::stdout().flush()?;
    let mut answer = String::new();
    ensure!(
        std::io::stdin().read_line(&mut answer)? != 0,
        "Ввод завершён. Изменения не сохранены"
    );
    let answer = answer.trim();
    if answer == "/exit" {
        bail!("Отменено. Изменения не сохранены");
    }
    Ok(answer.to_owned())
}

fn ask<T>(label: &str, default: &str, parse: impl Fn(&str) -> Result<T>) -> Result<T> {
    let prompt = if default.is_empty() {
        label.to_owned()
    } else {
        format!("{label} [{default}]")
    };
    loop {
        let input = line(&prompt)?;
        match parse(if input.is_empty() { default } else { &input }) {
            Ok(answer) => return Ok(answer),
            Err(error) => println!("  {error}"),
        }
    }
}

fn number<T: Copy + Display + FromStr + Ord>(label: &str, default: T, min: T, max: T) -> Result<T> {
    ask(label, &default.to_string(), |v| {
        v.parse()
            .ok()
            .filter(|n| (min..=max).contains(n))
            .with_context(|| format!("Введи целое число от {min} до {max}"))
    })
}

fn yes(label: &str, default: bool) -> Result<bool> {
    ask(
        label,
        if default { "да" } else { "нет" },
        |v| match v.to_lowercase().as_str() {
            "да" | "д" | "yes" | "y" => Ok(true),
            "нет" | "н" | "no" | "n" => Ok(false),
            _ => bail!("Напиши да или нет"),
        },
    )
}

fn heap_mib(input: &str) -> Result<u32> {
    let text = input.to_ascii_lowercase();
    let (n, factor) = match text.strip_suffix('g') {
        Some(n) => (n, 1024),
        None => (text.strip_suffix('m').unwrap_or(&text), 1),
    };
    n.parse::<u32>()
        .ok()
        .and_then(|n| n.checked_mul(factor))
        .filter(|n| (1024..=262144).contains(n))
        .context("От 1024 до 262144 МиБ. Примеры 1536, 2048, 2G")
}

fn players(input: &str) -> Result<Vec<String>> {
    if input == "-" {
        return Ok(Vec::new());
    }
    let names = input
        .split([',', ' '])
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect::<Vec<_>>();
    ensure!(
        !names.is_empty(),
        "Введи хотя бы один ник или - для пустого списка"
    );
    validate_whitelist(&names)?;
    Ok(names)
}

/// On success, the optional final action is dispatched by main so Windows
/// still runs the foreground process and Debian keeps its systemd daemon.
pub fn create(
    mut req: Request,
    dispatch: impl Fn(&Request) -> Result<Reply>,
) -> Result<Option<Request>> {
    let Action::Create {
        name,
        engine,
        version,
        settings: c,
        ..
    } = &mut req.request
    else {
        unreachable!()
    };
    validate_name(name)?;
    let name = name.clone();
    let host = result(dispatch(&request(Action::Status { name: None }))?)?;
    let servers = host["servers"]
        .as_array()
        .context("Нет списка миров. Проверь chillctl status")?;
    ensure!(
        !servers.iter().any(|s| s["name"] == name),
        "Имя {name} занято. Проверь chillctl status {name}"
    );
    println!(
        "Создание сервера {name}  ·  Enter оставляет значение в скобках, /exit отменяет создание"
    );
    display::memory(&host["memory"], &host["cpu_available"]);

    println!("\n1  ·  Minecraft Java\n1 Paper и 2 Purpur поддерживают плагины. 3 Vanilla — оригинальное ядро Mojang.");
    *engine = ask("Ядро", engine.name(), |v| {
        match v.to_ascii_lowercase().as_str() {
            "1" => Ok(Engine::Paper),
            "2" => Ok(Engine::Purpur),
            "3" => Ok(Engine::Vanilla),
            other => other.parse(),
        }
    })?;
    *version = ask("Версия Minecraft", version, |v| {
        validate_version(v)?;
        Ok(v.to_owned())
    })?;

    println!("\n2  ·  Нагрузка\nОставь запас для Java и системы. Для 1–2 игроков начни с небольших расстояний.");
    let max_cpu = host["cpu_available"]
        .as_u64()
        .unwrap_or(1)
        .clamp(1, u16::MAX as u64) as u16;
    c.cpu = Some(number(
        &format!("Логические CPU, от 1 до {max_cpu}, 0 — все"),
        c.cpu.unwrap_or(0),
        0,
        max_cpu,
    )?);
    let heap = ask(
        "Память Java в МиБ, можно ввести 2G",
        &c.heap.unwrap_or_else(|| engine.heap()).to_string(),
        heap_mib,
    )?;
    c.heap = Some(heap);
    let memory = &host["memory"];
    let available = [
        memory["available_mib"].as_u64(),
        memory["cgroup_headroom_mib"].as_u64(),
    ]
    .into_iter()
    .flatten()
    .min();
    if available.is_some_and(|m| m < heap as u64 + 512) {
        println!("! Доступной памяти может не хватить. Сверх выбранного объёма Java понадобится ещё около 512 МиБ.");
    }
    c.max_players = Some(number(
        "Максимум игроков",
        c.max_players.unwrap_or(2),
        1,
        255,
    )?);
    c.view_distance = Some(number(
        "Дальность обзора в чанках",
        c.view_distance.unwrap_or(6),
        2,
        32,
    )?);
    c.simulation_distance = Some(number(
        "Дальность симуляции в чанках",
        c.simulation_distance.unwrap_or(4),
        3,
        32,
    )?);

    println!("\n3  ·  Подключение\n1 Через комнаты — друзья входят по коду в ChillLauncher\n2 Публичный адрес — игроки вводят IP или домен в Minecraft");
    let net = c.network.unwrap_or_else(|| {
        if c.lan_ip.is_some() {
            Network::Lan
        } else if host["rooms_supported"] == false {
            Network::Local
        } else {
            Network::Rooms
        }
    });
    let net = ask(
        "Способ подключения",
        match net {
            Network::Local => "local",
            Network::Lan => "lan",
            Network::Rooms => "1",
            Network::Public => "2",
        },
        |v| match v.to_lowercase().as_str() {
            "local" => Ok(Network::Local),
            "lan" => Ok(Network::Lan),
            "1" | "rooms" | "tickets" | "через комнаты" => {
                ensure!(
                    host["rooms_supported"] != false,
                    "Для комнат создай сервер на Debian"
                );
                Ok(Network::Rooms)
            }
            "2" | "public" | "публичный адрес" => Ok(Network::Public),
            _ => bail!("Выбери 1 или 2"),
        },
    )?;
    c.network = Some(net);
    let friends = net == Network::Rooms;
    if friends
        && c.max_players
            .is_some_and(|n| n > chillserver::model::ROOM_CAPACITY)
    {
        let max = chillserver::model::ROOM_CAPACITY;
        c.max_players = Some(number(
            &format!("В комнате до {max} игроков. Сколько мест оставить?"),
            max,
            1,
            max,
        )?);
    }
    if net == Network::Lan {
        let default = c
            .lan_ip
            .map(|ip| ip.to_string())
            .unwrap_or_else(|| "авто".to_owned());
        c.lan_ip = ask(
            "Частный IPv4 хоста или авто",
            &default,
            |v| {
                if matches!(v, "авто" | "auto" | "0.0.0.0") {
                    return Ok(None);
                }
                let ip = v
                    .parse::<Ipv4Addr>()
                    .context("Введи адрес вида 192.168.1.20")?;
                ensure!(
                    chillserver::network::private(ip),
                    "Нужен частный IPv4 интерфейса LAN"
                );
                Ok(Some(ip))
            },
        )?;
    } else {
        c.lan_ip = None;
    }
    c.port = Some(ask(
        "Игровой порт",
        &c.port.unwrap_or(25565).to_string(),
        |v| {
            v.parse::<u16>()
                .ok()
                .filter(|port| *port >= 1024 && !matches!(*port, 3389 | 5985 | 5986))
                .context("Порт от 1024 до 65535, кроме 3389, 5985 и 5986")
        },
    )?);
    if net == Network::Public {
        println!(
            "Сервер будет слушать на всех IPv4-адресах. Проверь доступность игрового порта извне."
        );
    }
    println!("\n4  ·  Игроки\n1 Лицензия\n2 Пиратский");
    let online = ask(
        "Тип сервера",
        if c.online_mode.unwrap_or(true) {
            "1"
        } else {
            "2"
        },
        |v| match v.to_lowercase().as_str() {
            "1" | "лицензия" | "online" | "да" | "true" => Ok(true),
            "2" | "пиратский" | "offline" | "нет" | "false" => Ok(false),
            _ => bail!("Выбери 1 или 2"),
        },
    )?;
    c.online_mode = Some(online);
    let restricted = yes(
        "Ограничить вход белым списком?",
        c.whitelist_enabled.unwrap_or(true),
    )?;
    c.whitelist_enabled = Some(restricted);
    if restricted {
        c.whitelist = Some(ask(
            "Ники через запятую, например Alex,Steve. Знак - оставит вход закрытым",
            &c.whitelist.as_deref().unwrap_or_default().join(","),
            players,
        )?);
    }
    let preview = Server::new(name.clone(), *engine, version.clone(), c)?;
    println!("\n5  ·  Условия использования\nПрочитай Minecraft EULA  {EULA}");
    let accept = yes("Принимаешь условия Minecraft EULA?", false)?;

    println!(
        "\n{name}  ·  {} {}  ·  EULA {}",
        engine.name(),
        version,
        if accept { "да" } else { "нет" }
    );
    display::settings(&serde_json::to_value(&preview.settings)?);
    for warning in preview.warnings() {
        println!("! {warning}");
    }
    println!(
        "\n0 Отменить\n1 Сохранить настройки без загрузок\n2 Сохранить и установить ядро и Java"
    );
    if accept {
        println!("3 Сохранить, установить и запустить");
    }
    let choice = number("Твой выбор", 1, 0, if accept { 3 } else { 2 })?;
    if choice == 0 {
        println!("Создание отменено");
        return Ok(None);
    }
    result(dispatch(&req)?)?;
    println!("Сервер {name} создан.");
    if accept {
        result(dispatch(&request(Action::Eula {
            name: name.clone(),
            accept: true,
        }))?)?;
        println!("EULA принята.");
    } else {
        println!("Если согласен с EULA → chillctl eula {name} --accept");
    }
    if choice != 3 {
        println!("Запуск → chillctl start {name}");
    }
    match choice {
        2 => {
            println!("Подготавливаю ядро и Java…");
            Ok(Some(request(Action::Install { name })))
        }
        3 => {
            println!("Подготавливаю ядро и Java, затем запускаю сервер…");
            Ok(Some(request(Action::Start { name })))
        }
        _ => Ok(None),
    }
}

pub fn confirm_delete(
    name: &str,
    expected: Option<Uuid>,
    dispatch: impl Fn(&Request) -> Result<Reply>,
) -> Result<Option<Uuid>> {
    validate_name(name)?;
    let rows = result(dispatch(&request(Action::List))?)?;
    let server = rows
        .as_array()
        .and_then(|list| list.iter().find(|row| row["name"] == name))
        .with_context(|| format!("Сервер {name} не найден"))?;
    ensure!(
        server["state"] == "stopped",
        "Сначала останови сервер командой chillctl stop {name}"
    );
    let id: Uuid = serde_json::from_value(server["server_id"].clone())?;
    ensure!(
        expected.is_none_or(|value| value == id),
        "Изменился ID сервера. Проверь chillctl status {name}"
    );
    println!("Сервер {name}, его мир, плагины и копии попадут в корзину.");
    if line("Для подтверждения введи имя сервера, Enter для отмены")? == name
    {
        Ok(Some(id))
    } else {
        println!("Удаление отменено");
        Ok(None)
    }
}
