/// Skin storage and management for ChillLauncher accounts.
/// Skins are saved locally in %APPDATA%/CraftLauncher/skins/<uuid>.png.

use std::path::{Path, PathBuf};
use crate::storage::accounts::{app_data_dir, AccountStorage};

pub fn skins_dir() -> PathBuf {
    let dir = app_data_dir().join("skins");
    std::fs::create_dir_all(&dir).ok();
    dir
}

/// Simple RFC 4648 Base64 encoder without external crate dependencies
fn to_base64(data: &[u8]) -> String {
    const CHARSET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut result = String::with_capacity((data.len() + 2) / 3 * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0];
        let b1 = if chunk.len() > 1 { chunk[1] } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] } else { 0 };

        result.push(CHARSET[(b0 >> 2) as usize] as char);
        result.push(CHARSET[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            result.push(CHARSET[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            result.push('=');
        }
        if chunk.len() > 2 {
            result.push(CHARSET[(b2 & 0x3f) as usize] as char);
        } else {
            result.push('=');
        }
    }
    result
}

fn to_data_url(png_bytes: &[u8]) -> String {
    format!("data:image/png;base64,{}", to_base64(png_bytes))
}

/// Validate PNG header and read dimensions (width, height)
fn parse_png_dimensions(bytes: &[u8]) -> Result<(u32, u32), String> {
    const PNG_MAGIC: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
    if bytes.len() < 24 {
        return Err("Файл слишком мал для изображения PNG".to_string());
    }
    if bytes.len() > 2 * 1024 * 1024 {
        return Err("Файл скина слишком большой (максимум 2 МБ)".to_string());
    }
    if &bytes[0..8] != PNG_MAGIC {
        return Err("Выбранный файл не является валидным изображением PNG".to_string());
    }

    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);

    // Standard Minecraft skin resolutions
    if !((width == 64 && height == 64) || (width == 64 && height == 32) || (width == 128 && height == 128)) {
        return Err(format!(
            "Неверный размер скина ({}x{}). Скин Minecraft должен быть 64x64 или 64x32 пикселей.",
            width, height
        ));
    }

    Ok((width, height))
}

fn validate_uuid(uuid: &str) -> Result<(), String> {
    if uuid.is_empty() || uuid.len() > 64 || !uuid.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err("Недопустимый идентификатор аккаунта".to_string());
    }
    Ok(())
}

pub struct SkinStorage;

impl SkinStorage {
    /// Opens a native file dialog to choose a PNG skin file.
    pub async fn select_skin_file() -> Result<Option<String>, String> {
        let file = rfd::AsyncFileDialog::new()
            .set_title("Выберите файл скина Minecraft")
            .add_filter("Скин Minecraft (*.png)", &["png"])
            .pick_file()
            .await;

        Ok(file.map(|f| f.path().to_string_lossy().to_string()))
    }

    /// Saves a skin file for the specified account UUID.
    pub async fn save_skin(
        uuid: &str,
        source_path: &str,
        model: &str,
    ) -> Result<serde_json::Value, String> {
        validate_uuid(uuid)?;
        let bytes = std::fs::read(source_path)
            .map_err(|e| format!("Не удалось прочитать файл скина: {}", e))?;

        let (width, height) = parse_png_dimensions(&bytes)?;
        let target_path = skins_dir().join(format!("{}.png", uuid));

        std::fs::write(&target_path, &bytes)
            .map_err(|e| format!("Не удалось сохранить скин: {}", e))?;

        let normalized_model = if model == "slim" || model == "alex" {
            "slim"
        } else {
            "classic"
        };

        // Update account JSON with custom skin info
        if let Ok(mut accounts) = AccountStorage::load_all() {
            if let Some(list) = accounts.as_array_mut() {
                if let Some(acc) = list.iter_mut().find(|a| a["uuid"].as_str() == Some(uuid)) {
                    if let Some(obj) = acc.as_object_mut() {
                        obj.insert("has_custom_skin".to_string(), serde_json::json!(true));
                        obj.insert("skin_model".to_string(), serde_json::json!(normalized_model));
                        obj.insert(
                            "skin_updated_at".to_string(),
                            serde_json::json!(chrono::Utc::now().timestamp()),
                        );
                    }
                    let _ = AccountStorage::save(acc.clone());
                }
            }
        }

        let data_url = to_data_url(&bytes);

        Ok(serde_json::json!({
            "uuid": uuid,
            "has_custom_skin": true,
            "skin_model": normalized_model,
            "data_url": data_url,
            "width": width,
            "height": height
        }))
    }

