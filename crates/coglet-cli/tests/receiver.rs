//! Real CLI + durable Authority checks; ephemeral signing keys are test-only.
#![cfg(unix)]
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    signing,
};
use iroh::SecretKey;
use serde_json::{Value, json};
use std::{
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

fn plan() -> Value {
    let hub = SecretKey::generate().public().to_string();
    let device = SecretKey::generate().public().to_string();
    let expires = now() + 3600;
    let targets: Vec<_> = (0..2).map(|_| {
        let key = SecretKey::generate();
        let coglet = format!("coglet:{}", key.public());
        let methods = ["hub.install", "hub.start", "hub.status", "hub.receipt", "manage.patch"];
        let statement = json!({"purpose":"delegation","hub":hub,"device":device,"coglet":coglet,"generation":9,"expires":expires,"methods":methods});
        let signature = key.sign(&signing::preimage("delegation", &statement).unwrap());
        json!({"coglet":coglet,"methods":methods,"delegation":{"statement":statement,"signer":key.public().to_string(),"signature":hex::encode(signature.to_bytes())}})
    }).collect();
    json!({"hub":hub,"device":device,"actor":format!("hub:{hub}"),"grant_generation":3,"expires":expires,"targets":targets})
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}
fn write_plan(root: &Path, p: &Value) -> std::path::PathBuf {
    let path = root.join("plan.json");
    std::fs::write(&path, serde_json::to_vec(p).unwrap()).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    path
}
fn cli(plan: &Path, out: &Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_coglet"))
        .args(["provision-receiver", "--plan"])
        .arg(plan)
        .arg("--output")
        .arg(out)
        .output()
        .unwrap()
}
#[test]
fn provisions_exact_receiver_pair_and_preserves_existing_state() {
    let root = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let p = plan();
    let file = write_plan(root.path(), &p);
    let db = root.path().join("receiver.db");
    let result = cli(&file, &db);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let result: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(result["receiver_started"], false);
    assert_eq!(
        std::fs::metadata(&db).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let a = Authority::open(&db).unwrap();
    let hub = p["hub"].as_str().unwrap().parse().unwrap();
    let device = p["device"].as_str().unwrap().parse().unwrap();
    let scope = Scope {
        actor: p["actor"].as_str().unwrap().into(),
        ticket: None,
    };
    for t in p["targets"].as_array().unwrap() {
        let target = t["coglet"].as_str().unwrap();
        let g = Grant {
            method: "hub.install".into(),
            target: Some(target.into()),
            expires: p["expires"].as_u64().unwrap(),
            generation: 3,
        };
        a.authorize_scope(hub, &scope, &g, Some(now())).unwrap();
        a.authorize_delegation(hub, device, target, "hub.install", || Some(now()), 9)
            .unwrap();
        assert!(a.authorize_scope(device, &scope, &g, Some(now())).is_err());
        assert!(
            a.authorize_scope(
                hub,
                &Scope {
                    actor: format!("coglet:{}", SecretKey::generate().public()),
                    ticket: None
                },
                &g,
                Some(now())
            )
            .is_err()
        );
        assert!(
            a.authorize_scope(
                hub,
                &Scope {
                    actor: scope.actor.clone(),
                    ticket: Some("11".repeat(16))
                },
                &g,
                Some(now())
            )
            .is_err()
        );
        assert!(
            a.authorize_scope(
                hub,
                &scope,
                &Grant {
                    generation: 4,
                    ..g.clone()
                },
                Some(now())
            )
            .is_err()
        );
        assert!(
            a.authorize_scope(
                hub,
                &scope,
                &Grant {
                    method: "manage.write".into(),
                    ..g.clone()
                },
                Some(now())
            )
            .is_err()
        );
        assert!(a.authorize_scope(hub, &scope, &g, Some(g.expires)).is_err());
        assert!(
            a.authorize_delegation(hub, device, target, "hub.install", || Some(now()), 3)
                .is_err()
        );
    }
    a.revoke_peer(hub).unwrap();
    drop(a);
    let before = std::fs::read(&db).unwrap();
    assert!(!cli(&file, &db).status.success());
    assert_eq!(before, std::fs::read(&db).unwrap());
    assert!(Authority::open(&db).unwrap().enroll(hub, None).is_err());
}

#[test]
fn refuses_bad_pins_proofs_grants_and_closed_plan_without_publishing() {
    let original = plan();
    for case in 0..13 {
        let root = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let mut p = original.clone();
        match case {
            0 => p["hub"] = json!(SecretKey::generate().public().to_string()),
            1 => p["device"] = json!(SecretKey::generate().public().to_string()),
            2 => p["targets"][0]["delegation"]["signature"] = json!("00".repeat(64)),
            3 => p["expires"] = json!(now()),
            4 => p["grant_generation"] = json!(0),
            5 => p["targets"][0]["methods"] = json!(["manage.write"]),
            6 => p["targets"][0]["methods"] = json!(["*"]),
            7 => p["targets"][0]["methods"] = json!(["hub.install", "hub.install"]),
            8 => {
                let duplicate = p["targets"][0].clone();
                p["targets"].as_array_mut().unwrap().push(duplicate);
            }
            9 => p["ticket"] = json!("11".repeat(16)),
            10 => p["targets"] = json!([]),
            11 => p["expires"] = json!(p["expires"].as_u64().unwrap() + 1),
            12 => p["actor"] = json!("*"),
            _ => unreachable!(),
        }
        let file = write_plan(root.path(), &p);
        let out = root.path().join("receiver.db");
        assert!(!cli(&file, &out).status.success(), "case {case}");
        assert!(!out.exists(), "case {case} published partial authority");
    }
}
#[test]
fn refuses_existing_files_sidecars_symlinks_and_public_inputs() {
    let root = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let p = plan();
    let file = write_plan(root.path(), &p);
    let out = root.path().join("receiver.db");
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let path = root.path().join(format!("receiver.db{suffix}"));
        std::fs::write(&path, b"existing state").unwrap();
        assert!(!cli(&file, &out).status.success());
        assert_eq!(std::fs::read(&path).unwrap(), b"existing state");
        std::fs::remove_file(path).unwrap();
    }
    symlink("absent", &out).unwrap();
    assert!(!cli(&file, &out).status.success());
    std::fs::remove_file(&out).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(!cli(&file, &out).status.success());
    assert!(!out.exists());
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(!cli(&file, &out).status.success());
}

#[test]
fn refuses_duplicate_fields_and_positional_or_oversized_plans() {
    let root = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let p = plan();
    let file = write_plan(root.path(), &p);
    let out = root.path().join("receiver.db");
    let original = serde_json::to_string(&p).unwrap();
    let duplicate = original.replacen("{", "{\"grant_generation\":3,", 1);
    for raw in [duplicate, "[]".into(), " ".repeat(1024 * 1024 + 1)] {
        std::fs::write(&file, raw).unwrap();
        assert!(!cli(&file, &out).status.success());
        assert!(!out.exists());
    }
}
