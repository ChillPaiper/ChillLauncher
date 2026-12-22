/// Account persistence — saves/loads launcher accounts to/from AppData JSON file.
/// Sensitive tokens (access_token, refresh_token) are stored in the OS keychain
/// (Windows Credential Manager / macOS Keychain), NOT in the JSON file.
use crate::error::LauncherError;
use serde_json::Value;
use std::path::PathBuf;

const KEYRING_SERVICE: &str = "CraftLauncher";
const MAX_ACCOUNTS_FILE_SIZE: u64 = 4 * 1024 * 1024;
const MAX_ACCOUNT_COUNT: usize = 100;

// Each destination is replaced in one operation. Unique temporary files
// stay on the same volume and are removed by tempfile on every error path.
fn staged_document(path: &std::path::Path, value: &Value) -> Result<tempfile::NamedTempFile, LauncherError> {
    use std::io::Write;
    crate::path_safety::reject_links(path)?;
    if path.try_exists()? && !std::fs::symlink_metadata(path)?.is_file() {
        return Err(LauncherError::Storage("Unsafe account storage path".into()));
    }
    let bytes = serde_json::to_vec_pretty(value)?;
    if bytes.len() as u64 > MAX_ACCOUNTS_FILE_SIZE {
        return Err(LauncherError::Storage("Accounts data is too large".into()));
    }
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    tmp.write_all(&bytes)?;
    tmp.as_file().sync_all()?;
    Ok(tmp)
}

fn accounts_path() -> Result<PathBuf, LauncherError> {
    let base = app_data_dir()?;
    crate::path_safety::reject_links(&base)?;
    std::fs::create_dir_all(&base)?;
    let metadata = std::fs::symlink_metadata(&base)?;
    if crate::path_safety::is_link(&metadata) || !metadata.is_dir() {
        return Err(LauncherError::Storage(
            "Account data directory is not a regular directory".to_string(),
        ));
    }
    Ok(base.join("accounts.json"))
}

pub fn app_data_dir() -> Result<PathBuf, LauncherError> {
    let base = directories::BaseDirs::new().ok_or_else(|| {
        LauncherError::Storage(
            "Unable to determine the user application-data directory".to_string(),
        )
    })?;
    let root = if cfg!(target_os = "linux") {
        base.config_dir()
    } else {
        base.data_dir()
    };
    if !root.is_absolute() {
        return Err(LauncherError::Storage(
            "Application-data directory is not absolute".to_string(),
        ));
    }
    Ok(root.join("CraftLauncher"))
}

fn credential(uuid: &str, field: &str) -> Result<keyring::Entry, LauncherError> {
    keyring::Entry::new(KEYRING_SERVICE, &format!("{uuid}_{field}"))
        .map_err(|e| LauncherError::Storage(format!("Failed to open credential store: {e}")))
}

