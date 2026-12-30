//! Text for a person. SSH and --json keep the versioned RPC representation.
use chillserver::control::Action;
use serde_json::Value;

fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.chars().filter(|c| !c.is_control()).collect(),
        Value::Number(n) => n.to_string(),
        Value::Bool(true) => "да".into(),
        Value::Bool(false) => "нет".into(),
        _ => "—".into(),
    }
}
fn values(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn state(v: &Value) -> &'static str {
    match v.as_str() {
        Some("starting") => "запускается",
        Some("ready") => "готов",
        Some("stopping") => "выключается",
        Some("stopped") => "остановлен",
        Some("connected") => "подключено",
        Some("reconnecting") => "переподключение",
        _ => "нет связи",
    }
}
fn network(v: &Value) -> &'static str {
    match v.as_str() {
        Some("local") => "этот компьютер",
        Some("lan") => "домашняя сеть",
        Some("rooms" | "tickets") => "через комнаты",
        Some("public") => "публичный адрес",
        _ => "—",
    }
}
fn list(v: &Value) {
    if values(v).is_empty() {
        println!("Пока нет миров. Создай первый командой chillctl create test1 --interactive");
        return;
    }
    for s in values(v) {
        let addr = if s["network"] == "public" {
            "  публичный адрес".to_owned()
        } else if s["address"].is_string() {
            format!("  {}", text(&s["address"]))
        } else {
            String::new()
        };
        println!(
            "  {}  ·  {} {}  ·  {} МиБ  ·  {}{}",
            text(&s["name"]),
            text(&s["engine"]),
            text(&s["version"]),
            text(&s["heap_mib"]),
            state(&s["state"]),
            addr
        );
        if s["address"].as_str().is_some_and(|s| s.starts_with("127.")) {
            println!(
                "    Только на этом ПК. Открыть в домашней сети → chillctl lan {}",
                text(&s["name"])
            );
        }
    }
}
pub(crate) fn memory(m: &Value, cpu: &Value) {
    let swap = if m["swap_total_mib"].as_u64().unwrap_or_default() > 0 {
        format!(
            "  ·  свободно swap {} из {} МиБ",
            text(&m["swap_free_mib"]),
            text(&m["swap_total_mib"])
        )
    } else {
        String::new()
    };
    println!(
        "Хост       {} CPU  ·  доступно {} МиБ ОЗУ{swap}",
        text(cpu),
        text(&m["available_mib"])
    );
    if m["cgroup_headroom_mib"].is_number() {
        println!(
            "Лимит      осталось {} МиБ в cgroup",
            text(&m["cgroup_headroom_mib"])
        );
    }
}
pub(crate) fn settings(v: &Value) {
    let cpu = if v["cpu"] == 0 {
        "авто".to_owned()
    } else {
        text(&v["cpu"])
    };
    println!(
        "Ресурсы    {} МиБ  ·  CPU {cpu}  ·  слотов {}",
        text(&v["heap_mib"]),
        text(&v["max_players"])
    );
    println!(
        "Чанки      обзор {}  ·  симуляция {}",
        text(&v["view_distance"]),
        text(&v["simulation_distance"])
    );
    println!(
        "Сеть       {}  ·  порт {}  ·  тип {}",
        network(&v["network"]),
        text(&v["port"]),
        if v["online_mode"] == true {
            "Лицензия"
        } else {
            "Пиратский"
        }
    );
    if v["network"] == "lan" && v["lan_ip"].is_string() {
        println!("Адрес LAN  {}", text(&v["lan_ip"]));
    }
    if v["whitelist_enabled"] == false {
        println!("Доступ     белый список выключен");
        return;
    }
    let players = values(&v["whitelist"])
        .iter()
        .map(text)
        .collect::<Vec<_>>()
        .join(", ");
    println!(
        "Доступ     {}",
        if players.is_empty() {
            "белый список пуст"
        } else {
            &players
        }
    );
}
pub fn warnings(v: &Value) {
    for w in values(&v["warnings"]) {
        println!("! {}", text(w))
    }
}
pub fn process(name: &str, p: &Value) {
    println!("{name}  ·  {}", state(&p["state"]));
    if let Some(addr) = p["address"].as_str() {
        if addr.starts_with("127.") {
            println!("На этом ПК {addr}\nДля входа с другого ПК → chillctl lan {name}")
        } else if p["room"].is_object() {
            let room = &p["room"];
            let coordinator = match room["state"].as_str() {
                Some("connected") => "координатор на связи",
                Some("connecting") => "связь с координатором устанавливается",
                _ => state(&room["state"]),
            };
            let peers = room["direct_peers"]
                .as_u64()
                .map(|n| format!("  ·  прямых соединений {n}"))
                .unwrap_or_default();
            println!("Комната    {coordinator}{peers}");
            match room["route"].as_str() {
                Some("private") => println!("! Координатор получил внутренний адрес. Вход из другой сети может не работать. Проверь VPN на сервере."),
                Some("missing") => println!("! Адрес не зарегистрирован. Проверь доступ к координатору по UDP на порту 3480."),
                Some("public") => println!("Маршрут    внешний адрес зарегистрирован"),
                Some("direct") => println!("Маршрут    внешний адрес зарегистрирован через домашнюю сеть"),
                _ => {}
            }
            if p["room"]["error"].is_string() {
                println!("! {}", text(&p["room"]["error"]))
            }
            println!("Код комнаты → chillctl invite {name}")
        } else if let Some(port) = addr.strip_prefix("0.0.0.0:") {
            println!("Minecraft  публичный IP или домен сервера, порт {port}")
        } else {
            println!("Minecraft  {addr}  ·  Сетевая игра → По адресу");
        }
    }
    if p["state"] == "starting" {
        println!("Ход запуска → chillctl logs {name} --alltime")
    }
    if p["last_exit"].is_string() {
        println!("Завершение {}", text(&p["last_exit"]))
    }
    if p["preflight"].is_object() {
        warnings(&p["preflight"])
    }
    warnings(p);
}
fn backup(v: &Value) {
    println!("{}  ·  файлов {}", text(&v["backup_id"]), text(&v["files"]))
}
fn plugin(v: &Value) {
    let flag = if v["enabled"] == false {
        "отключён"
    } else if v["managed"] == false {
        "вручную"
    } else {
        "включён"
    };
    println!(
        "{}  {}  ·  {}  ·  {}",
        text(&v["title"]),
        text(&v["version"]),
        flag,
        text(&v["file"])
    );
    if v["integrity"] == "changed" {
        println!("! Содержимое JAR изменилось")
    }
    if !values(&v["dependencies"]).is_empty() {
        println!(
            "  Зависимости  {}",
            values(&v["dependencies"])
                .iter()
                .map(text)
                .collect::<Vec<_>>()
                .join(", ")
        )
    }
}
pub fn show(action: &Action, v: &Value) {
    use Action::*;
    let s = &v["server"];
    let name = text(&s["name"]);
    match action {
        Status { name: None } => {
            println!(
                "ChillServer {}  ·  {}",
                text(&v["version"]),
                text(&v["root"])
            );
            memory(&v["memory"], &v["cpu_available"]);
            println!(
                "LAN        {}  ·  комнаты доступны {}",
                text(&v["lan_ip"]),
                text(&v["tun"])
            );
            list(&v["servers"]);
        }
        List => list(v),
        Files { .. } => unreachable!("file operations are RPC-only"),
        Delete { name, .. } => {
            println!("{name} в корзине. Мир, плагины и копии сохранены.");
            println!("Вернуть → chillctl undelete {}", text(&v["server_id"]));
        }
        Trash => {
            if values(v).is_empty() {
                println!("Корзина пуста");
            } else {
                for row in values(v) {
                    println!(
                        "{}  ·  {} {}  ·  {}",
                        text(&row["name"]),
                        text(&row["engine"]),
                        text(&row["version"]),
                        text(&row["server_id"])
                    );
                }
                println!("Вернуть → chillctl undelete UUID");
            }
        }
        Undelete { .. } => println!(
            "Сервер {} возвращён. Проверь chillctl status {}",
            text(&v["name"]),
            text(&v["name"])
        ),
        Status { name: Some(_) } | Lan { .. } => {
            process(&name, &v["process"]);
            println!(
                "Игра       {} {}  ·  EULA {}",
                text(&s["engine"]),
                text(&s["version"]),
                text(&s["eula_accepted"])
            );
            if v["installation"].is_object() {
                println!("Среда      Java {}", text(&v["installation"]["java_major"]))
            }
            settings(&s["settings"]);
            warnings(v);
            if v["memory"].is_object() {
                memory(&v["memory"], &v["cpu_available"])
            }
            if v["path"].is_string() {
                println!("Каталог    {}", text(&v["path"]))
            }
            if v["process"]["state"] == "stopped" {
                if s["eula_accepted"] == true {
                    println!("Запуск → chillctl start {name}");
                } else {
                    println!("Если согласен с EULA → chillctl eula {name} --accept");
                }
            }
        }
        Check { .. } => {
            memory(&v["available"], &v["cpu_available"]);
            settings(&v["settings"]);
            warnings(v)
        }
        Start { name } | Stop { name } | Restart { name } | Revoke { name, .. } => process(name, v),
        Create { .. }
        | Set { .. }
        | Allow { .. }
        | Disallow { .. }
        | Rename { .. }
        | Eula { .. } => {
            println!(
                "Сохранено  {name}  ·  {} {}",
                text(&s["engine"]),
                text(&s["version"])
            );
            settings(&s["settings"]);
            warnings(v);
            if v["auto_backup"].is_object() {
                print!("Перед сменой типа сохранена копия  ");
                backup(&v["auto_backup"]);
            }
            if matches!(action, Create { .. }) {
                println!(
                    "Прочитай {}. Если согласен → chillctl eula {name} --accept",
                    chillserver::model::EULA
                );
                println!("Установить и запустить → chillctl start {name}")
            }
            if matches!(action, Eula { .. }) {
                println!("EULA принята. Запуск → chillctl start {name}")
            }
        }
        Install { name } => {
            let i = &v["installation"];
            println!(
                "{name}  ·  установлено {} {}  ·  Java {}",
                text(&i["engine"]),
                text(&i["version"]),
                text(&i["java_major"])
            );
            println!("Проверить настройки → chillctl status {name}")
        }
        Versions { .. } => {
            for row in values(v).chunks(8) {
                println!("{}", row.iter().map(text).collect::<Vec<_>>().join("   "))
            }
        }
        Logs { .. } => {
            for line in values(v) {
                println!("{}", text(line))
            }
        }
        Tail { .. } => {
            for line in values(&v["lines"]) {
                println!("{}", text(line))
            }
        }
        Term { .. } => println!("Команда передана в консоль Minecraft."),
        Invite { name, .. } => {
            if v["code_omitted"] == true {
                println!("Код обновлён. Получить код → chillctl invite {name}");
                return;
            }
            println!(
                "Код комнаты    {}\nОтпечаток      {}\nДруг вводит код в ChillLauncher → Комнаты → Войти по коду.\nСменить код и отключить гостей → chillctl invite {name} --rotate",
                text(&v["code"]),
                text(&v["fingerprint"])
            )
        }
        Backup { .. } | Verify { .. } | Restore { confirm: false, .. } => {
            print!("Копия проверена  ");
            backup(v);
            if v["warning"].is_string() {
                println!("{}", text(&v["warning"]))
            }
        }
        Backups { .. } => {
            if values(v).is_empty() {
                println!("Копий пока нет")
            }
            for b in values(v) {
                backup(b)
            }
        }
        Restore { confirm: true, .. } => println!(
            "Мир восстановлен. Предыдущий каталог  {}",
            text(&v["previous_dir"])
        ),
        Plugins { .. } => {
            if values(v).is_empty() {
                println!("Плагины пока не установлены")
            }
            for p in values(v) {
                plugin(p)
            }
        }
        PluginSearch { name, offset, .. } => {
            if values(v).is_empty() {
                println!("Совместимые плагины не найдены");
                return;
            }
            for p in values(v) {
                println!(
                    "{}  ·  {}  ·  {}  ·  {} загрузок\n  {}\n  {}",
                    text(&p["project_id"]),
                    text(&p["title"]),
                    text(&p["author"]),
                    text(&p["downloads"]),
                    text(&p["description"]),
                    text(&p["url"])
                );
                if p["available"] == false {
                    println!("  Автор разрешает загрузку только через CurseForge")
                }
            }
            println!("Установка → chillctl plugin-install {name} ID --trust");
            if values(v).len() == 20 && *offset <= 9956 {
                println!(
                    "Следующая страница → добавь --offset {} к запросу",
                    offset + 20
                )
            }
        }
        PluginInstall { .. } | PluginRemove { .. } => {
            plugin(&v["plugin"]);
            warnings(v)
        }
        PluginDelete { .. } => {
            println!("Плагин удалён → {}", text(&v["file"]));
        }
    }
}
