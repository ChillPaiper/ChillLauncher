use serde_json::{json, Value};
use std::io::Write;
use std::process::{Command, Stdio};
use tempfile::{tempdir, TempDir};
use uuid::Uuid;
fn ctl(d: &TempDir) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_chillctl"));
    c.arg("--home")
        .arg(d.path())
        .arg("--json")
        .env_remove("CHILLSERVER_SOCKET");
    c
}
fn run(d: &TempDir, args: &[&str], ok: bool) -> Value {
    let result = ctl(d).args(args).output().unwrap();
    assert_eq!(
        ok,
        result.status.success(),
        "{:?}: {} {}",
        args,
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    if result.stdout.is_empty() {
        return Value::Null;
    }
    serde_json::from_slice(&result.stdout).unwrap()
}
fn rpc(d: &TempDir, op: Uuid, payload: Value) -> Value {
    let mut p = ctl(d)
        .arg("rpc")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(
        p.stdin.take().unwrap(),
        "{}",
        json!({"protocol":1,"operation_id":op,"request":payload})
    )
    .unwrap();
    serde_json::from_slice(&p.wait_with_output().unwrap().stdout).unwrap()
}
#[test]
fn command_sequence_no_network() {
    let d = tempdir().unwrap();
    let first = run(
        &d,
        &[
            "create",
            "test1",
            "--engine",
            "purpur",
            "--online-mode",
            "false",
        ],
        true,
    );
    let s = &first["result"]["server"];
    assert_eq!(s["settings"]["online_mode"], false);
    assert_eq!(s["settings"]["heap_mib"], 1536);
    run(&d, &["create", "test1"], false);
    run(&d, &["rename", "test1", "test_2-3"], true);
    run(
        &d,
        &[
            "set",
            "test_2-3",
            "--network",
            "rooms",
            "--coordinator-timeout",
            "120",
            "--heap",
            "2048",
        ],
        true,
    );
    run(&d, &["allow", "test_2-3", "Steve"], true);
    let status = run(&d, &["status", "test_2-3"], true);
    assert_eq!(status["result"]["server"]["server_id"], s["server_id"]);
    assert_eq!(
        status["result"]["server"]["settings"]["coordinator_timeout"],
        120
    );
    assert_eq!(
        status["result"]["server"]["settings"]["whitelist"],
        json!(["Steve"])
    );
    run(&d, &["allow", "test_2-3", "Steve\nop Evil"], false);
    run(&d, &["set", "test_2-3", "--engine", "vanilla"], false);
    run(&d, &["eula", "test_2-3"], false);
    run(&d, &["start", "test_2-3"], false);
    run(&d, &["backup", "test_2-3"], false);
    run(&d, &["invite", "test_2-3"], false);
    assert!(!d
        .path()
        .join("servers")
        .join(s["server_id"].as_str().unwrap())
        .join("data/eula.txt")
        .exists());
    run(&d, &["create", "nUL"], false);
}
#[test]
fn persisted_idempotency_and_rejected_fields() {
    let d = tempdir().unwrap();
    let id = Uuid::new_v4();
    let c = json!({"action":"create","name":"test1","engine":"vanilla","version":"1.21.11","settings":{"network":"local","online_mode":true}});
    let first = rpc(&d, id, c.clone());
    assert_eq!(first["ok"], true, "{first}");
    assert_eq!(first["result"]["server"]["settings"]["heap_mib"], 2048);
    assert_eq!(rpc(&d, id, c), first);
    assert_eq!(
        rpc(&d, id, json!({"action":"stop","name":"test1"}))["ok"],
        false
    );
    for command in [
        json!({"action":"start","name":"test1","extra_args":"abc"}),
        json!({"action":"exec","cmd":"foo"}),
        json!({"action":"set","name":"test1","settings":{"engine":"purpur"}}),
    ] {
        assert_eq!(rpc(&d, Uuid::new_v4(), command)["ok"], false);
    }
    assert_eq!(
        run(&d, &["list"], true)["result"].as_array().unwrap().len(),
        1
    )
}
#[test]
fn offline_profile_is_local() {
    let list = chillserver::download::whitelist(&["Steve".into()], false).unwrap();
    assert_eq!(list[0]["uuid"], "5627dd98-e6be-3c21-b8a8-e92344183641");
}

#[test]
fn human_terminal_and_legacy_settings() {
    let dir = tempdir().unwrap();
    let first = run(
        &dir,
        &[
            "create",
            "home_one",
            "--network",
            "local",
            "--whitelist",
            "Alex,Steve",
        ],
        true,
    );
    let id = first["result"]["server"]["server_id"].as_str().unwrap();
    let path = dir.path().join("servers").join(id).join("server.json");
    // Simulate the dev1 format in a directory that already contains a world.
    let mut old: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    old["settings"].as_object_mut().unwrap().remove("cpu");
    old["settings"].as_object_mut().unwrap().remove("lan_ip");
    old["settings"]
        .as_object_mut()
        .unwrap()
        .remove("whitelist_enabled");
    std::fs::write(&path, serde_json::to_vec_pretty(&old).unwrap()).unwrap();
    let normal = |args: &[&str]| {
        let r = Command::new(env!("CARGO_BIN_EXE_chillctl"))
            .arg("--home")
            .arg(dir.path())
            .args(args)
            .env_remove("CHILLSERVER_SOCKET")
            .output()
            .unwrap();
        assert!(
            r.status.success(),
            "{:?}: {}",
            args,
            String::from_utf8_lossy(&r.stderr)
        );
        let out = String::from_utf8(r.stdout).unwrap();
        assert!(
            !out.contains('{') && !out.contains("null") && !out.contains("server_id"),
            "{out}"
        );
        out
    };
    assert!(normal(&["status"]).contains("home_one"));
    let text = normal(&["status", "home_one"]);
    assert!(text.contains("Alex, Steve") && text.contains("Чанки") && text.contains("CPU авто"));
    let result = normal(&[
        "set",
        "home_one",
        "--cpu",
        "2",
        "--view-distance",
        "9",
        "--simulation-distance",
        "5",
        "--max-players",
        "4",
    ]);
    assert!(
        result.contains("CPU 2") && result.contains("обзор 9") && result.contains("симуляция 5")
    );
    let s = &run(&dir, &["status", "home_one"], true)["result"]["server"];
    assert_eq!(s["server_id"], id);
    assert_eq!(s["settings"]["cpu"], 2);
    assert_eq!(s["settings"]["whitelist_enabled"], true);
    assert_eq!(s["settings"]["whitelist"], json!(["Alex", "Steve"]));
    run(&dir, &["lan", "home_one", "--ip", "0.0.0.0"], false);
    run(&dir, &["lan", "home_one", "--ip", "192.0.2.2"], false);
    assert_eq!(
        run(&dir, &["status", "home_one"], true)["result"]["server"]["settings"]["network"],
        "local"
    );
    assert!(normal(&["logs"]).is_empty());
    assert!(normal(&["term", "--help"]).contains("/exit"));
    assert!(normal(&["logs", "--help"]).contains("--alltime"));
}

#[test]
fn ipc_options_are_scoped_and_commands_are_never_returned_to_logs() {
    let dir = tempdir().unwrap();
    let r = rpc(
        &dir,
        Uuid::new_v4(),
        json!({"action":"create","name":"one","version":"1.21.11","engine":"paper","settings":{"cpu":0,"heap":1536,"whitelist":["Alex"],"network":"tickets"}}),
    );
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["result"]["server"]["settings"]["network"], "rooms");
    let r = rpc(&dir, Uuid::new_v4(), json!({"action":"status"}));
    assert_eq!(r["result"]["servers"][0]["name"], "one");
    let r = rpc(
        &dir,
        Uuid::new_v4(),
        json!({"action":"tail","name":"one","cursor":null,"lines":80}),
    );
    assert_eq!(r["result"]["state"], "stopped");
    assert_eq!(r["result"]["lines"], json!([]));
    let r = rpc(
        &dir,
        Uuid::new_v4(),
        json!({"action":"term","name":"one","command":"say sample-private-command"}),
    );
    assert_eq!(r["ok"], false);
    assert!(!r.to_string().contains("sample-private-command"));
    for entry in std::fs::read_dir(dir.path().join("operations")).unwrap() {
        assert!(!std::fs::read_to_string(entry.unwrap().path())
            .unwrap()
            .contains("sample-private-command"));
    }
}

