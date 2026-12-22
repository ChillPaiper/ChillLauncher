//! Shared schema for the local IPC boundary and server RPC.
use serde::Deserialize;
use uuid::Uuid;
use crate::ssh::{FILE_CHUNK,FILE_LIMIT};

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
pub enum Request {
    List {
        path: String,
        #[serde(default)]
        offset: usize,
    },
    Read {
        path: String,
    },
    Save {
        path: String,
        text: String,
        revision: String,
    },
    Rename {
        path: String,
        destination: String,
        revision: String,
    },
    Delete {
        path: String,
        revision: String,
        confirm: bool,
    },
    Mkdir {
        path: String,
    },
    Upload {
        path: String,
        transfer: Uuid,
        offset: u64,
        size: u64,
        data: String,
    },
    Download {
        path: String,
        offset: u64,
        revision: Option<String>,
        #[serde(default)]
        size: u64,
    },
}

pub fn component(name: &str) -> bool {
    !matches!(name, "" | "." | ".." | ".chillserver")
        && name.len() <= 255
        && !name.contains(['/', '\\', ':'])
        && !name.chars().any(char::is_control)
}
pub fn valid(path: &str) -> bool {
    path.len() <= 4096 && path.split('/').all(component)
}
pub fn editable(path: &str) -> bool {
    !matches!(path, "eula.txt" | "whitelist.json")
}

impl Request {
    pub fn parse(input:&serde_json::Value)->Result<Self,&'static str>{
        let r=Self::deserialize(input).map_err(|_|"Проверь параметры операции с файлами")?;
        let path=input["path"].as_str().ok_or("Не указан путь")?;
        if !(valid(path) || (path.is_empty() && matches!(r,Self::List{..}))) {
            return Err("Некорректный путь в каталоге сервера");
        }
        let rev=|s:&str| !s.is_empty() && s.len()<=160 && s.bytes().all(|c|c.is_ascii_hexdigit() || matches!(c,b'-'|b':'));
        let ok=match &r {
            Self::List{offset,..} => *offset<=100_000,
            Self::Read{..} => true,
            Self::Save{text,revision,..} => editable(path) && text.len()<=128*1024 && !text.contains('\0') && (revision.is_empty()||rev(revision)),
            Self::Rename{destination,revision,..}=>editable(path)&&valid(destination)&&editable(destination)&&rev(revision),
            Self::Delete{confirm,revision,..}=>editable(path)&&*confirm&&rev(revision),
            Self::Mkdir{..}=>editable(path),
            Self::Upload{offset,size,data,transfer,..}=>editable(path)&&!transfer.is_nil()&&offset<=size&&*size<=FILE_LIMIT&&data.len()<=FILE_CHUNK.div_ceil(3)*4,
            Self::Download{offset,size,revision,..}=>offset<=size&&*size<=FILE_LIMIT&&(*offset==0 || revision.as_deref().is_some_and(rev)),
        };
        if !ok{return Err("Некорректные параметры операции с файлами")}
        Ok(r)
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    use serde_json::json;
    #[test]
    fn rejects_invalid_file_requests(){
        assert!(Request::parse(&json!({"op":"list","path":""})).is_ok());
        assert!(Request::parse(&json!({"op":"read","path":"logs/latest.log"})).is_ok());
        for v in [json!({"op":"list","path":"../other"}),json!({"op":"read","path":"x","extra":true}),
             json!({"op":"save","path":"eula.txt","revision":"","text":"x"}),
             json!({"op":"delete","path":"data","revision":"a","confirm":false})]{
             assert!(Request::parse(&v).is_err());
        }
    }
}