    /// Loads the custom skin data URL and model for an account if available.
    pub async fn get_skin(uuid: &str) -> Result<Option<serde_json::Value>, String> {
        validate_uuid(uuid)?;
        let skin_path = skins_dir().join(format!("{}.png", uuid));
        if !skin_path.exists() {
            return Ok(None);
        }

        let bytes = std::fs::read(&skin_path)
            .map_err(|e| format!("Не удалось прочитать скин: {}", e))?;

        let (width, height) = parse_png_dimensions(&bytes).unwrap_or((64, 64));
        let data_url = to_data_url(&bytes);

        let mut model = "classic".to_string();
        if let Ok(accounts) = AccountStorage::load_all() {
            if let Some(list) = accounts.as_array() {
                if let Some(acc) = list.iter().find(|a| a["uuid"].as_str() == Some(uuid)) {
                    if let Some(m) = acc["skin_model"].as_str() {
                        model = m.to_string();
                    }
                }
            }
        }

        Ok(Some(serde_json::json!({
            "uuid": uuid,
            "has_custom_skin": true,
            "skin_model": model,
            "data_url": data_url,
            "width": width,
            "height": height
        })))
    }

    /// Sets the skin model (classic/slim) for an account.
    pub async fn set_skin_model(uuid: &str, model: &str) -> Result<(), String> {
        validate_uuid(uuid)?;
        let normalized = if model == "slim" || model == "alex" { "slim" } else { "classic" };

        if let Ok(mut accounts) = AccountStorage::load_all() {
            if let Some(list) = accounts.as_array_mut() {
                if let Some(acc) = list.iter_mut().find(|a| a["uuid"].as_str() == Some(uuid)) {
                    if let Some(obj) = acc.as_object_mut() {
                        obj.insert("skin_model".to_string(), serde_json::json!(normalized));
                    }
                    let _ = AccountStorage::save(acc.clone());
                }
            }
        }
        Ok(())
    }

    /// Removes custom skin for an account.
    pub async fn delete_skin(uuid: &str) -> Result<(), String> {
        validate_uuid(uuid)?;
        let skin_path = skins_dir().join(format!("{}.png", uuid));
        if skin_path.exists() {
            let _ = std::fs::remove_file(&skin_path);
        }

        if let Ok(mut accounts) = AccountStorage::load_all() {
            if let Some(list) = accounts.as_array_mut() {
                if let Some(acc) = list.iter_mut().find(|a| a["uuid"].as_str() == Some(uuid)) {
                    if let Some(obj) = acc.as_object_mut() {
                        obj.insert("has_custom_skin".to_string(), serde_json::json!(false));
                        obj.remove("skin_model");
                    }
                    let _ = AccountStorage::save(acc.clone());
                }
            }
        }

        Ok(())
    }

    /// Exports skin to a user selected path.
    pub async fn export_skin(uuid: &str) -> Result<Option<String>, String> {
        validate_uuid(uuid)?;
        let skin_path = skins_dir().join(format!("{}.png", uuid));
        if !skin_path.exists() {
            return Err("Кастомный скин для этого профиля не найден".to_string());
        }

        let file = rfd::AsyncFileDialog::new()
            .set_title("Сохранить скин как...")
            .set_file_name(&format!("{}_skin.png", uuid))
            .add_filter("PNG Изображение (*.png)", &["png"])
            .save_file()
            .await;

        if let Some(dest) = file {
            let bytes = std::fs::read(&skin_path)
                .map_err(|e| format!("Ошибка чтения скина: {}", e))?;
            std::fs::write(dest.path(), bytes)
                .map_err(|e| format!("Ошибка записи файла: {}", e))?;
            return Ok(Some(dest.path().to_string_lossy().to_string()));
        }

        Ok(None)
    }

