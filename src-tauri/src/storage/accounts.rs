/// Account persistence — saves/loads launcher accounts to/from AppData JSON file.
/// Sensitive tokens (access_token, refresh_token) are stored in the OS keychain
/// (Windows Credential Manager / macOS Keychain), NOT in the JSON file.
use crate::error::LauncherError;
use serde_json::Value;
use std::path::PathBuf;

const KEYRING_SERVICE: &str = "CraftLauncher";
const MAX_ACCOUNTS_FILE_SIZE: u64 = 4 * 1024 * 1024;
const MAX_ACCOUNT_COUNT: usize = 100;

struct TemporaryFile {
    path: PathBuf,
    armed: bool,
}

impl TemporaryFile {
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for TemporaryFile {
    fn drop(&mut self) {
        if self.armed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

fn accounts_path() -> Result<PathBuf, LauncherError> {
    let base = app_data_dir()?;
    std::fs::create_dir_all(&base)?;
    let metadata = std::fs::symlink_metadata(&base)?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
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

/// Store a token in OS keychain. Key = "<uuid>_<field>".
fn store_token(uuid: &str, field: &str, token: &str) -> Result<(), LauncherError> {
    let key = format!("{}_{}", uuid, field);
    let entry = keyring::Entry::new(KEYRING_SERVICE, &key)
        .map_err(|e| LauncherError::Storage(format!("Failed to open credential store: {}", e)))?;
    entry
        .set_password(token)
        .map_err(|e| LauncherError::Storage(format!("Failed to store account token: {}", e)))
}

/// Retrieve a token from OS keychain.
fn load_token(uuid: &str, field: &str) -> Result<Option<String>, LauncherError> {
    let key = format!("{}_{}", uuid, field);
    let entry = keyring::Entry::new(KEYRING_SERVICE, &key)
        .map_err(|e| LauncherError::Storage(format!("Failed to open credential store: {}", e)))?;
    match entry.get_password() {
        Ok(token) => Ok(Some(token)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(LauncherError::Storage(format!(
            "Failed to load account token: {}",
            error
        ))),
    }
}

/// Delete a token from OS keychain.
fn delete_token(uuid: &str, field: &str) -> Result<(), LauncherError> {
    let key = format!("{}_{}", uuid, field);
    let entry = keyring::Entry::new(KEYRING_SERVICE, &key)
        .map_err(|e| LauncherError::Storage(format!("Failed to open credential store: {}", e)))?;
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => Err(LauncherError::Storage(format!(
            "Failed to delete account token: {}",
            error
        ))),
    }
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
    if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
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
            std::fs::copy(&bak_path, &path).map_err(|e| {
                LauncherError::Storage(format!("Failed to restore accounts backup: {}", e))
            })?;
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
            std::fs::copy(&bak_path, &path).map_err(|restore_error| {
                LauncherError::Storage(format!(
                    "Failed to restore accounts backup: {restore_error}"
                ))
            })?;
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
        let pos = list.iter().position(|a| a["uuid"].as_str() == Some(&uuid));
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
        let unique = uuid::Uuid::new_v4().simple().to_string();
        let tmp_path = path.with_file_name(format!("accounts.{}.tmp", unique,));
        let bak_tmp_path = path.with_file_name(format!("accounts.{}.bak.tmp", unique));
        let rollback_path = path.with_file_name(format!("accounts.{}.rollback", unique));
        let content = serde_json::to_string_pretty(accounts)?;
        if content.len() as u64 > MAX_ACCOUNTS_FILE_SIZE {
            return Err(LauncherError::Storage(
                "Accounts data is too large".to_string(),
            ));
        }

        fn write_new_file(path: &std::path::Path, content: &[u8]) -> Result<(), LauncherError> {
            use std::io::Write;
            let mut file = std::fs::File::options()
                .write(true)
                .create_new(true)
                .open(path)?;
            file.write_all(content)?;
            file.sync_all()?;
            Ok(())
        }

        write_new_file(&tmp_path, content.as_bytes())?;
        let mut temporary_cleanup = TemporaryFile::new(tmp_path.clone());
        write_new_file(&bak_tmp_path, content.as_bytes())?;
        let mut backup_temporary_cleanup = TemporaryFile::new(bak_tmp_path.clone());

        if path.exists() {
            let metadata = std::fs::symlink_metadata(&path)?;
            if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
                return Err(LauncherError::Storage(
                    "Refusing to replace non-regular accounts file".to_string(),
                ));
            }
        }
        if let Ok(backup_metadata) = std::fs::symlink_metadata(&bak_path) {
            if backup_metadata.file_type().is_symlink() || !backup_metadata.file_type().is_file() {
                return Err(LauncherError::Storage(
                    "Refusing to replace non-regular accounts backup".to_string(),
                ));
            }
        }

        let had_previous = path.exists();
        if had_previous {
            std::fs::rename(&path, &rollback_path)?;
        }
        if bak_path.exists() {
            if let Err(error) = std::fs::remove_file(&bak_path) {
                if had_previous {
                    let _ = std::fs::rename(&rollback_path, &path);
                }
                return Err(error.into());
            }
        }

        if let Err(error) = std::fs::rename(&tmp_path, &path) {
            let restore_error = if had_previous {
                std::fs::rename(&rollback_path, &path).err()
            } else {
                None
            };
            return Err(LauncherError::Storage(format!(
                "Failed to write accounts file: {error}; restore failed: {}",
                restore_error
                    .map(|value| value.to_string())
                    .unwrap_or_default()
            )));
        }
        temporary_cleanup.disarm();

        if let Err(error) = std::fs::rename(&bak_tmp_path, &bak_path) {
            let remove_error = std::fs::remove_file(&path).err();
            let restore_error = if had_previous {
                std::fs::rename(&rollback_path, &path).err()
            } else {
                None
            };
            return Err(LauncherError::Storage(format!(
                "Failed to write accounts backup: {error}; cleanup failed: {}; restore failed: {}",
                remove_error
                    .map(|value| value.to_string())
                    .unwrap_or_default(),
                restore_error
                    .map(|value| value.to_string())
                    .unwrap_or_default()
            )));
        }
        backup_temporary_cleanup.disarm();

        if had_previous {
            if let Err(error) = std::fs::remove_file(&rollback_path) {
                let remove_main_error = std::fs::remove_file(&path).err();
                let remove_backup_error = std::fs::remove_file(&bak_path).err();
                let restore_error = std::fs::rename(&rollback_path, &path).err();
                return Err(LauncherError::Storage(format!(
                    "Failed to remove old accounts data: {error}; cleanup failed: {}; {}; restore failed: {}",
                    remove_main_error
                        .map(|value| value.to_string())
                        .unwrap_or_default(),
                    remove_backup_error
                        .map(|value| value.to_string())
                        .unwrap_or_default(),
                    restore_error
                        .map(|value| value.to_string())
                        .unwrap_or_default()
                )));
            }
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

        list.retain(|a| a["uuid"].as_str() != Some(uuid));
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