fn stored_password(entry:&keyring::Entry) -> Result<Option<String>, LauncherError> {
    match entry.get_password() {
        Ok(value) => Ok(Some(value)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(LauncherError::Storage(format!("Failed to read account credential: {e}"))),
    }
}

// Windows stores passwords as UTF-16. Keep large tokens entirely inside
// Credential Manager and only switch generations after all chunks are durable.
#[cfg(windows)]
fn generation(value: &str) -> Option<(uuid::Uuid,usize)> {
    let (id, count) = value.strip_prefix("cl:chunks:v1:")?.split_once(':')?;
    let count = count.parse().ok()?;
    if !(1..=8).contains(&count) { return None; }
    Some((uuid::Uuid::parse_str(id).ok()?,count))
}
#[cfg(windows)]
fn clear_parts(uuid:&str, field:&str, id:uuid::Uuid, n:usize) {
    for i in 0..n {
        if let Ok(entry) = credential(uuid,&format!("{field}_{id}_{i}")) {
            let _ = entry.delete_credential();
        }
    }
}

fn store_token(uuid: &str, field: &str, token: &str) -> Result<(), LauncherError> {
    if token.is_empty() || token.len()>16*1024 || token.starts_with("cl:chunks:v1:") {
        return Err(LauncherError::Storage("Invalid account credential".into()));
    }
    let entry = credential(uuid,field)?;
    #[cfg(windows)]
    let old = stored_password(&entry)?.as_deref().and_then(generation);
    #[cfg(windows)]
    let parts = if token.encode_utf16().count()>1280 {
        let id = uuid::Uuid::new_v4();
        let chunks = token.as_bytes().chunks(2048);
        let count = chunks.len();
        for (i,buf) in chunks.enumerate() {
            if let Err(e) = credential(uuid,&format!("{field}_{id}_{i}"))
                .and_then(|part| part.set_secret(buf).map_err(|e| LauncherError::Storage(e.to_string()))) {
                clear_parts(uuid,field,id,i);
                return Err(e);
            }
        }
        Some((format!("cl:chunks:v1:{id}:{count}"),id,count))
    } else {None};
    #[cfg(windows)]
    let token = parts.as_ref().map(|p|p.0.as_str()).unwrap_or(token);
    if let Err(e) = entry.set_password(token) {
        #[cfg(windows)]
        if let Some((_,id,n))=parts {clear_parts(uuid,field,id,n);}
        return Err(LauncherError::Storage(format!("Failed to store account token: {e}")));
    }
    #[cfg(windows)]
    if let Some((id,n))=old {clear_parts(uuid,field,id,n);}
    Ok(())
}

fn load_token(uuid: &str, field: &str) -> Result<Option<String>, LauncherError> {
    let value = stored_password(&credential(uuid,field)?)?;
    #[cfg(windows)]
    if let Some((id,count)) = value.as_deref().and_then(generation) {
        let mut bytes=Vec::new();
        for i in 0..count {
            let part=credential(uuid,&format!("{field}_{id}_{i}"))?.get_secret()
                .map_err(|_| LauncherError::Storage("Account credential incomplete. Sign in again.".into()))?;
            if part.is_empty() || part.len()>2048 || (i+1<count && part.len()!=2048) {
                return Err(LauncherError::Storage("Invalid credential size".into()));
            }
            bytes.extend_from_slice(&part);
        }
        return String::from_utf8(bytes).map(Some).map_err(|_|LauncherError::Storage("Invalid credential".into()));
    }
    Ok(value)
}

fn delete_token(uuid: &str, field: &str) -> Result<(), LauncherError> {
    let entry=credential(uuid,field)?;
    #[cfg(windows)]
    let old=stored_password(&entry)?.as_deref().and_then(generation);
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => (),
        Err(e) => return Err(LauncherError::Storage(format!("Failed to delete account token: {e}"))),
    }
    #[cfg(windows)]
    if let Some((id,n))=old {clear_parts(uuid,field,id,n);}
    Ok(())
}

fn restore_token(uuid: &str, field: &str, previous: Option<&str>) -> Result<(), LauncherError> {
    if let Some(token) = previous {
        store_token(uuid, field, token)
    } else {
        delete_token(uuid, field)
    }
}

pub fn get_account_token(uuid: &str, field: &str) -> Result<Option<String>, LauncherError> {
    uuid::Uuid::parse_str(uuid)
        .map_err(|_| LauncherError::Storage("Account has an invalid uuid".to_string()))?;
    if !matches!(field, "access_token" | "refresh_token") {
        return Err(LauncherError::Storage(
            "Unsupported account token field".to_string(),
        ));
    }
    load_token(uuid, field)
}

fn restore_credentials(
    uuid: &str,
    access_token: Option<&str>,
    refresh_token: Option<&str>,
) -> Result<(), LauncherError> {
    let access_error = restore_token(uuid, "access_token", access_token).err();
    let refresh_error = restore_token(uuid, "refresh_token", refresh_token).err();
    if access_error.is_some() || refresh_error.is_some() {
        return Err(LauncherError::Storage(format!(
            "Credential rollback failed: {}; {}",
            access_error
                .map(|error| error.to_string())
                .unwrap_or_default(),
            refresh_error
                .map(|error| error.to_string())
                .unwrap_or_default()
        )));
    }
    Ok(())
}

