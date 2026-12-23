//! `spec/cogent-namespace.md`: the operator file and address resolution.
#![cfg(unix)]

use coglet_runtime::{
    cogent_namespace::{Address, AddressError, CogentNamespace},
    router_service,
};
use serde_json::{Value, json};

fn id(n: u32) -> String {
    format!("coglet:{n:064x}")
}

fn member(path: &str, n: u32) -> Value {
    json!({"path": path, "coglet": id(n), "domains": ["task"]})
}

fn file(members: Vec<Value>) -> Value {
    json!({"name": "alice", "messages": ["task.submit", "build.run"], "members": members})
}

fn members() -> Vec<Value> {
    vec![
        member("speaker", 1),
        member("factory", 2),
        member("factory/builder", 3),
        member("factory/tester", 4),
        member("speaker/voice", 5),
    ]
}

fn parse(bytes: &[u8]) -> Result<CogentNamespace, String> {
    // This runtime hosts coglets 1..=99.
    CogentNamespace::parse(bytes, |coglet| (1..=99).any(|n| coglet == id(n)))
}

fn with_children(count: u32) -> Value {
    let mut members = vec![member("factory", 1)];
    members.extend((0..count).map(|n| member(&format!("factory/w{n}"), n + 2)));
    file(members)
}

/// Run the real `--router-service` startup with `namespace` as its file. The
/// device identity is missing, so a valid file fails later, at identity load.
fn start(namespace: &Value) -> String {
    start_with(namespace, |_| {})
}

fn start_with(namespace: &Value, configure: impl FnOnce(&mut Value)) -> String {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cogent.json");
    std::fs::write(&path, namespace.to_string()).unwrap();
    let pin = json!({"grant_generation": 1, "delegation_generation": 1});
    let targets: serde_json::Map<String, Value> = (1..=5).map(|n| (id(n), pin.clone())).collect();
    let mut config = json!({
        "hub": "unused", "device": "unused", "hub_addr": "127.0.0.1:1",
        "authority_path": dir.path().join("authority.db"),
        "validator_path": dir.path().join("validator"),
        "wal_root": dir.path().join("wal"),
        "quarantine": dir.path().join("quarantine"),
        "catalog": {}, "grants": {}, "targets": targets,
        "cogent_namespace": path,
    });
    configure(&mut config);
    router_service::run_with_composition_bytes(&serde_json::to_vec(&config).unwrap(), None)
        .unwrap_err()
}

