//! Общие правила установщика CL и ChillServer. Здесь нет Tauri, ОС и сетевого клиента.
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Digest;
use std::str::FromStr;

pub mod files;
pub const MC_INDEX: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
pub const JAVA_INDEX:&str="https://piston-meta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json";
pub const JAR_LIMIT: u64 = 160 * 1024 * 1024;
pub const AGENT: &str = concat!("ChillServer/", env!("CARGO_PKG_VERSION"), " (https://github.com/ChillPaiper/ChillLauncher)");

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    #[default]
    Paper,
    Purpur,
    Vanilla,
}
impl FromStr for Engine {
    type Err = anyhow::Error;
    fn from_str(v: &str) -> Result<Self> {
        Ok(match v {
            "paper" => Self::Paper,
            "purpur" => Self::Purpur,
            "vanilla" => Self::Vanilla,
            _ => bail!("Допустимые ядра: paper, purpur, vanilla"),
        })
    }
}
impl Engine {
    pub fn name(self) -> &'static str {
        match self {
            Self::Paper => "paper",
            Self::Purpur => "purpur",
            Self::Vanilla => "vanilla",
        }
    }
    pub fn heap(self) -> u32 {
        if self == Self::Vanilla {
            2048
        } else {
            1536
        }
    }
    pub fn index(self) -> &'static str {
        match self {
            Self::Paper => "https://fill.papermc.io/v3/projects/paper",
            Self::Purpur => "https://api.purpurmc.org/v2/purpur/",
            Self::Vanilla => MC_INDEX,
        }
    }
    pub fn catalog_url(self, version: &str) -> Result<String> {
        validate_version(version)?;
        Ok(match self {
            Self::Paper => format!("{}/versions/{version}/builds", self.index()),
            Self::Purpur => format!("{}{version}/latest", self.index()),
            Self::Vanilla => self.index().into(),
        })
    }
    pub fn versions(self, index: &Value) -> Result<Vec<String>> {
        let versions = &index["versions"];
        let mut out: Vec<_> = match self {
            Self::Paper => versions
                .as_object()
                .context("Paper: нет групп версий")?
                .values()
                .flat_map(|x| x.as_array().into_iter().flatten())
                .filter_map(Value::as_str)
                .collect(),
            Self::Purpur => versions
                .as_array()
                .context("Purpur: нет версий")?
                .iter()
                .filter_map(Value::as_str)
                .collect(),
            Self::Vanilla => versions
                .as_array()
                .context("Mojang: нет версий")?
                .iter()
                .filter(|v| v["type"] == "release")
                .filter_map(|v| v["id"].as_str())
                .collect(),
        };
        out.retain(|v| validate_version(v).is_ok());
        out.sort_by_cached_key(|s| {
            std::cmp::Reverse(
                s.split('.')
                    .map(|n| n.parse::<u32>().unwrap_or_default())
                    .collect::<Vec<_>>(),
            )
        });
        out.dedup();
        ensure!(!out.is_empty(), "Нет доступных стабильных версий");
        Ok(out.into_iter().map(str::to_string).collect())
    }
    /// Для Vanilla input — проверенный JSON конкретной версии Mojang.
    pub fn jar(self, version: &str, input: &Value) -> Result<Artifact> {
        validate_version(version)?;
        let file = match self {
            Self::Vanilla => {
                ensure!(
                    input["id"] == version && input["type"] == "release",
                    "Другой выпуск Minecraft"
                );
                let jar = Artifact::mojang(&input["downloads"]["server"], JAR_LIMIT)?;
                ensure!(
                    jar.url.starts_with("https://piston-data.mojang.com/"),
                    "Неизвестный источник server.jar"
                );
                jar
            }
            Self::Paper => {
                let build = input
                    .as_array()
                    .context("Неверный список сборок Paper")?
                    .iter()
                    .filter(|b| b["channel"] == "STABLE")
                    .max_by_key(|b| b["id"].as_u64())
                    .context("Нет стабильной сборки Paper")?;
                let jar = &build["downloads"]["server:default"];
                let url = field(jar, "url")?;
                ensure!(
                    url.starts_with("https://fill-data.papermc.io/")
                        || url.starts_with("https://fill.papermc.io/"),
                    "Неизвестный источник Paper"
                );
                Artifact {
                    url,
                    bytes: Some(jar["size"].as_u64().context("Нет размера Paper")?),
                    hash: Checksum::Sha256(field(&jar["checksums"], "sha256")?),
                }
            }
            Self::Purpur => {
                ensure!(
                    input["project"] == "purpur"
                        && input["version"] == version
                        && input["result"] == "SUCCESS",
                    "Не найдена сборка Purpur"
                );
                let build = field(input, "build")?.parse::<u64>()?;
                // API Purpur публикует MD5. Фиксируем номер сборки, после загрузки сохраняем также SHA-256.
                Artifact {
                    url: format!("{}{version}/{build}/download", self.index()),
                    bytes: None,
                    hash: Checksum::Md5(field(input, "md5")?),
                }
            }
        };
        file.validate(JAR_LIMIT)?;
        Ok(file)
    }
}