static ACCOUNT_MUTEX: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn validate_accounts_document(accounts: &Value) -> Result<(), LauncherError> {
    let list = accounts
        .as_array()
        .ok_or_else(|| LauncherError::Storage("accounts.json is not an array".to_string()))?;
    if list.len() > MAX_ACCOUNT_COUNT {
        return Err(LauncherError::Storage(
            "Too many saved accounts".to_string(),
        ));
    }

    let mut seen = std::collections::HashSet::new();
    for account in list {
        let object = account
            .as_object()
            .ok_or_else(|| LauncherError::Storage("Account entry is not an object".to_string()))?;
        for key in object.keys() {
            if !matches!(
                key.as_str(),
                "type"
                    | "uuid"
                    | "username"
                    | "access_token"
                    | "refresh_token"
                    | "expires_at"
                    | "authlib_injector_host"
                    | "has_custom_skin"
                    | "skin_model"
                    | "skin_filename"
                    | "skin_updated_at"
                    | "skin_url"
                    | "skin_source"
            ) {
                return Err(LauncherError::Storage(format!(
                    "Saved account contains an unsupported field: {key}"
                )));
            }
        }
        let uuid = object
            .get("uuid")
            .and_then(Value::as_str)
            .ok_or_else(|| LauncherError::Storage("Saved account has no uuid".to_string()))?;
        uuid::Uuid::parse_str(uuid)
            .map_err(|_| LauncherError::Storage("Saved account has an invalid uuid".to_string()))?;
        if !seen.insert(uuid.to_ascii_lowercase()) {
            return Err(LauncherError::Storage(
                "accounts.json contains duplicate account UUIDs".to_string(),
            ));
        }

        let username = object
            .get("username")
            .and_then(Value::as_str)
            .ok_or_else(|| LauncherError::Storage("Saved account has no username".to_string()))?;
        if !(2..=16).contains(&username.len())
            || !username
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || character == '_')
        {
            return Err(LauncherError::Storage(
                "Saved account has an invalid username".to_string(),
            ));
        }
        if !object
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|kind| matches!(kind, "offline" | "microsoft" | "elyby"))
        {
            return Err(LauncherError::Storage(
                "Saved account has an invalid type".to_string(),
            ));
        }
        if object.get("skin_model").is_some_and(|model| {
            !model
                .as_str()
                .is_some_and(|value| matches!(value, "classic" | "steve" | "slim" | "alex"))
        }) {
            return Err(LauncherError::Storage(
                "Saved account has an invalid skin model".to_string(),
            ));
        }
        if object.get("skin_filename").is_some_and(|filename| {
            !filename
                .as_str()
                .is_some_and(|value| value.len() <= 255 && !value.chars().any(char::is_control))
        }) {
            return Err(LauncherError::Storage(
                "Saved account has an invalid skin filename".to_string(),
            ));
        }
        if object.get("skin_url").is_some_and(|value| {
            let Some(value) = value.as_str() else {
                return true;
            };
            let Ok(url) = reqwest::Url::parse(value) else {
                return true;
            };
            url.scheme() != "https"
                || !matches!(
                    url.host_str(),
                    Some("textures.minecraft.net" | "skinsystem.ely.by")
                )
                || value.len() > 2048
        }) {
            return Err(LauncherError::Storage(
                "Saved account has an invalid skin URL".to_string(),
            ));
        }
        if object.get("skin_source").is_some_and(|source| {
            !source
                .as_str()
                .is_some_and(|value| matches!(value, "microsoft" | "elyby"))
        }) {
            return Err(LauncherError::Storage(
                "Saved account has an invalid skin source".to_string(),
            ));
        }
        if object
            .get("has_custom_skin")
            .is_some_and(|value| !value.is_boolean())
            || object
                .get("expires_at")
                .is_some_and(|value| !value.is_i64() && !value.is_u64())
            || object
                .get("skin_updated_at")
                .is_some_and(|value| !value.is_i64() && !value.is_u64())
        {
            return Err(LauncherError::Storage(
                "Saved account contains invalid metadata".to_string(),
            ));
        }
        if object.get("authlib_injector_host").is_some_and(|host| {
            host.as_str() != Some(crate::auth::elyby::ELYBY_AUTHLIB_HOST)
                || object.get("type").and_then(Value::as_str) != Some("elyby")
        }) {
            return Err(LauncherError::Storage(
                "Saved account has an invalid authentication service".to_string(),
            ));
        }
        for field in ["access_token", "refresh_token"] {
            if object.get(field).is_some_and(|token| {
                !(token.is_null() || token.as_str().is_some_and(|value| value.len() <= 16 * 1024))
            }) {
                return Err(LauncherError::Storage(format!(
                    "Saved account has an invalid {field}"
                )));
            }
        }
    }
    Ok(())
}