#[test]
fn delete_is_confirmed_reversible_and_never_targets_a_reused_name() {
    let d = tempdir().unwrap();
    let id = run(&d, &["create", "mine"], true)["result"]["server"]["server_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let path = d.path().join("servers").join(&id);
    for sub in ["data/world", "data/plugins", "backups"] {
        std::fs::create_dir_all(path.join(sub)).unwrap();
        std::fs::write(path.join(sub).join("test"), sub).unwrap();
    }
    let first = Uuid::new_v4();
    let delete = json!({"action":"delete","name":"mine","confirm":true,"server_id":id});
    run(&d, &["delete", "mine"], false);
    assert_eq!(
        rpc(&d, Uuid::new_v4(), json!({"action":"delete","name":"mine"}))["ok"],
        false
    );
    assert!(path.exists());
    assert_eq!(rpc(&d, first, delete.clone())["result"]["server_id"], id);
    assert!(!path.exists());
    assert_eq!(run(&d, &["list"], true)["result"], json!([]));
    assert_eq!(run(&d, &["trash"], true)["result"][0]["server_id"], id);

    let replacement = run(&d, &["create", "mine"], true);
    let replacement_id = &replacement["result"]["server"]["server_id"];
    assert_ne!(*replacement_id, id);
    assert_eq!(rpc(&d, first, delete.clone())["result"]["server_id"], id);
    assert_eq!(rpc(&d, Uuid::new_v4(), delete)["ok"], false);
    assert_eq!(
        run(&d, &["list"], true)["result"][0]["server_id"],
        *replacement_id
    );
    run(&d, &["undelete", &id], false);
    run(&d, &["delete", "mine", "--confirm"], true);
    assert_eq!(
        run(&d, &["trash"], true)["result"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    run(&d, &["undelete", &id], true);
    for sub in ["data/world", "data/plugins", "backups"] {
        assert_eq!(
            std::fs::read_to_string(path.join(sub).join("test")).unwrap(),
            sub
        );
    }
    assert_eq!(run(&d, &["list"], true)["result"][0]["server_id"], id);
}

fn wizard(d: &TempDir, name: &str, flag: &str, lines: &[&str], success: bool) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_chillctl"))
        .arg("--home")
        .arg(d.path())
        .args(["create", name, flag])
        .env_remove("CHILLSERVER_SOCKET")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(child.stdin.take().unwrap(), "{}", lines.join("\n")).unwrap();
    let output = child.wait_with_output().unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    assert_eq!(
        output.status.success(),
        success,
        "{text} · {}",
        String::from_utf8_lossy(&output.stderr)
    );
    text
}

#[test]
fn wizard_runs_entirely_offline_retries_invalid_values_and_respects_consent() {
    let d = tempdir().unwrap();
    wizard(&d, "quit", "-i", &["paper", "/exit"], false);
    wizard(&d, "eof", "-i", &["paper"], false);
    wizard(
        &d,
        "cancel",
        "--interactive",
        &["", "", "", "", "", "", "", "local", "", "", "нет", "", "0"],
        true,
    );
    assert_eq!(run(&d, &["list"], true)["result"], json!([]));
    let prompt = wizard(
        &d,
        "testtest",
        "--interactive",
        &[
            "vanilla",
            "bad",
            "1.21.11",
            "1",
            "2G",
            "4",
            "7",
            "5",
            "lan",
            "192.168.42.30",
            "25567",
            "offline",
            "да",
            "Steve,steve",
            "Alex, Steve",
            "",
            "3",
            "1",
        ],
        true,
    );
    assert!(prompt.contains("повторяется") && prompt.contains("Введи целое число от 0 до 2"));
    let out = run(&d, &["status", "testtest"], true);
    let s = &out["result"]["server"];
    assert_eq!(s["engine"], "vanilla");
    assert_eq!(s["eula_accepted"], false);
    assert_eq!(s["settings"]["online_mode"], false);
    assert_eq!(s["settings"]["whitelist_enabled"], true);
    assert_eq!(s["settings"]["whitelist"], json!(["Alex", "Steve"]));
    assert_eq!(s["settings"]["network"], "lan");
    assert_eq!(s["settings"]["lan_ip"], "192.168.42.30");
    assert_eq!(s["settings"]["port"], 25567);
    assert_eq!(s["settings"]["cpu"], 1);
    assert_eq!(s["settings"]["heap_mib"], 2048);
    assert_eq!(s["settings"]["max_players"], 4);
    assert_eq!(s["settings"]["view_distance"], 7);
    assert_eq!(s["settings"]["simulation_distance"], 5);
    assert!(out["result"]["installation"].is_null());
    run(&d, &["start", "testtest"], false);
    wizard(
        &d,
        "solo",
        "-i",
        &[
            "", "", "", "", "", "", "", "local", "", "", "нет", "да", "1",
        ],
        true,
    );
    let s = &run(&d, &["status", "solo"], true)["result"]["server"];
    assert_eq!(s["eula_accepted"], true);
    assert_eq!(s["settings"]["whitelist_enabled"], false);
    assert_eq!(s["settings"]["online_mode"], true);
}

#[test]
fn disabled_whitelist_survives_switch_to_rooms_and_preserves_players() {
    let d = tempdir().unwrap();
    run(
        &d,
        &[
            "create",
            "one",
            "--network",
            "local",
            "--whitelist",
            "Steve",
        ],
        true,
    );
    run(
        &d,
        &[
            "set",
            "one",
            "--whitelist-enabled",
            "false",
            "--online-mode",
            "false",
        ],
        true,
    );
    let s = chillserver::model::lookup(d.path(), "one").unwrap();
    let properties = s.properties("white-list=true\nenforce-whitelist=true", s.host().unwrap());
    for pair in [
        "white-list=false",
        "enforce-whitelist=false",
        "online-mode=false",
        "enforce-secure-profile=false",
    ] {
        assert!(properties.lines().any(|line| line == pair));
    }
    assert_eq!(s.settings.whitelist, ["Steve"]);
    for network in ["rooms", "tickets"] {
        let updated = run(&d, &["set", "one", "--network", network], true);
        let settings = &updated["result"]["server"]["settings"];
        assert_eq!(settings["network"], "rooms");
        assert_eq!(settings["whitelist_enabled"], false);
        assert_eq!(settings["whitelist"], json!(["Steve"]));
    }
    run(
        &d,
        &[
            "set",
            "one",
            "--network",
            "tickets",
            "--whitelist-enabled",
            "true",
        ],
        true,
    );
    let restored = chillserver::model::lookup(d.path(), "one").unwrap();
    assert!(restored.settings.whitelist_enabled);
    assert_eq!(restored.settings.whitelist, ["Steve"]);
}

#[test]
fn legacy_tickets_use_persistent_rooms_and_only_public_binds_all_addresses() {
    let d = tempdir().unwrap();
    let first = run(
        &d,
        &[
            "create",
            "one",
            "--network",
            "local",
            "--whitelist",
            "Steve",
        ],
        true,
    );
    let folder = d
        .path()
        .join("servers")
        .join(first["result"]["server"]["server_id"].as_str().unwrap());
    let path = folder.join("server.json");
    let mut previous: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    previous["settings"]["network"] = json!("tickets");
    std::fs::write(&path, serde_json::to_vec_pretty(&previous).unwrap()).unwrap();
    let loaded = chillserver::model::lookup(d.path(), "one").unwrap();
    assert_eq!(loaded.host().unwrap().to_string(), "10.100.10.1");
    assert_eq!(
        serde_json::to_value(&loaded.settings).unwrap()["network"],
        "rooms"
    );
    run(&d, &["set", "one", "--max-players", "253"], true);
    run(&d, &["set", "one", "--max-players", "254"], false);
    assert!(run(&d, &["invite", "one", "--rotate"], false)["error"]
        .as_str()
        .unwrap()
        .contains("остановлен"));
    let secret = folder.join("room.key");
    std::fs::write(&secret, [0u8; 32]).unwrap();
    run(&d, &["revoke", "one", "--all"], true);
    assert_ne!(std::fs::read(&secret).unwrap(), [0u8; 32]);
    run(
        &d,
        &[
            "set",
            "one",
            "--network",
            "public",
            "--max-players",
            "255",
            "--whitelist-enabled",
            "false",
        ],
        true,
    );
    let public = chillserver::model::lookup(d.path(), "one").unwrap();
    assert!(public.host().unwrap().is_unspecified());
    let props = public.properties("server-ip=127.0.0.1", public.host().unwrap());
    assert!(props.contains("server-ip=0.0.0.0\n"));
    assert!(!props.contains("127.0.0.1"));
    assert!(props.contains("enable-rcon=false"));
    let res = rpc(
        &d,
        Uuid::new_v4(),
        json!({"action":"invite","name":"one","rotate":true}),
    );
    assert!(res["error"].as_str().unwrap().contains("Через комнаты"));
}

#[test]
fn public_wizard_requires_choice_and_shows_server_type() {
    let d = tempdir().unwrap();
    let text = wizard(
        &d,
        "pubsrv",
        "-i",
        &[
            "", "", "", "", "", "", "", "2", "25566", "2", "нет", "нет", "1",
        ],
        true,
    );
    assert!(text.contains("Через комнаты") && text.contains("Публичный адрес"));
    assert!(text.contains("Пиратский") && text.contains("Лицензия"));
    assert!(!text.contains("UDP") && !text.contains("координатор"));
    let s = &run(&d, &["status", "pubsrv"], true)["result"]["server"];
    assert_eq!(s["settings"]["network"], "public");
    assert_eq!(s["settings"]["online_mode"], false);
    assert_eq!(s["settings"]["whitelist_enabled"], false);
    assert_eq!(s["settings"]["port"], 25566);
}