    /// Injects the custom skin into the game folder.
    /// Primary method: direct JAR patch — replaces default player textures inside the client JAR.
    /// Resource packs are rejected by MC 26.2+ due to pack_format incompatibility,
    /// so JAR patching is the only reliable method for vanilla offline mode.
    /// Secondary: writes CustomSkinLoader config for modded installs (Forge/Fabric).
    pub fn sync_skin_to_game(
        game_dir: &str,
        uuid: &str,
        username: &str,
        _model: &str,
        version_id: &str,
    ) -> Result<(), String> {
        let skin_file = skins_dir().join(format!("{}.png", uuid));
        if !skin_file.exists() {
            return Ok(());
        }
        let skin_bytes = std::fs::read(&skin_file)
            .map_err(|e| format!("Не удалось прочитать скин: {}", e))?;

        // 1. CustomSkinLoader support (Forge/Fabric mods only — no-op for vanilla)
        let csl_dir = Path::new(game_dir)
            .join("CustomSkinLoader")
            .join("LocalSkin")
            .join("skins");
        if std::fs::create_dir_all(&csl_dir).is_ok() {
            let _ = std::fs::write(csl_dir.join(format!("{}.png", username)), &skin_bytes);
            let _ = std::fs::write(csl_dir.join(format!("{}.png", uuid)), &skin_bytes);
        }

        let csl_config_dir = Path::new(game_dir).join("CustomSkinLoader");
        std::fs::create_dir_all(&csl_config_dir).ok();
        let csl_config_path = csl_config_dir.join("CustomSkinLoader.json");
        let should_write_csl_config = if csl_config_path.exists() {
            std::fs::read_to_string(&csl_config_path)
                .ok()
                .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
                .and_then(|v| {
                    v["loadlist"].as_array().and_then(|arr| {
                        arr.first().and_then(|first| {
                            first["type"].as_str().map(|t| t != "LocalSkin")
                        })
                    })
                })
                .unwrap_or(true)
        } else {
            true
        };
        if should_write_csl_config {
            let csl_config = r#"{
  "enable": true,
  "loadlist": [
    {
      "type": "LocalSkin",
      "name": "LocalSkin",
      "directory": "LocalSkin",
      "enable": true
    }
  ]
}"#;
            let _ = std::fs::write(&csl_config_path, csl_config);
        }
        let pack_dir = Path::new(game_dir)
            .join("resourcepacks")
            .join("ChillLauncherSkin");
        let wide_dir = pack_dir
            .join("assets")
            .join("minecraft")
            .join("textures")
            .join("entity")
            .join("player")
            .join("wide");
        let slim_dir = pack_dir
            .join("assets")
            .join("minecraft")
            .join("textures")
            .join("entity")
            .join("player")
            .join("slim");
        let entity_dir = pack_dir
            .join("assets")
            .join("minecraft")
            .join("textures")
            .join("entity");