pub fn validate_name(name: &str) -> Result<()> {
    ensure!(
        (1..=32).contains(&name.len())
            && name.as_bytes()[0].is_ascii_lowercase()
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-')),
        "Имя сервера должно соответствовать [a-z][a-z0-9_-]{{0,31}}"
    );
    let device = matches!(name, "con" | "prn" | "aux" | "nul")
        || (name.len() == 4
            && matches!(&name[..3], "com" | "lpt")
            && matches!(name.as_bytes()[3], b'1'..=b'9'));
    ensure!(!device, "Зарезервированное имя Windows");
    Ok(())
}
pub fn validate_version(v: &str) -> Result<()> {
    ensure!(
        (1..=40).contains(&v.len())
            && v.split('.')
                .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())),
        "Ожидается стабильная версия вида 1.21.11 или 26.1"
    );
    Ok(())
}
fn field(v: &Value, key: &str) -> Result<String> {
    Ok(v[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .with_context(|| format!("В метаданных нет поля {key}"))?
        .to_owned())
}
pub fn release(index: &Value, version: &str) -> Result<Artifact> {
    validate_version(version)?;
    let v = index["versions"]
        .as_array()
        .context("Неверный индекс Mojang")?
        .iter()
        .find(|x| x["type"] == "release" && x["id"] == version)
        .context("Релиз отсутствует в официальном каталоге Mojang")?;
    let a = Artifact {
        url: field(v, "url")?,
        bytes: None,
        hash: Checksum::Sha1(field(v, "sha1")?),
    };
    ensure!(
        a.url.starts_with("https://piston-meta.mojang.com/"),
        "Неверный хост метаданных Minecraft"
    );
    a.validate(8 << 20)?;
    Ok(a)
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Checksum {
    Sha1(String),
    Sha256(String),
    Md5(String),
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Artifact {
    pub url: String,
    pub bytes: Option<u64>,
    pub hash: Checksum,
}
impl Artifact {
    pub fn mojang(data: &Value, limit: u64) -> Result<Self> {
        let url = field(data, "url")?;
        ensure!(
            url.starts_with("https://piston-data.mojang.com/")
                || url.starts_with("https://piston-meta.mojang.com/"),
            "Неизвестный источник Mojang"
        );
        let file = Self {
            url,
            bytes: Some(data["size"].as_u64().context("Нет размера файла Mojang")?),
            hash: Checksum::Sha1(field(data, "sha1")?),
        };
        file.validate(limit)?;
        Ok(file)
    }
    pub fn validate(&self, limit: u64) -> Result<()> {
        ensure!(
            self.url.len() <= 2048
                && self
                    .url
                    .bytes()
                    .all(|b| b.is_ascii_graphic() && !matches!(b, b'\\' | b'"' | b'#')),
            "Неверный адрес файла"
        );
        ensure!(
            self.bytes.is_none_or(|b| b > 0 && b <= limit),
            "Недопустимый размер файла"
        );
        let (hash, n) = match &self.hash {
            Checksum::Sha1(h) => (h, 40),
            Checksum::Sha256(h) => (h, 64),
            Checksum::Md5(h) => (h, 32),
        };
        ensure!(
            hash.len() == n && hash.bytes().all(|b| b.is_ascii_hexdigit()),
            "Неверная контрольная сумма в каталоге"
        );
        Ok(())
    }
    pub fn verify(&self, data: &[u8]) -> Result<()> {
        ensure!(
            self.bytes.is_none_or(|n| n == data.len() as u64),
            "Размер загрузки отличается от заявленного"
        );
        let (actual, expected) = match &self.hash {
            Checksum::Sha1(h) => (hex::encode(sha1::Sha1::digest(data)), h),
            Checksum::Sha256(h) => (hex::encode(sha2::Sha256::digest(data)), h),
            Checksum::Md5(h) => (hex::encode(md5::Md5::digest(data)), h),
        };
        ensure!(
            actual.eq_ignore_ascii_case(expected),
            "Контрольная сумма файла не совпала"
        );
        Ok(())
    }
    pub fn verify_jar(&self, data: &[u8]) -> Result<()> {
        ensure!(
            data.starts_with(b"PK\x03\x04") && (100_000..=JAR_LIMIT).contains(&(data.len() as u64)),
            "Некорректный JAR"
        );
        self.verify(data)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn portable_names() {
        for n in ["test1", "a", "one_1-x", "abc-", "com10", &"a".repeat(32)] {
            validate_name(n).unwrap()
        }
        for n in [
            "",
            "9test",
            "-a",
            "_a",
            "Альфа",
            "A",
            "a/b",
            "a\\b",
            "a..",
            "a b",
            "x\0",
            "con",
            "nul",
            "aux",
            "com1",
            "lpt9",
            "prn",
            &"a".repeat(33),
        ] {
            assert!(validate_name(n).is_err(), "{n}")
        }
    }
    #[test]
    fn vanilla_checks_hash_length_host_and_version() {
        let mut bytes = vec![5; 110000];
        bytes[..4].copy_from_slice(b"PK\x03\x04");
        let mut info = json!({"id":"1.21.11","type":"release","downloads":{"server":{"size":bytes.len(),"url":"https://piston-data.mojang.com/v1/x","sha1":hex::encode(sha1::Sha1::digest(&bytes))}}});
        let a = Engine::Vanilla.jar("1.21.11", &info).unwrap();
        a.verify_jar(&bytes).unwrap();
        assert!(a.verify_jar(&bytes[..100001]).is_err());
        bytes[555] ^= 1;
        assert!(a.verify_jar(&bytes).is_err());
        assert!(Engine::Vanilla.jar("1.21.1", &info).is_err());
        for v in [
            "https://piston-data.mojang.com.evil.example/a",
            "https://piston-data.mojang.com@evil.example/a",
            "file:///tmp/jar",
        ] {
            info["downloads"]["server"]["url"] = json!(v);
            assert!(Engine::Vanilla.jar("1.21.11", &info).is_err());
        }
    }
    #[test]
    fn filter_release() {
        let v = json!({"versions":[{"id":"1.21.8","type":"release"},{"id":"26.2","type":"release"},{"id":"1.21.11","type":"release"},{"id":"26.3","type":"snapshot"}]});
        assert_eq!(
            Engine::Vanilla.versions(&v).unwrap(),
            ["26.2", "1.21.11", "1.21.8"]
        );
        assert!(validate_version("1.21/../x").is_err());
        assert!(validate_version("1..21").is_err());
    }
}
/// UUID OfflinePlayer в Java использует сырые байты без namespace UUID.
pub fn offline_id(name: &str) -> String {
    let mut bytes = md5::Md5::digest(format!("OfflinePlayer:{name}"));
    bytes[6] = (bytes[6] & 0x0f) | 0x30;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    hex::encode(bytes)
}
pub mod profile;
pub mod ssh;