fn read_accounts_candidate(path: &std::path::Path) -> Result<Value, LauncherError> {
    let metadata = std::fs::symlink_metadata(path)?;
    if crate::path_safety::is_link(&metadata) || !metadata.file_type().is_file() {
        return Err(LauncherError::Storage(format!(
            "Refusing to read non-regular accounts file: {}",
            path.display()
        )));
    }
    if metadata.len() > MAX_ACCOUNTS_FILE_SIZE {
        return Err(LauncherError::Storage(format!(
            "Accounts file is too large: {}",
            path.display()
        )));
    }
    let content = std::fs::read_to_string(path)?;
    let value: Value = serde_json::from_str(&content)?;
    validate_accounts_document(&value)?;
    Ok(value)
}

fn read_accounts_file() -> Result<Value, LauncherError> {
    let path = accounts_path()?;
    let bak_path = path.with_extension("bak");

    if !path.exists() {
        if bak_path.exists() {
            let value = read_accounts_candidate(&bak_path).map_err(|error| {
                LauncherError::Storage(format!(
                    "accounts.json is missing and its backup is invalid: {error}"
                ))
            })?;
            staged_document(&path, &value)?.persist(&path).map_err(|e|e.error)?;
            return Ok(value);
        }
        return Ok(serde_json::json!([]));
    }

    match read_accounts_candidate(&path) {
        Ok(value) => Ok(value),
        Err(primary_error) if bak_path.exists() => {
            let value = read_accounts_candidate(&bak_path).map_err(|backup_error| {
                LauncherError::Storage(format!(
                    "Failed to read accounts: {primary_error}; backup is invalid: {backup_error}"
                ))
            })?;
            staged_document(&path, &value)?.persist(&path).map_err(|e|e.error)?;
            Ok(value)
        }
        Err(error) => Err(LauncherError::Storage(format!(
            "Failed to read accounts: {error}"
        ))),
    }
}