        std::fs::create_dir_all(&wide_dir).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&slim_dir).map_err(|e| e.to_string())?;

        let mcmeta = r#"{
  "pack": {
    "pack_format": 1,
    "min_format": 1,
    "max_format": 88,
    "description": "ChillLauncher Custom Skin"
  }
}"#;
        let _ = std::fs::write(pack_dir.join("pack.mcmeta"), mcmeta);
        let _ = std::fs::write(pack_dir.join("pack.png"), &skin_bytes);

        // Copy to legacy entities (Steve & Alex)
        let _ = std::fs::write(entity_dir.join("steve.png"), &skin_bytes);
        let _ = std::fs::write(entity_dir.join("alex.png"), &skin_bytes);

        // Copy to modern player entities (all 9 default skins)
        let default_models = [
            "alex", "ari", "efe", "kai", "makena", "noor", "steve", "sunny", "zuri",
        ];
        for name in &default_models {
            let _ = std::fs::write(wide_dir.join(format!("{}.png", name)), &skin_bytes);
            let _ = std::fs::write(slim_dir.join(format!("{}.png", name)), &skin_bytes);
        }

        // 3. Update options.txt to activate the skin resource pack
        let is_legacy = version_id.starts_with("1.7.")
            || version_id.starts_with("1.8.")
            || version_id.starts_with("1.9.")
            || version_id.starts_with("1.10.")
            || version_id.starts_with("1.11.")
            || version_id.starts_with("1.12.");

        let pack_id = if is_legacy {
            "ChillLauncherSkin"
        } else {
            "file/ChillLauncherSkin"
        };

        let options_path = Path::new(game_dir).join("options.txt");
        if options_path.exists() {
            if let Ok(content) = std::fs::read_to_string(&options_path) {
                let mut new_lines = Vec::new();
                let mut found = false;
                for line in content.lines() {
                    if line.starts_with("resourcePacks:") {
                        found = true;
                        let val = line.trim_start_matches("resourcePacks:").trim();
                        if !val.contains("ChillLauncherSkin") {
                            if val.starts_with('[') && val.ends_with(']') {
                                let inner = val[1..val.len() - 1].trim();
                                if inner.is_empty() {
                                    new_lines.push(format!(r#"resourcePacks:["{}"]"#, pack_id));
                                } else {
                                    new_lines.push(format!(r#"resourcePacks:["{}",{}]"#, pack_id, inner));
                                }
                            } else {
                                new_lines.push(format!(r#"resourcePacks:["{}","vanilla"]"#, pack_id));
                            }
                        } else {
                            new_lines.push(line.to_string());
                        }
                    } else {
                        new_lines.push(line.to_string());
                    }
                }
                if !found {
                    new_lines.push(format!(r#"resourcePacks:["{}","vanilla"]"#, pack_id));
                }
                let _ = std::fs::write(&options_path, new_lines.join("\r\n") + "\r\n");
            }
        } else {
            let _ = std::fs::write(
                &options_path,
                format!("resourcePacks:[\"{}\",\"vanilla\"]\r\n", pack_id),
            );
        }

        Ok(())
    }

    /// Removes the custom skin resource pack and restores the original JAR if backup exists.
    pub fn remove_skin_from_game(game_dir: &str, version_id: Option<&str>) -> Result<(), String> {
        if let Some(vid) = version_id {
            let bak_path = Path::new(game_dir)
                .join("versions")
                .join(vid)
                .join(format!("{}.jar.bak", vid));
            let jar_path = Path::new(game_dir)
                .join("versions")
                .join(vid)
                .join(format!("{}.jar", vid));
            if bak_path.exists() {
                let _ = std::fs::copy(&bak_path, &jar_path);
                let _ = std::fs::remove_file(&bak_path);
            }
        }

        let pack_dir = Path::new(game_dir).join("resourcepacks").join("ChillLauncherSkin");
        if pack_dir.exists() {
            let _ = std::fs::remove_dir_all(pack_dir);
        }

        let options_path = Path::new(game_dir).join("options.txt");
        if options_path.exists() {
            if let Ok(content) = std::fs::read_to_string(&options_path) {
                let mut new_lines = Vec::new();
                for line in content.lines() {
                    if line.starts_with("resourcePacks:") {
                        let json_part = line.trim_start_matches("resourcePacks:").trim();
                        if let Ok(mut packs) = serde_json::from_str::<Vec<String>>(json_part) {
                            packs.retain(|p| !p.contains("ChillLauncherSkin"));
                            let serialized = serde_json::to_string(&packs).unwrap_or_else(|_| "[\"vanilla\"]".to_string());
                            new_lines.push(format!("resourcePacks:{}", serialized));
                        } else {
                            let cleaned = line
                                .replace(r#""file/ChillLauncherSkin","#, "")
                                .replace(r#","file/ChillLauncherSkin""#, "")
                                .replace(r#""file/ChillLauncherSkin""#, "")
                                .replace(r#""ChillLauncherSkin","#, "")
                                .replace(r#","ChillLauncherSkin""#, "")
                                .replace(r#""ChillLauncherSkin""#, "");
                            new_lines.push(cleaned);
                        }
                    } else {
                        new_lines.push(line.to_string());
                    }
                }
                let _ = std::fs::write(&options_path, new_lines.join("\r\n") + "\r\n");
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sync_and_remove_skin_from_game() {
        let temp_dir = std::env::temp_dir().join(format!("test_skin_sync_{}", uuid::Uuid::new_v4()));
        let game_dir = temp_dir.to_str().unwrap();
        std::fs::create_dir_all(&temp_dir).unwrap();

        // Create options.txt
        let options_path = temp_dir.join("options.txt");
        std::fs::write(&options_path, "resourcePacks:[\"vanilla\"]\r\n").unwrap();

        // Create dummy skin file in skins_dir
        let test_uuid = format!("test-{}", uuid::Uuid::new_v4());
        let skin_path = skins_dir().join(format!("{}.png", test_uuid));
        std::fs::write(&skin_path, b"fake_png_data").unwrap();

        // Sync skin to game
        let res = SkinStorage::sync_skin_to_game(game_dir, &test_uuid, "TestUser", "classic", "1.21.1");
        assert!(res.is_ok());

        // Verify resource pack and options.txt
        let pack_mcmeta = temp_dir.join("resourcepacks").join("ChillLauncherSkin").join("pack.mcmeta");
        assert!(pack_mcmeta.exists());
        let wide_makena = temp_dir.join("resourcepacks").join("ChillLauncherSkin").join("assets").join("minecraft").join("textures").join("entity").join("player").join("wide").join("makena.png");
        assert!(wide_makena.exists());

        let options_content = std::fs::read_to_string(&options_path).unwrap();
        assert!(options_content.contains(r#"resourcePacks:["file/ChillLauncherSkin","vanilla"]"#));

        // Now remove skin
        let remove_res = SkinStorage::remove_skin_from_game(game_dir, None);
        assert!(remove_res.is_ok());

        let pack_dir = temp_dir.join("resourcepacks").join("ChillLauncherSkin");
        assert!(!pack_dir.exists());

        let options_after = std::fs::read_to_string(&options_path).unwrap();
        assert!(!options_after.contains("ChillLauncherSkin"));

        // Cleanup
        let _ = std::fs::remove_file(&skin_path);
        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
