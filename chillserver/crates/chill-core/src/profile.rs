//! Подпись не заменяет сверку ключа с владельцем. Произвольные URL, каталоги и JVM-аргументы здесь недопустимы.
use crate::{validate_name, validate_version, Engine};
use anyhow::{ensure, Context, Result};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub schema: u8,
    pub server_id: String,
    pub name: String,
    pub minecraft: String,
    pub engine: Engine,
    pub online_mode: bool,
    pub port: u16,
    pub mods: Vec<ModFile>,
}
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct ModFile {
    pub source: String,
    pub project: String,
    pub file: String,
    pub sha256: String,
}
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Signed {
    pub profile: Profile,
    pub key: String,
    pub signature: String,
}
impl Profile {
    fn payload(&self) -> Result<Vec<u8>> {
        validate_version(&self.minecraft)?;
        validate_name(&self.name)?;
        ensure!(
            self.schema == 1
                && self.port >= 1024
                && self.server_id.len() == 32
                && self.server_id.bytes().all(|b| b.is_ascii_hexdigit()),
            "Неверное описание сервера"
        );
        ensure!(self.mods.len() <= 1024, "Слишком много модов");
        for m in &self.mods {
            ensure!(
                matches!(m.source.as_str(), "modrinth" | "curseforge")
                    && m.sha256.len() == 64
                    && m.sha256.bytes().all(|b| b.is_ascii_hexdigit()),
                "Некорректное описание мода"
            );
            for id in [&m.project, &m.file] {
                ensure!(
                    (1..=64).contains(&id.len())
                        && id
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
                    "Запрещённый идентификатор мода"
                )
            }
        }
        let mut bytes = b"ChillServer profile v1\0".to_vec();
        serde_json::to_writer(&mut bytes, self)?;
        Ok(bytes)
    }
    pub fn sign(self, seed: &[u8; 32]) -> Result<Signed> {
        let key = SigningKey::from_bytes(seed);
        let sig = key.sign(&self.payload()?);
        Ok(Signed {
            profile: self,
            signature: hex::encode(sig.to_bytes()),
            key: hex::encode(key.verifying_key().as_bytes()),
        })
    }
}
impl Signed {
    pub fn verify(&self) -> Result<String> {
        let bytes: [u8; 32] = hex::decode(&self.key)?
            .try_into()
            .ok()
            .context("Неверная длина ключа")?;
        let key = VerifyingKey::from_bytes(&bytes)?;
        let sig = Signature::from_slice(&hex::decode(&self.signature)?)?;
        key.verify_strict(&self.profile.payload()?, &sig)
            .context("Подпись ChillServer недействительна")?;
        Ok(hex::encode(Sha256::digest(bytes)))
    }
}
#[test]
fn signed_files_and_world_identity() {
    let p = Profile {
        schema: 1,
        server_id: "a".repeat(32),
        name: "test1".into(),
        minecraft: "1.21.11".into(),
        port: 25565,
        engine: Engine::Paper,
        online_mode: false,
        mods: vec![ModFile {
            source: "modrinth".into(),
            project: "x".into(),
            file: "v1".into(),
            sha256: "f".repeat(64),
        }],
    };
    let mut sig = p.sign(&[3; 32]).unwrap();
    assert!(sig.verify().is_ok());
    sig.profile.mods[0].file = "v2".into();
    assert!(sig.verify().is_err());
    sig.profile.mods[0].file = "../v1".into();
    assert!(sig.profile.sign(&[3; 32]).is_err());
}
