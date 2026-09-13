/// Account persistence — saves/loads launcher accounts to/from AppData JSON file.
/// Sensitive tokens (access_token, refresh_token) are stored in the OS keychain
/// (Windows Credential Manager / macOS Keychain), NOT in the JSON file.

use std::path::PathBuf;
use serde_json::Value;
use crate::error::LauncherError;

const KEYRING_SERVICE: &str = "CraftLauncher";

fn accounts_path() -> PathBuf {
    let base = app_data_dir();
    std::fs::create_dir_all(&base).ok();
    base.join("accounts.json")
}

pub fn app_data_dir() -> PathBuf {
    if cfg!(target_os = "windows") {
        let appdata = std::env::var("APPDATA").unwrap_or_else(|_| "C:\\Users\\User\\AppData\\Roaming".to_string());
        PathBuf::from(appdata).join("CraftLauncher")
    } else if cfg!(target_os = "macos") {
        let home = std::env::var("HOME").unwrap_or_else(|_| "~".to_string());
        PathBuf::from(home).join("Library").join("Application Support").join("CraftLauncher")
    } else {
        let home = std::env::var("HOME").unwrap_or_else(|_| "~".to_string());
        PathBuf::from(home).join(".config").join("craft-launcher")
    }
}

/// Store a token in OS keychain. Key = "<uuid>_<field>".
fn store_token(uuid: &str, field: &str, token: &str) {
    let key = format!("{}_{}" , uuid, field);
    if let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, &key) {
        let _ = entry.set_password(token);
    }
}

/// Retrieve a token from OS keychain.
fn load_token(uuid: &str, field: &str) -> Option<String> {
    let key = format!("{}_{}" , uuid, field);
    keyring::Entry::new(KEYRING_SERVICE, &key)
        .ok()
        .and_then(|e| e.get_password().ok())
}

/// Delete a token from OS keychain.
fn delete_token(uuid: &str, field: &str) {
    let key = format!("{}_{}" , uuid, field);
    if let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, &key) {
        let _ = entry.delete_credential();
    }
}

pub fn get_account_token(uuid: &str, field: &str) -> Option<String> {
    load_token(uuid, field)
}

static ACCOUNT_MUTEX: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn read_accounts_file() -> Result<Value, LauncherError> {
    let path = accounts_path();
    let bak_path = path.with_extension("bak");

    if !path.exists() {
        if bak_path.exists() {
            if let Ok(content) = std::fs::read_to_string(&bak_path) {
                if let Ok(val) = serde_json::from_str::<Value>(&content) {
                    let _ = std::fs::copy(&bak_path, &path);
                    return Ok(val);
                }
            }
        }
        return Ok(serde_json::json!([]));
    }

    match std::fs::read_to_string(&path) {
        Ok(content) => match serde_json::from_str::<Value>(&content) {
            Ok(val) => Ok(val),
            Err(_) => {
                if bak_path.exists() {
                    if let Ok(bak_content) = std::fs::read_to_string(&bak_path) {
                        if let Ok(val) = serde_json::from_str::<Value>(&bak_content) {
                            let _ = std::fs::copy(&bak_path, &path);
                            return Ok(val);
                        }
                    }
                }
                Ok(serde_json::json!([]))
            }
        },
        Err(e) => {
            if bak_path.exists() {
                if let Ok(bak_content) = std::fs::read_to_string(&bak_path) {
                    if let Ok(val) = serde_json::from_str::<Value>(&bak_content) {
                        let _ = std::fs::copy(&bak_path, &path);
                        return Ok(val);
                    }
                }
            }
            Err(LauncherError::Storage(format!("Failed to read accounts: {}", e)))
        }
    }
}

pub struct AccountStorage;

impl AccountStorage {
    /// Return accounts without sensitive tokens for the frontend.
    pub fn list_sanitized() -> Result<Value, LauncherError> {
        let _guard = ACCOUNT_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
        let mut accounts = read_accounts_file()?;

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

        // Rehydrate tokens from OS keychain
        if let Some(list) = accounts.as_array_mut() {
            for acc in list.iter_mut() {
                if let Some(uuid) = acc["uuid"].as_str().map(|s| s.to_string()) {
                    if let Some(token) = load_token(&uuid, "access_token") {
                        acc["access_token"] = serde_json::json!(token);
                    }
                    if let Some(token) = load_token(&uuid, "refresh_token") {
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

        let acc_type = account["type"].as_str().unwrap_or("offline");
        // Extract and store tokens in OS keychain (remove from JSON)
        if acc_type != "offline" {
            if let Some(token) = account["access_token"].as_str().map(|s| s.to_string()) {
                if !token.is_empty() && token != "0" {
                    store_token(&uuid, "access_token", &token);
                }
            }
            if let Some(token) = account["refresh_token"].as_str().map(|s| s.to_string()) {
                if !token.is_empty() && token != "0" {
                    store_token(&uuid, "refresh_token", &token);
                }
            }
        }
        account.as_object_mut().map(|m| m.remove("access_token"));
        account.as_object_mut().map(|m| m.remove("refresh_token"));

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
            if let (Some(existing_obj), Some(new_obj)) = (list[i].as_object_mut(), account.as_object()) {
                for (k, v) in new_obj {
                    existing_obj.insert(k.clone(), v.clone());
                }
            } else {
                list[i] = account;
            }
        } else {
            list.push(account);
        }

        Self::atomic_save(&accounts)?;
        Ok(())
    }

    fn atomic_save(accounts: &Value) -> Result<(), LauncherError> {
        let path = accounts_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let bak_path = path.with_extension("bak");
        let tmp_path = path.with_extension("tmp");
        let content = serde_json::to_string_pretty(accounts)?;
        std::fs::write(&tmp_path, content)?;

        if path.exists() {
            let _ = std::fs::copy(&path, &bak_path);
            let _ = std::fs::remove_file(&path);
        }

        if let Err(e) = std::fs::rename(&tmp_path, &path) {
            if bak_path.exists() {
                let _ = std::fs::copy(&bak_path, &path);
            }
            return Err(LauncherError::Storage(format!("Failed to write accounts file: {}", e)));
        }

        Ok(())
    }

    /// Remove account by UUID — also deletes tokens from OS keychain.
    pub fn remove(uuid: &str) -> Result<(), LauncherError> {
        let _guard = ACCOUNT_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
        delete_token(uuid, "access_token");
        delete_token(uuid, "refresh_token");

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
        Self::atomic_save(&accounts)?;
        Ok(())
    }
}
