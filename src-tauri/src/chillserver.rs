//! Узкий мост Tauri. Ни в SSH, ни в профиль игры не попадают параметры командной строки из приглашения.
use chill_core::profile::Signed;
use serde::Serialize;
use serde_json::{json, Value};

#[derive(Serialize)]
pub(crate) struct Guest {
    pub version: String,
    pub fingerprint: String,
    pub name: String,
    pub address: String,
    pub profile_id: String,
    pub online_mode: bool,
}
pub(crate) fn checked(status: &Value) -> Result<Guest, String> {
    if status["state"] != "connected"
        || status["mode"] != "guest"
        || status["directOnly"] != true
        || status["transport"] != "direct"
        || status["directPeers"].as_u64().unwrap_or(0) == 0
    {
        return Err("Сначала установи прямую связь с ChillServer".into());
    }
    let raw = status["signedProfile"]
        .as_str()
        .filter(|s| s.len() <= 2048)
        .ok_or("Нет подписанного профиля")?;
    let entry: Signed = serde_json::from_str(raw).map_err(|_| "Описание сервера повреждено")?;
    let fingerprint = entry.verify().map_err(|e| e.to_string())?;
    let profile = entry.profile;
    let address = format!("10.100.10.1:{}", profile.port);
    if status["localAddress"] != address || !profile.mods.is_empty() {
        return Err(
            "Неверный порт или неподдерживаемые моды. В прототипе используется чистый клиент."
                .into(),
        );
    }
    Ok(Guest {
        version: profile.minecraft,
        name: profile.name,
        profile_id: format!("{}-{}", &fingerprint[..32], profile.server_id),
        address,
        online_mode: profile.online_mode,
        fingerprint: fingerprint[..20].to_owned(),
    })
}
#[tauri::command]
pub(crate) async fn chill_guest() -> Result<Guest, String> {
    checked(&crate::vpn_rooms::vpn_room_status(Some(true)).await?)
}
pub(crate) async fn check_launch(
    id: &str,
    version: &str,
    address: Option<&str>,
) -> Result<(), String> {
    let s = chill_guest().await?;
    if s.profile_id != id || s.version != version || address.is_some_and(|a| a != s.address) {
        return Err("Приглашение изменилось. Подключись заново.".into());
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn chill_eula() -> Result<(), String> {
    open::that("https://www.minecraft.net/en-us/eula").map_err(|e| e.to_string())
}

const NAME: &str = "chillserver_1.0.0_amd64.deb";

const EMBEDDED_DEB: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/chillserver.deb"));

async fn bundle_data() -> Result<Vec<u8>, String> {
    use sha2::{Digest,Sha256};
    let expected=option_env!("CHILL_DEB_SHA256").ok_or("Пакет Debian не включён в эту сборку")?;
    let data = if EMBEDDED_DEB.is_empty() {
        use tokio::io::AsyncReadExt;
        let path=std::env::current_exe().map_err(|e|e.to_string())?.with_file_name(NAME);
        crate::path_safety::reject_links(&path).map_err(|e|e.to_string())?;
        let mut bytes=Vec::new();
        let file=tokio::fs::File::open(&path).await.map_err(|_|format!("Рядом с лаунчером нужен файл {NAME}"))?;
        if !file.metadata().await.map_err(|e|e.to_string())?.is_file(){return Err("Проверь пакет ChillServer".into())}
        file.take((64<<20)+1).read_to_end(&mut bytes).await.map_err(|e|e.to_string())?;
        bytes
    } else { EMBEDDED_DEB.to_vec() };
    if data.len()>64<<20 || !data.starts_with(b"!<arch>\n") ||
        !hex::encode(Sha256::digest(&data)).eq_ignore_ascii_case(expected) {
        return Err("Контрольная сумма пакета ChillServer не совпадает".into());
    }
    Ok(data)
}

#[tauri::command]
pub(crate) async fn chill_install_host(
    host: String,
    confirm: bool,
    password: Option<String>,
    trust_fingerprint: Option<String>,
    sudo_password: Option<String>,
) -> Result<Value, String> {
    let sudo = zeroize::Zeroizing::new(sudo_password.unwrap_or_default());
    if !confirm || !chill_core::ssh::alias_ok(&host) {
        return Err("Подтверди установку на выбранный хост".into());
    }
    let digest = option_env!("CHILL_DEB_SHA256")
        .ok_or("Сборка без установщика. Используй архив с пакетом для Debian.")?;
    let package = bundle_data().await?;
    crate::chill_ssh::install(host, password, trust_fingerprint, package, digest, sudo).await
}

#[tauri::command]
pub(crate) async fn chill_package() -> Result<Option<String>, String> {
    let Some(dest) = rfd::AsyncFileDialog::new()
        .set_title("Сохранить ChillServer для Debian")
        .set_file_name(NAME)
        .add_filter("Debian", &["deb"])
        .save_file()
        .await
    else {
        return Ok(None);
    };
    let path = dest.path().to_path_buf();
    if path.extension().and_then(|e| e.to_str()) != Some("deb") {
        return Err("Укажи расширение .deb".into());
    }
    let data = bundle_data().await?;
    use std::io::Write;
    let mut tmp=tempfile::NamedTempFile::new_in(path.parent().ok_or("Выбери папку")?).map_err(|e|e.to_string())?;
    tmp.write_all(&data).map_err(|e|e.to_string())?;
    tmp.as_file().sync_all().map_err(|e|e.to_string())?;
    tmp.persist(&path).map_err(|e|e.to_string())?;
    Ok(Some(path.to_string_lossy().to_string()))
}

fn make_request(action: &str, name: &str, options: Option<Value>) -> Result<Value, String> {
    if action == "files" {
        chill_core::validate_name(name).map_err(|e| e.to_string())?;
        let mut params = options.ok_or("Выбери папку или файл")?;
        let id = params
            .as_object_mut()
            .and_then(|p| p.remove("server_id"))
            .ok_or("Сначала выбери сервер")?;
        uuid::Uuid::parse_str(id.as_str().unwrap_or_default())
            .map_err(|_| "Проверь идентификатор сервера")?;
        chill_core::files::Request::parse(&params).map_err(str::to_owned)?;
        return Ok(json!({"action":action,"name":name,"server_id":id,"params":params}));
    }
    let allowed: &[&str] = match action {
        "list" | "status" | "start" | "stop" | "restart" | "check" | "install" | "backup"
        | "backups" | "plugins" => &[],
        "create" => &["engine", "version", "settings"],
        "set" => &["settings"],
        "versions" => &["engine"],
        "allow" | "disallow" => &["player"],
        "lan" => &["ip"],
        "eula" => &["accept"],
        "invite" => &["ack_ip", "rotate"],
        "plugin-search" => &["query", "source", "offset"],
        "plugin-install" => &["project", "trust"],
        "plugin-remove" => &["project"],
        "plugin-delete" => &["project"],
        "verify" => &["backup_id"],
        "restore" => &["backup_id", "confirm"],
        "delete" => &["server_id", "confirm"],
        "term" => &["command"],
        "tail" => &["lines", "cursor"],
        _ => return Err("Команда недоступна".into()),
    };
    let mut request = json!({"action":action});
    if !(matches!(action, "list" | "versions") || (action == "status" && name.is_empty())) {
        chill_core::validate_name(name).map_err(|e| e.to_string())?;
        request["name"] = json!(name);
    }
    if let Some(value) = options {
        for (k, v) in value.as_object().ok_or("Проверь параметры команды")? {
            if !allowed.contains(&k.as_str()) {
                return Err(format!("Неизвестный параметр {k}"));
            }
            request[k] = v.clone()
        }
    }
    if action == "delete" {
        let id = request["server_id"]
            .as_str()
            .ok_or("Сначала выбери сервер")?;
        uuid::Uuid::parse_str(id).map_err(|_| "Проверь идентификатор сервера")?;
    }
    if matches!(
        action,
        "invite" | "plugin-install" | "eula" | "delete" | "restore"
    ) {
        let flag = match action {
            "invite" => "ack_ip",
            "eula" => "accept",
            "delete" | "restore" => "confirm",
            _ => "trust",
        };
        if request[flag] != true {
            return Err("Подтверди действие перед выполнением".into());
        }
    }
    Ok(request)
}

#[tauri::command]
pub(crate) async fn chill_visibility(visible: bool) -> bool {
    crate::chill_ssh::visibility(visible)
}

#[tauri::command]
pub(crate) fn chill_disconnect() {
    crate::chill_ssh::disconnect();
}

#[tauri::command]
pub(crate) async fn chill_manage(
    host: String,
    action: String,
    name: String,
    operation_id: String,
    options: Option<Value>,
    password: Option<String>,
    trust_fingerprint: Option<String>,
) -> Result<Value, String> {
    if action=="files" && matches!(options.as_ref().and_then(|v|v["op"].as_str()),Some("upload"|"download")) {
        return Err("Для передачи файлов используй системный диалог".into());
    }
    dispatch(host,action,name,operation_id,options,password,trust_fingerprint).await
}

pub(crate) async fn dispatch(
    host: String, action:String, name:String, operation_id:String, options:Option<Value>,
    password:Option<String>,trust_fingerprint:Option<String>,
) -> Result<Value,String>{
    if !chill_core::ssh::alias_ok(&host) {
        return Err("Укажи профиль OpenSSH или логин@адрес:порт".into());
    }
    let id = uuid::Uuid::parse_str(&operation_id).map_err(|_| "Некорректный ID операции")?;
    let request = make_request(&action, &name, options)?;
    let payload = json!({"protocol":1,"operation_id":id.to_string(),"request":request});
    let reply = crate::chill_ssh::send(host, payload, password, trust_fingerprint).await?;
    if reply["ok"] != true {
        return Err(reply["error"]
            .as_str()
            .unwrap_or("Ошибка службы")
            .to_owned());
    }
    Ok(reply["result"].clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_actions_only() {
        assert!(make_request(
            "create",
            "demo",
            Some(json!({"settings":{"network":"lan"},"engine":"paper","version":"1.21.11"}))
        )
        .is_ok());
        assert!(make_request("status", "demo", Some(json!({"action":"eula"}))).is_err());
        assert!(make_request("plugin-install", "demo", Some(json!({"project":"a"}))).is_err());
        assert!(make_request("invite", "demo", Some(json!({"ack_ip":false}))).is_err());
        assert!(make_request("term", "../other", Some(json!({"command":"list"}))).is_err());
        let id = uuid::Uuid::new_v4().to_string();
        assert!(make_request("delete", "demo", Some(json!({"server_id":id}))).is_err());
        assert!(make_request("delete", "demo", Some(json!({"confirm":true}))).is_err());
        assert!(make_request(
            "delete",
            "demo",
            Some(json!({"confirm":true,"server_id":id}))
        )
        .is_ok());
    }
    #[test]
    fn no_download_before_probe() {
        let signed = chill_core::profile::Profile {
            schema: 1,
            server_id: "a".repeat(32),
            name: "mine".into(),
            minecraft: "1.21.11".into(),
            engine: chill_core::Engine::Paper,
            online_mode: false,
            port: 25565,
            mods: vec![],
        }
        .sign(&[42; 32])
        .unwrap();
        let mut s = json!({"state":"connecting","mode":"guest","transport":"probing","directOnly":true,"directPeers":0,"localAddress":"10.100.10.1:25565","signedProfile":serde_json::to_string(&signed).unwrap()});
        assert!(checked(&s).is_err());
        s["state"] = json!("connected");
        s["transport"] = json!("relay");
        s["directPeers"] = json!(1);
        assert!(checked(&s).is_err());
        s["transport"] = json!("direct");
        assert_eq!(checked(&s).unwrap().version, "1.21.11");
        s["localAddress"] = json!("10.100.10.1:22");
        assert!(checked(&s).is_err());
    }
}
