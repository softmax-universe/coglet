//! Real production CLI in-place receipt repair; disposable signing keys only.
#![cfg(unix)]
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    signing,
};
use iroh::SecretKey;
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}
fn write(path: &Path, value: &Value) {
    fs::write(path, serde_json::to_vec(value).unwrap()).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}
fn signed(
    key: &SecretKey,
    hub: &str,
    device: &str,
    generation: u64,
    expiry: u64,
    methods: &[&str],
) -> Value {
    let statement = json!({"purpose":"delegation","hub":hub,"device":device,"coglet":format!("coglet:{}",key.public()),"generation":generation,"expires":expiry,"methods":methods});
    let signature = key.sign(&signing::preimage("delegation", &statement).unwrap());
    json!({"statement":statement,"signer":key.public().to_string(),"signature":hex::encode(signature.to_bytes())})
}
#[test]
fn receiver_receipt_recovery_is_scoped_atomic_idempotent_and_preserves_retained_rows() {
    let root = tempfile::tempdir().unwrap();
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let hub = SecretKey::generate().public();
    let device = SecretKey::generate().public();
    let guest = SecretKey::generate();
    let expiry = now() + 3600;
    let old = signed(
        &guest,
        &hub.to_string(),
        &device.to_string(),
        1,
        expiry,
        &["manage.patch", "hub.status"],
    );
    let new = signed(
        &guest,
        &hub.to_string(),
        &device.to_string(),
        2,
        expiry,
        &["manage.patch", "hub.status", "hub.receipt"],
    );
    let target = format!("coglet:{}", guest.public());
    let actor = format!("hub:{hub}");
    let path = root.path().join("plan.json");
    let db = root.path().join("authority.db");
    write(
        &path,
        &json!({"hub":hub.to_string(),"device":device.to_string(),"actor":actor,"grant_generation":1,"expires":expiry,"targets":[{"coglet":target,"methods":["manage.patch","hub.status"],"delegation":old}]}),
    );
    let out = Command::new(env!("CARGO_BIN_EXE_coglet"))
        .args(["provision-receiver", "--plan"])
        .arg(&path)
        .arg("--output")
        .arg(&db)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let plan = json!({"hub":hub.to_string(),"device":device.to_string(),"coglet":target,"expected":old,"replacement":new,"actor":actor,"grant_generation":1,"expires":expiry});
    let recover = |p: &Value| {
        write(&path, p);
        Command::new(env!("CARGO_BIN_EXE_coglet"))
            .args(["recover-receiver-receipt", "--plan"])
            .arg(&path)
            .arg("--authority")
            .arg(&db)
            .output()
            .unwrap()
    };
    let snapshot = || {
        let db = rusqlite::Connection::open(&db).unwrap();
        [
            "proto_peers",
            "proto_grants",
            "proto_scopes",
            "proto_delegations",
        ]
        .iter()
        .map(|t| {
            let mut s = db
                .prepare(&format!("SELECT * FROM {t} ORDER BY 1"))
                .unwrap();
            let n = s.column_count();
            s.query_map([], |r| {
                Ok((0..n)
                    .map(|i| format!("{:?}", r.get_ref(i).unwrap()))
                    .collect::<Vec<_>>())
            })
            .unwrap()
            .map(Result::unwrap)
            .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>()
    };
    let before = snapshot();
    for bad in [
        {
            let mut p = plan.clone();
            p["device"] = json!(hub.to_string());
            p
        },
        {
            let mut p = plan.clone();
            p["expires"] = json!(expiry + 1);
            p["replacement"] = signed(
                &guest,
                &hub.to_string(),
                &device.to_string(),
                2,
                expiry + 1,
                &["manage.patch", "hub.status", "hub.receipt"],
            );
            p
        },
        {
            let mut p = plan.clone();
            p["expires"] = json!(now());
            p
        },
        {
            let mut p = plan.clone();
            p["actor"] = json!(format!("coglet:{}", guest.public()));
            p
        },
        {
            let mut p = plan.clone();
            p["grant_generation"] = json!(2);
            p
        },
        {
            let mut p = plan.clone();
            p["replacement"] = signed(
                &guest,
                &hub.to_string(),
                &device.to_string(),
                2,
                expiry,
                &["manage.patch", "hub.status", "hub.receipt", "hub.stop"],
            );
            p
        },
        {
            let mut p = plan.clone();
            p["replacement"]["signature"] = json!("00".repeat(64));
            p
        },
    ] {
        assert!(!recover(&bad).status.success());
        assert_eq!(snapshot(), before);
    }
    let sql = rusqlite::Connection::open(&db).unwrap();
    // A preexisting receipt grant (even an expired predecessor) is never revived.
    sql.execute("INSERT INTO proto_grants(peer,method,target,expires,generation) VALUES(?1,'hub.receipt',?2,'1','0')", rusqlite::params![hub.to_string(),target]).unwrap();
    let existing = snapshot();
    assert!(!recover(&plan).status.success());
    assert_eq!(snapshot(), existing);
    sql.execute("DELETE FROM proto_grants WHERE method='hub.receipt'", [])
        .unwrap();
    assert_eq!(snapshot(), before);
    // No latent receipt scope may be activated by installing the shared peer grant.
    let authority = Authority::open(&db).unwrap();
    let receipt = Grant {
        method: "hub.receipt".into(),
        target: Some(target.clone()),
        expires: expiry,
        generation: 1,
    };
    for scope_target in [Some(target.clone()), None] {
        for latent in [
            Scope {
                actor: format!("coglet:{}", guest.public()),
                ticket: None,
            },
            Scope {
                actor: actor.clone(),
                ticket: Some("11".repeat(16)),
            },
            Scope {
                actor: format!("coglet:{}", guest.public()),
                ticket: Some("11".repeat(16)),
            },
        ] {
            authority
                .provision_scope_at(
                    hub,
                    &latent,
                    &Grant {
                        target: scope_target.clone(),
                        ..receipt.clone()
                    },
                    Some(now()),
                )
                .unwrap();
            assert!(
                authority
                    .authorize_scope(hub, &latent, &receipt, Some(now()))
                    .is_err()
            );
            let retained = snapshot();
            assert!(
                !recover(&plan).status.success(),
                "latent receipt scope must refuse repair"
            );
            assert_eq!(snapshot(), retained, "refusal changes no authority rows");
            assert!(
                authority
                    .authorize_scope(hub, &latent, &receipt, Some(now()))
                    .is_err()
            );
            sql.execute("DELETE FROM proto_scopes WHERE method='hub.receipt'", [])
                .unwrap();
            assert_eq!(snapshot(), before);
        }
    }
    drop(authority);
    sql.execute_batch("CREATE TRIGGER fail_rotation BEFORE UPDATE ON proto_delegations BEGIN SELECT RAISE(ABORT,'test failure'); END").unwrap();
    assert!(!recover(&plan).status.success());
    assert_eq!(
        snapshot(),
        before,
        "receipt grant/scope roll back on rotation failure"
    );
    sql.execute_batch("DROP TRIGGER fail_rotation").unwrap();
    drop(sql);
    let result = recover(&plan);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let after = snapshot();
    assert_eq!(before[0], after[0], "retained enrollment unchanged");
    assert!(recover(&plan).status.success());
    assert_eq!(snapshot(), after);
    let a = Authority::open(&db).unwrap();
    let scope = Scope {
        actor,
        ticket: None,
    };
    let grant = Grant {
        method: "hub.receipt".into(),
        target: Some(target.clone()),
        expires: expiry,
        generation: 1,
    };
    a.authorize_scope(hub, &scope, &grant, Some(now())).unwrap();
    a.authorize_delegation(hub, device, &target, "hub.receipt", || Some(now()), 2)
        .unwrap();
    assert!(
        a.authorize_scope(
            hub,
            &Scope {
                actor: scope.actor.clone(),
                ticket: Some("11".repeat(16))
            },
            &grant,
            Some(now())
        )
        .is_err()
    );
    // Exact retry must reauthorize the scope; a missing scope is not healed.
    let sql = rusqlite::Connection::open(&db).unwrap();
    sql.execute("DELETE FROM proto_scopes WHERE method='hub.receipt'", [])
        .unwrap();
    let revoked = snapshot();
    assert!(!recover(&plan).status.success());
    assert_eq!(snapshot(), revoked);
    a.revoke_delegation(hub, &target).unwrap();
    assert!(!recover(&plan).status.success());
}
