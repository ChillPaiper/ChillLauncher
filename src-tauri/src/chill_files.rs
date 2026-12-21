//! File transfers are initiated by native dialogs. Local filesystem paths
//! never cross the WebView boundary and never become SSH command arguments.
use base64::{engine::general_purpose::STANDARD, Engine};
use chill_core::ssh::{FILE_CHUNK, FILE_LIMIT};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

struct Server {
    host: String,
    name: String,
    id: String,
}
impl Server {
    async fn request(&self, mut params: Value) -> Result<Value, String> {
        params["server_id"] = json!(self.id);
        crate::chillserver::chill_manage(
            self.host.clone(),
            "files".into(),
            self.name.clone(),
            Uuid::new_v4().to_string(),
            Some(params),
            None,
            None,
        )
        .await
    }
}

fn local_error(error: std::io::Error) -> String {
    format!("Ошибка файла на компьютере. {error}")
}

#[tauri::command]
pub(crate) async fn chill_file_upload(
    host: String,
    name: String,
    server_id: String,
    path: String,
) -> Result<Option<Value>, String> {
    let Some(source) = rfd::AsyncFileDialog::new()
        .set_title("Загрузить на сервер")
        .pick_file()
        .await
    else {
        return Ok(None);
    };
    let filename = source
        .path()
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.contains(['/', '\\', ':']) && !s.chars().any(char::is_control))
        .ok_or("Недопустимое имя файла")?;
    let destination = if path.is_empty() {
        filename.to_owned()
    } else {
        format!("{path}/{filename}")
    };
    let meta = tokio::fs::symlink_metadata(source.path())
        .await
        .map_err(local_error)?;
    if !meta.is_file() || meta.len() > FILE_LIMIT {
        return Err("Для загрузки выбери обычный файл до 64 МиБ".into());
    }
    let size = meta.len();
    let mut file = tokio::fs::File::open(source.path())
        .await
        .map_err(local_error)?;
    let server = Server {
        host,
        name,
        id: server_id,
    };
    let transfer = Uuid::new_v4().to_string();
    let mut offset = 0u64;
    let mut buffer = vec![0; FILE_CHUNK];
    loop {
        let n = (size - offset).min(FILE_CHUNK as u64) as usize;
        file.read_exact(&mut buffer[..n])
            .await
            .map_err(local_error)?;
        let current = file.metadata().await.map_err(local_error)?;
        if current.len() != size || current.modified().ok() != meta.modified().ok() {
            return Err("Во время загрузки файл изменился. Повтори загрузку".into());
        }
        let result = server
            .request(json!({
                "op":"upload", "path":destination, "transfer":transfer, "offset":offset,
                "size":size,"data":STANDARD.encode(&buffer[..n])
            }))
            .await?;
        if result["ok"] != true {
            return Err("Сервер не подтвердил загрузку".into());
        }
        offset += n as u64;
        if offset == size {
            return Ok(Some(json!({"name":filename,"bytes":size})));
        }
    }
}

fn suggested_name(filename: &str) -> &str {
    // Don't let a remote name select a local directory, device or NTFS stream.
    let stem = filename
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    if filename.is_empty()
        || filename.ends_with(['.', ' '])
        || filename.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        || filename.chars().any(char::is_control)
        || matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        )
        || ((stem.starts_with("COM") || stem.starts_with("LPT")) && stem.chars().count() == 4)
    {
        "download.bin"
    } else {
        filename
    }
}

#[tauri::command]
pub(crate) async fn chill_file_download(
    host: String,
    name: String,
    server_id: String,
    path: String,
) -> Result<Option<Value>, String> {
    let filename = suggested_name(path.rsplit('/').next().unwrap_or_default());
    let Some(dest) = rfd::AsyncFileDialog::new()
        .set_title("Скачать с сервера")
        .set_file_name(filename)
        .save_file()
        .await
    else {
        return Ok(None);
    };
    let directory = dest.path().parent().ok_or("Выбери папку для сохранения")?;
    let (file, tmp) = tempfile::NamedTempFile::new_in(directory)
        .map_err(local_error)?
        .into_parts();
    let mut file = tokio::fs::File::from_std(file);
    let server = Server {
        host,
        name,
        id: server_id,
    };
    let mut offset = 0u64;
    let mut size = 0u64;
    let mut revision = None::<String>;
    let invalid = "Некорректный ответ при скачивании. Попробуй ещё раз";
    loop {
        let reply = server
            .request(json!({
                "op":"download","path":path,"offset":offset,"revision":revision,"size":size
            }))
            .await?;
        let actual = reply["size"].as_u64().ok_or(invalid)?;
        let rev = reply["revision"].as_str().ok_or(invalid)?;
        if actual > FILE_LIMIT
            || (offset != 0 && (size != actual || revision.as_deref() != Some(rev)))
        {
            return Err(invalid.into());
        }
        size = actual;
        revision = Some(rev.to_owned());
        let bytes = STANDARD
            .decode(reply["data"].as_str().ok_or(invalid)?)
            .map_err(|_| invalid)?;
        if bytes.len() as u64 != (size - offset).min(FILE_CHUNK as u64) {
            return Err(invalid.into());
        }
        file.write_all(&bytes).await.map_err(local_error)?;
        offset += bytes.len() as u64;
        if offset == size {
            break;
        }
    }
    file.flush().await.map_err(local_error)?;
    file.sync_all().await.map_err(local_error)?;
    drop(file);
    tmp.persist(dest.path()).map_err(|e| local_error(e.error))?;
    Ok(Some(json!({"name":dest.file_name(),"bytes":size})))
}
