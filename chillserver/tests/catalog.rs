//! Реальные загрузки запускаются только явным cargo test --test catalog -- --ignored.
use chill_core::Engine;
use chillserver::{
    download,
    model::{Changes, Server},
};
#[test]
#[ignore = "загрузка JAR с официальных серверов"]
fn pinned_jars() {
    for engine in [Engine::Vanilla, Engine::Purpur, Engine::Paper] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::new(
            "test1".into(),
            engine,
            "1.21.11".into(),
            &Changes::default(),
        )
        .unwrap();
        server.save(dir.path()).unwrap();
        assert!(download::versions(engine)
            .unwrap()
            .iter()
            .any(|v| v == &server.version));
        let jar = download::install(dir.path(), &server).unwrap();
        assert_eq!(jar.java_major, 21);
        assert_eq!(
            download::install(dir.path(), &server).unwrap().sha256,
            jar.sha256
        );
        eprintln!("{engine:?}: {}", jar.sha256);
        assert!(!server.data(dir.path()).join("eula.txt").exists());
    }
}
#[test]
#[ignore = "загрузка Java в каталог приложения"]
fn java21() {
    let dir = tempfile::tempdir().unwrap();
    let path = download::java(dir.path(), 21).unwrap();
    assert!(path.is_file());
    assert_eq!(download::java(dir.path(), 21).unwrap(), path);
}
