use chill_core::{Artifact, Checksum, Engine};
use chillserver::{
    download::{install, Installed},
    model::{save_json, Server},
};
use sha2::{Digest, Sha256};
use std::fs;

#[test]
fn second_world_uses_the_same_validated_jar_without_a_network() {
    let temp = tempfile::tempdir().unwrap();
    let r = temp.path();
    fs::create_dir(r.join("jars")).unwrap();
    let make = |name: &str| {
        let s = Server::new(
            name.into(),
            Engine::Paper,
            "1.21.11".into(),
            &Default::default(),
        )
        .unwrap();
        s.save(r).unwrap();
        s
    };
    let first = make("test1");
    let second = make("nya1");
    let mut bytes = vec![0; 110_000];
    bytes[..4].copy_from_slice(b"PK\x03\x04");
    let hash = hex::encode(Sha256::digest(&bytes));
    let jar = r.join("jars").join(format!("{hash}.jar"));
    fs::write(&jar, &bytes).unwrap();
    let i = Installed {
        engine: Engine::Paper,
        version: first.version.clone(),
        java_major: 21,
        sha256: hash.clone(),
        source: Artifact {
            url: "https://fill-data.papermc.io/test.jar".into(),
            bytes: Some(bytes.len() as u64),
            hash: Checksum::Sha256(hash.clone()),
        },
    };
    save_json(&first.dir(r).join("installation.json"), &i).unwrap();
    fs::create_dir(first.data(r)).unwrap();
    fs::write(first.data(r).join("private-world"), b"private").unwrap();
    assert_eq!(install(r, &second).unwrap().sha256, hash);
    assert_ne!(first.server_id, second.server_id);
    assert!(!second.data(r).exists());
    assert!(!second.eula_accepted);
    bytes[800] ^= 1;
    fs::write(jar, bytes).unwrap();
    assert!(install(r, &second).is_err());
}