#[test]
fn invalid_files_stop_startup() {
    let valid = file(members());
    parse(valid.to_string().as_bytes()).unwrap();
    parse(with_children(64).to_string().as_bytes()).unwrap();

    let changed = |key: &str, value: Value| {
        let mut file = valid.clone();
        file[key] = value;
        file
    };
    let plus = |extra: Value| {
        let mut all = members();
        all.push(extra);
        file(all)
    };
    let invalid = [
        ("unknown field", changed("owner", json!("x"))),
        ("routes", changed("routes", json!("receive _ -> self end"))),
        ("null routes", changed("routes", Value::Null)),
        (
            "unknown member field",
            plus(json!({"path": "memory", "coglet": id(9), "domains": [], "x": 1})),
        ),
        ("array member", plus(json!(["memory", id(9), []]))),
        ("duplicate name", plus(member("factory/builder", 9))),
        ("duplicate coglet", plus(member("memory", 1))),
        ("child without owner", plus(member("memory/index", 9))),
        ("third level", plus(member("factory/builder/x", 9))),
        ("bad name", plus(member("Memory", 9))),
        ("empty name", plus(member("factory/", 9))),
        ("long name", plus(member(&"a".repeat(33), 9))),
        ("not hosted", plus(member("memory", 100))),
        (
            "bad coglet ID",
            plus(json!({"path": "memory", "coglet": "coglet:ab", "domains": []})),
        ),
        (
            "bad domain",
            plus(json!({"path": "memory", "coglet": id(9), "domains": ["a.b"]})),
        ),
        ("too many children", with_children(65)),
        ("bad cogent name", changed("name", json!("al/ice"))),
        ("bad message name", changed("messages", json!(["task"]))),
        ("slow.route", changed("messages", json!(["slow.route"]))),
        (
            "reserved domain",
            changed("messages", json!(["runtime.done"])),
        ),
        ("host domain", changed("messages", json!(["llm.reply"]))),
        (
            "duplicate message",
            changed("messages", json!(["task.done", "task.done"])),
        ),
        (
            "expression action",
            changed("messages", json!(["expression.set_expression"])),
        ),
        (
            "expression read",
            changed("messages", json!(["expression.state"])),
        ),
        (
            "sim action",
            changed("messages", json!(["sim.gridbot_move"])),
        ),
        (
            "sim read",
            changed("messages", json!(["sim.cartpole_state"])),
        ),
    ];
    for (case, file) in &invalid {
        assert!(parse(file.to_string().as_bytes()).is_err(), "{case}");
    }
    let repeated = valid.to_string().replacen('{', r#"{"name":"alice","#, 1);
    assert!(parse(repeated.as_bytes()).is_err(), "duplicate field");

    for case in [&invalid[0].1, &invalid[1].1, &plus(member("memory", 100))] {
        let error = start(case);
        assert!(error.starts_with("cogent namespace: "), "{error}");
    }
    let error = start(&valid);
    assert!(!error.starts_with("cogent namespace: "), "{error}");

    // Only startup sees the configured extension catalogs.
    let raw = include_str!("../../coglet-runtime/examples/trusted-extension-catalog.json");
    let catalog = json!({"json": raw, "sha256": coglet_runtime::digest(raw.as_bytes())});
    let extension = changed("messages", json!(["task.submit", "game.move"]));
    let refused = "cogent namespace: message name \"game.move\" is an adapter operation";
    let pinned = |config: &mut Value| {
        config["targets"][id(5)]["trusted_extension_catalog"] = catalog.clone();
    };
    let dynamic = |config: &mut Value| {
        config["dynamic_targets"] = json!({
            "max_targets": 1, "provision_grant_generation": 1,
            "allowed_methods": ["hub.poll"], "trusted_extension_catalogs": [catalog],
        });
    };
    assert_eq!(start_with(&extension, pinned), refused);
    assert_eq!(start_with(&extension, dynamic), refused);
    let error = start_with(&valid, pinned);
    assert!(!error.starts_with("cogent namespace: "), "{error}");
}

#[test]
fn private_and_unknown_names_fail_identically() {
    let names = parse(file(members()).to_string().as_bytes()).unwrap();
    let (speaker, factory, builder, tester, voice) = (id(1), id(2), id(3), id(4), id(5));
    let found = |sender: &str, to: &str, coglet: &str| {
        assert_eq!(
            names.resolve(sender, to),
            Ok(Address::Member(coglet)),
            "{to}"
        );
    };
    let missing = |sender: &str, to: &str| {
        assert_eq!(
            names.resolve(sender, to),
            Err(AddressError::NotFound),
            "{to}"
        );
    };

    found(&factory, "builder", &builder);
    found(&speaker, "/factory", &factory);
    found(&builder, "/speaker", &speaker);
    found(&builder, "cog://alice/speaker", &speaker);
    for sender in [&factory, &tester] {
        found(sender, "/factory/builder", &builder);
        found(sender, "cog://alice/factory/builder", &builder);
    }
    assert_eq!(names.resolve(&speaker, "cog://alice"), Ok(Address::Cogent));

    // A private child and a name that does not exist give the same answer.
    for sender in [&speaker, &voice] {
        for prefix in ["/", "cog://alice/"] {
            let private = names.resolve(sender, &format!("{prefix}factory/builder"));
            let unknown = names.resolve(sender, &format!("{prefix}factory/nobody"));
            let no_owner = names.resolve(sender, &format!("{prefix}nobody/builder"));
            assert_eq!(private, Err(AddressError::NotFound));
            assert_eq!(private, unknown);
            assert_eq!(private, no_owner);
        }
    }
    // No search path: a bare name only ever means the sender's own child.
    missing(&speaker, "builder");
    missing(&speaker, "factory");
    missing(&builder, "tester");
    for to in ["", "/", "factory/builder", "cog://alice/", "/factory/"] {
        missing(&factory, to);
    }
    // A coglet outside the file belongs to no cogent.
    missing(&id(9), "/speaker");
    missing(&id(9), "cog://alice");

    for to in ["cog://bob", "cog://bob/speaker", "cog://"] {
        assert_eq!(
            names.resolve(&factory, to),
            Err(AddressError::Unavailable),
            "{to}"
        );
    }
    assert_eq!(
        names.resolve(&factory, &speaker),
        Ok(Address::ReplyCandidate(&speaker))
    );
    for (sender, to) in [(&factory, id(9)), (&id(9), speaker.clone())] {
        assert_eq!(
            names.resolve(sender, &to),
            Err(AddressError::PermissionDenied)
        );
    }
}