fn rollback_token_changes(
    changes: &[(String, &'static str, Option<String>)],
) -> Result<(), LauncherError> {
    let mut errors = Vec::new();
    for (uuid, field, previous) in changes.iter().rev() {
        if let Err(error) = restore_token(uuid, field, previous.as_deref()) {
            errors.push(error.to_string());
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(LauncherError::Storage(format!(
            "Credential migration rollback failed: {}",
            errors.join("; ")
        )))
    }
}

fn migrate_plaintext_tokens(accounts: &mut Value) -> Result<(), LauncherError> {
    let Some(list) = accounts.as_array_mut() else {
        return Err(LauncherError::Storage(
            "accounts.json is not an array".to_string(),
        ));
    };

    let mut changed = false;
    let mut token_changes: Vec<(String, &'static str, Option<String>)> = Vec::new();
    for account in list {
        let uuid = account["uuid"]
            .as_str()
            .ok_or_else(|| LauncherError::Storage("Saved account has no uuid".to_string()))?
            .to_string();
        let offline = account["type"].as_str() == Some("offline");
        let Some(object) = account.as_object_mut() else {
            continue;
        };
        for field in ["access_token", "refresh_token"] {
            let Some(stored_value) = object.remove(field) else {
                continue;
            };
            changed = true;
            let desired = if offline {
                None
            } else {
                stored_value
                    .as_str()
                    .filter(|value| !value.is_empty() && *value != "0" && *value != "***")
                    .map(str::to_string)
            };
            let previous = match load_token(&uuid, field) {
                Ok(previous) => previous,
                Err(error) => {
                    let rollback = rollback_token_changes(&token_changes).err();
                    return Err(LauncherError::Storage(format!(
                        "Failed to inspect credentials before migration: {}; rollback: {}",
                        error,
                        rollback.map(|value| value.to_string()).unwrap_or_default()
                    )));
                }
            };
            if let Err(error) = restore_token(&uuid, field, desired.as_deref()) {
                let rollback = rollback_token_changes(&token_changes).err();
                return Err(LauncherError::Storage(format!(
                    "Failed to migrate plaintext account credentials: {}; rollback: {}",
                    error,
                    rollback.map(|value| value.to_string()).unwrap_or_default()
                )));
            }
            token_changes.push((uuid.clone(), field, previous));
        }
    }

    if changed {
        if let Err(error) = AccountStorage::atomic_save(accounts) {
            let rollback = rollback_token_changes(&token_changes).err();
            return Err(LauncherError::Storage(format!(
                "Failed to remove plaintext credentials from accounts.json: {}; rollback: {}",
                error,
                rollback.map(|value| value.to_string()).unwrap_or_default()
            )));
        }
    }
    Ok(())
}

pub struct AccountStorage;

impl AccountStorage {
    /// Return accounts without sensitive tokens for the frontend.
    pub fn list_sanitized() -> Result<Value, LauncherError> {
        let _guard = ACCOUNT_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
        let mut accounts = read_accounts_file()?;
        migrate_plaintext_tokens(&mut accounts)?;

        // Strip tokens completely so they never leak to webview JavaScript
        if let Some(list) = accounts.as_array_mut() {
            for acc in list.iter_mut() {
                if let Some(obj) = acc.as_object_mut() {
                    obj.remove("access_token");
                    obj.remove("refresh_token");
                }
            }
        }

        Ok(accounts)
    }

    /// Load all accounts from disk, and rehydrate tokens from OS keychain.
    pub fn load_all() -> Result<Value, LauncherError> {
        let _guard = ACCOUNT_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
        Self::load_all_internal()
    }

    fn load_all_internal() -> Result<Value, LauncherError> {
        let mut accounts = read_accounts_file()?;
        migrate_plaintext_tokens(&mut accounts)?;

        // Rehydrate tokens from OS keychain
        if let Some(list) = accounts.as_array_mut() {
            for acc in list.iter_mut() {
                if let Some(uuid) = acc["uuid"].as_str().map(|s| s.to_string()) {
                    if let Some(token) = load_token(&uuid, "access_token")? {
                        acc["access_token"] = serde_json::json!(token);
                    }
                    if let Some(token) = load_token(&uuid, "refresh_token")? {
                        acc["refresh_token"] = serde_json::json!(token);
                    }
                }
            }
        }

        Ok(accounts)
    }

    /// Save (add or update) an account — tokens go to OS keychain, rest to JSON.
    pub fn save(mut account: Value) -> Result<(), LauncherError> {
        let _guard = ACCOUNT_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
        let uuid = account["uuid"]
            .as_str()
            .ok_or_else(|| LauncherError::Storage("Account has no uuid".to_string()))?
            .to_string();

        uuid::Uuid::parse_str(&uuid)
            .map_err(|_| LauncherError::Storage("Account has an invalid uuid".to_string()))?;

        let username = account["username"]
            .as_str()
            .ok_or_else(|| LauncherError::Storage("Account has no username".to_string()))?;
        if !(2..=16).contains(&username.len())
            || !username
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || character == '_')
        {
            return Err(LauncherError::Storage(
                "Account has an invalid username".to_string(),
            ));
        }

        let acc_type = account["type"]
            .as_str()
            .ok_or_else(|| LauncherError::Storage("Account has no type".to_string()))?
            .to_string();
        if !matches!(acc_type.as_str(), "offline" | "microsoft" | "elyby") {
            return Err(LauncherError::Storage(
                "Account has an invalid type".to_string(),
            ));
        }
        let access_token = account["access_token"]
            .as_str()
            .filter(|token| !token.is_empty() && *token != "0" && *token != "***")
            .map(str::to_string);
        let refresh_token = account["refresh_token"]
            .as_str()
            .filter(|token| !token.is_empty() && *token != "0" && *token != "***")
            .map(str::to_string);
        if access_token
            .as_ref()
            .is_some_and(|token| token.len() > 16 * 1024)
            || refresh_token
                .as_ref()
                .is_some_and(|token| token.len() > 16 * 1024)
        {
            return Err(LauncherError::Storage(
                "Account token is too large".to_string(),
            ));
        }
        account.as_object_mut().map(|m| m.remove("access_token"));
        account.as_object_mut().map(|m| m.remove("refresh_token"));
        if let Some(object) = account.as_object_mut() {
            object.retain(|key, _| {
                matches!(
                    key.as_str(),
                    "type"
                        | "uuid"
                        | "username"
                        | "expires_at"
                        | "authlib_injector_host"
                        | "has_custom_skin"
                        | "skin_model"
                        | "skin_filename"
                        | "skin_updated_at"
                        | "skin_url"
                        | "skin_source"
                )
            });
        }

        let mut accounts = Self::load_all_internal()?;
        // After load_all rehydrates tokens, strip them again for JSON persistence
        if let Some(list) = accounts.as_array_mut() {
            for acc in list.iter_mut() {
                acc.as_object_mut().map(|m| m.remove("access_token"));
                acc.as_object_mut().map(|m| m.remove("refresh_token"));
            }
        }

        let list = accounts
            .as_array_mut()
            .ok_or_else(|| LauncherError::Storage("accounts.json is not an array".to_string()))?;

        // Update if exists, otherwise push
        let pos = list.iter().position(|a| a["uuid"].as_str().is_some_and(|id| id.eq_ignore_ascii_case(&uuid)));
        // Keep the original spelling, including the keyring lookup key.
        let uuid = pos.and_then(|i|list[i]["uuid"].as_str()).unwrap_or(&uuid).to_string();
        account["uuid"] = Value::String(uuid.clone());
        if let Some(i) = pos {
            if let (Some(existing_obj), Some(new_obj)) =
                (list[i].as_object_mut(), account.as_object())
            {
                for (k, v) in new_obj {
                    existing_obj.insert(k.clone(), v.clone());
                }
            } else {
                list[i] = account;
            }
        } else {
            list.push(account);
        }
        validate_accounts_document(&accounts)?;

        let old_access_token = load_token(&uuid, "access_token")?;
        let old_refresh_token = load_token(&uuid, "refresh_token")?;
        if acc_type != "offline" {
            if let Some(token) = access_token.as_deref() {
                if let Err(error) = store_token(&uuid, "access_token", token) {
                    if let Err(rollback_error) = restore_credentials(
                        &uuid,
                        old_access_token.as_deref(),
                        old_refresh_token.as_deref(),
                    ) {
                        return Err(LauncherError::Storage(format!(
                            "{}; {}",
                            error, rollback_error
                        )));
                    }
                    return Err(error);
                }
            }
            if let Some(token) = refresh_token.as_deref() {
                if let Err(error) = store_token(&uuid, "refresh_token", token) {
                    if let Err(rollback_error) = restore_credentials(
                        &uuid,
                        old_access_token.as_deref(),
                        old_refresh_token.as_deref(),
                    ) {
                        return Err(LauncherError::Storage(format!(
                            "{}; {}",
                            error, rollback_error
                        )));
                    }
                    return Err(error);
                }
            }
        } else {
            if let Err(error) = delete_token(&uuid, "access_token") {
                if let Err(rollback_error) = restore_credentials(
                    &uuid,
                    old_access_token.as_deref(),
                    old_refresh_token.as_deref(),
                ) {
                    return Err(LauncherError::Storage(format!(
                        "{}; {}",
                        error, rollback_error
                    )));
                }
                return Err(error);
            }
            if let Err(error) = delete_token(&uuid, "refresh_token") {
                if let Err(rollback_error) = restore_credentials(
                    &uuid,
                    old_access_token.as_deref(),
                    old_refresh_token.as_deref(),
                ) {
                    return Err(LauncherError::Storage(format!(
                        "{}; {}",
                        error, rollback_error
                    )));
                }
                return Err(error);
            }
        }

        if let Err(error) = Self::atomic_save(&accounts) {
            if let Err(rollback_error) = restore_credentials(
                &uuid,
                old_access_token.as_deref(),
                old_refresh_token.as_deref(),
            ) {
                return Err(LauncherError::Storage(format!(
                    "{}; {}",
                    error, rollback_error
                )));
            }
            return Err(error);
        }
        Ok(())
    }

    fn atomic_save(accounts: &Value) -> Result<(), LauncherError> {
        validate_accounts_document(accounts)?;
        let path = accounts_path()?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let bak_path = path.with_extension("bak");
        let next = staged_document(&path,accounts)?;
        let backup = staged_document(&bak_path,accounts)?;
        // The primary file is always the commit point. If replacing it fails
        // restore the last known account metadata for subsequent recovery.
        backup.persist(&bak_path).map_err(|e|e.error)?;
        if let Err(error) = next.persist(&path) {
            if let Ok(old) = read_accounts_candidate(&path) {
                let _ = staged_document(&bak_path,&old)?.persist(&bak_path);
            } else {
                let _ = std::fs::remove_file(&bak_path);
            }
            return Err(error.error.into());
        }
        Ok(())
    }

    /// Remove account by UUID — also deletes tokens from OS keychain.
    pub fn remove(uuid: &str) -> Result<(), LauncherError> {
        let _guard = ACCOUNT_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
        uuid::Uuid::parse_str(uuid)
            .map_err(|_| LauncherError::Storage("Account has an invalid uuid".to_string()))?;

        let mut accounts = Self::load_all_internal()?;
        // Strip tokens before saving
        if let Some(list) = accounts.as_array_mut() {
            for acc in list.iter_mut() {
                acc.as_object_mut().map(|m| m.remove("access_token"));
                acc.as_object_mut().map(|m| m.remove("refresh_token"));
            }
        }

        let list = accounts
            .as_array_mut()
            .ok_or_else(|| LauncherError::Storage("accounts.json is not an array".to_string()))?;

        let Some(i) = list.iter().position(|a| a["uuid"].as_str().is_some_and(|v| v.eq_ignore_ascii_case(uuid))) else { return Ok(()) };
        let removed = list.remove(i);
        let uuid = removed["uuid"].as_str().unwrap();
        let old_access_token = load_token(uuid, "access_token")?;
        let old_refresh_token = load_token(uuid, "refresh_token")?;
        if let Err(error) = delete_token(uuid, "access_token") {
            if let Err(rollback_error) = restore_credentials(
                uuid,
                old_access_token.as_deref(),
                old_refresh_token.as_deref(),
            ) {
                return Err(LauncherError::Storage(format!(
                    "{}; {}",
                    error, rollback_error
                )));
            }
            return Err(error);
        }
        if let Err(error) = delete_token(uuid, "refresh_token") {
            if let Err(rollback_error) = restore_credentials(
                uuid,
                old_access_token.as_deref(),
                old_refresh_token.as_deref(),
            ) {
                return Err(LauncherError::Storage(format!(
                    "{}; {}",
                    error, rollback_error
                )));
            }
            return Err(error);
        }
        if let Err(error) = Self::atomic_save(&accounts) {
            if let Err(rollback_error) = restore_credentials(
                uuid,
                old_access_token.as_deref(),
                old_refresh_token.as_deref(),
            ) {
                return Err(LauncherError::Storage(format!(
                    "{}; {}",
                    error, rollback_error
                )));
            }
            return Err(error);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::validate_accounts_document;

    #[test]
    fn accepts_authenticated_account_skin_metadata() {
        let accounts = serde_json::json!([{
            "type": "elyby",
            "uuid": "ffc8fdc9-5824-509e-8a57-c99b940fb996",
            "username": "ChillPaiper",
            "authlib_injector_host": crate::auth::elyby::ELYBY_AUTHLIB_HOST,
            "skin_url": "https://skinsystem.ely.by/skins/ChillPaiper.png",
            "skin_source": "elyby"
        }]);
        assert!(validate_accounts_document(&accounts).is_ok());
    }
}
