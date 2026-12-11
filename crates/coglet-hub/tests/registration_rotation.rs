//! Retained-registration recovery through real Kernel/Authority/CLI, no wire effects.
use coglet_hub::{Kernel, Registration};
use coglet_proto::{
    authority::{Authority, Grant},
    signing,
};
use iroh::SecretKey;
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

struct Fixture {
    root: tempfile::TempDir,
    hub: SecretKey,
    device: SecretKey,
    guest: SecretKey,
    expiry: u64,
}
impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        Self {
            root,
            hub: SecretKey::generate(),
            device: SecretKey::generate(),
            guest: SecretKey::generate(),
            expiry: now().unwrap() + 3600,
        }
    }
    fn kernel(&self) -> Kernel {
        Kernel::open(self.root.path(), self.hub.public(), Arc::new(now)).unwrap()
    }
    fn authority(&self) -> Authority {
        Authority::open(self.root.path().join("kernel.db")).unwrap()
    }
    fn registration(&self, generation: u64, methods: &[&str]) -> Registration {
        let statement = json!({"purpose":"delegation","hub":self.hub.public().to_string(),"device":self.device.public().to_string(),"coglet":format!("coglet:{}",self.guest.public()),"generation":generation,"expires":self.expiry,"methods":methods});
        let signature = self
            .guest
            .sign(&signing::preimage("delegation", &statement).unwrap());
        Registration {
            coglet: format!("coglet:{}", self.guest.public()),
            device: self.device.public().to_string(),
            grant_generation: 1,
            delegation: json!({"statement":statement,"signer":self.guest.public().to_string(),"signature":hex::encode(signature.to_bytes())}),
            events: vec![],
            actions: vec![],
        }
    }
    fn enroll(&self, methods: &[&str]) {
        let a = self.authority();
        let grants = methods
            .iter()
            .map(|m| Grant {
                method: (*m).into(),
                target: Some(format!("coglet:{}", self.guest.public())),
                expires: self.expiry,
                generation: 1,
            })
            .collect();
        a.open_window(Duration::from_secs(30)).unwrap();
        let invite = a
            .issue_invite(self.device.public(), Duration::from_secs(30), grants)
            .unwrap();
        a.enroll(self.device.public(), Some(&invite)).unwrap();
        a.close_window().unwrap();
    }
    fn saved(&self) -> (String, String) {
        let db = rusqlite::Connection::open(self.root.path().join("kernel.db")).unwrap();
        (
            db.query_row("SELECT config FROM registry", [], |r| r.get(0))
                .unwrap(),
            db.query_row("SELECT signed FROM proto_delegations", [], |r| r.get(0))
                .unwrap(),
        )
    }
}
fn now() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|t| t.as_secs())
}
const OLD: &[&str] = &["manage.patch", "hub.status"];
const NEW: &[&str] = &["manage.patch", "hub.status", "hub.receipt"];

#[tokio::test]
async fn rotation_is_atomic_and_restart_retry_keeps_policy_and_grants() {
    let f = Fixture::new();
    let k = f.kernel();
    f.enroll(NEW);
    let old = f.registration(1, OLD);
    let new = f.registration(2, NEW);
    k.register(old.clone()).await.unwrap();
    let db = rusqlite::Connection::open(f.root.path().join("kernel.db")).unwrap();
    db.execute_batch("CREATE TRIGGER refuse_rotation BEFORE INSERT ON audit WHEN NEW.record LIKE '%rotate_registration_delegation%' BEGIN SELECT RAISE(ABORT,'test audit failure'); END;").unwrap();
    let before = f.saved();
    assert!(
        k.rotate_registration_delegation(old.clone(), new.clone())
            .await
            .is_err()
    );
    assert_eq!(
        f.saved(),
        before,
        "audit refusal rolls registry AND Authority back"
    );
    db.execute_batch("DROP TRIGGER refuse_rotation").unwrap();
    k.rotate_registration_delegation(old.clone(), new.clone())
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Registration>(&f.saved().0).unwrap(),
        new
    );
    drop(k);
    f.kernel()
        .rotate_registration_delegation(old.clone(), new.clone())
        .await
        .unwrap();
    assert!(
        f.kernel().register(old.clone()).await.is_err(),
        "ordinary register stays immutable"
    );
    assert!(
        f.kernel()
            .rotate_registration_delegation(old, f.registration(3, NEW))
            .await
            .is_err(),
        "stale predecessor"
    );
    f.authority()
        .revoke_delegation(f.hub.public(), &new.coglet)
        .unwrap();
    assert!(
        f.kernel()
            .rotate_registration_delegation(new.clone(), new)
            .await
            .is_err(),
        "retry never revives revoked proof"
    );
}

#[tokio::test]
async fn rotation_refuses_missing_grants_changes_bad_signature_and_nonincreasing_generation() {
    let f = Fixture::new();
    let k = f.kernel();
    f.enroll(OLD);
    let old = f.registration(1, OLD);
    k.register(old.clone()).await.unwrap();
    let before = f.saved();
    assert!(
        k.rotate_registration_delegation(old.clone(), f.registration(2, NEW))
            .await
            .is_err()
    );
    let a = f.authority();
    let mut db = rusqlite::Connection::open(f.root.path().join("kernel.db")).unwrap();
    a.configure_local(|_| {
        let tx = db.transaction().unwrap();
        Authority::configure_grant_in(
            &tx,
            f.device.public(),
            &Grant {
                method: "hub.receipt".into(),
                target: Some(old.coglet.clone()),
                expires: f.expiry,
                generation: 1,
            },
            now(),
        )?;
        tx.commit().unwrap();
        Ok::<_, coglet_proto::authority::AuthorityError>(())
    })
    .unwrap();
    let mut bad = f.registration(2, NEW);
    bad.events.push(coglet_hub::kernel::EventGrant {
        source: format!("surface:{}", f.device.public()),
        kind: "speech.start".into(),
    });
    let mut signature = f.registration(2, NEW);
    signature.delegation["signature"] = json!("00".repeat(64));
    let mut foreign = f.registration(2, NEW);
    foreign.device = f.hub.public().to_string();
    let mut expiry = f.registration(2, NEW);
    expiry.delegation["statement"]["expires"] = json!(f.expiry + 1);
    let signature_bytes = f
        .guest
        .sign(&signing::preimage("delegation", &expiry.delegation["statement"]).unwrap());
    expiry.delegation["signature"] = json!(hex::encode(signature_bytes.to_bytes()));
    let mut grant_generation = f.registration(2, NEW);
    grant_generation.grant_generation = 2;
    for bad in [
        expiry,
        grant_generation,
        bad,
        signature,
        foreign,
        f.registration(1, NEW),
        f.registration(
            2,
            &["manage.patch", "hub.status", "hub.receipt", "hub.stop"],
        ),
        f.registration(2, &["manage.patch", "hub.receipt"]),
    ] {
        assert!(
            k.rotate_registration_delegation(old.clone(), bad)
                .await
                .is_err()
        );
        assert_eq!(f.saved(), before);
    }
    k.rotate_registration_delegation(old, f.registration(2, NEW))
        .await
        .unwrap();
}

#[tokio::test]
async fn cli_preview_is_nonmutating_and_rotation_uses_retained_keys() {
    let f = Fixture::new();
    let k = f.kernel();
    f.enroll(NEW);
    let old = f.registration(1, OLD);
    k.register(old.clone()).await.unwrap();
    drop(k);
    for (name, bytes) in [
        ("hub.key", hex::encode(f.hub.to_bytes()).into_bytes()),
        ("guest.key", f.guest.to_bytes().to_vec()),
    ] {
        fs::write(f.root.path().join(name), bytes).unwrap();
        fs::set_permissions(f.root.path().join(name), fs::Permissions::from_mode(0o600)).unwrap();
    }
    let config = json!({"hub":f.hub.public().to_string(),"device":f.device.public().to_string(),"coglet":old.coglet,"coglet_key_path":f.root.path().join("guest.key"),"grant_generation":1,"delegation_generation":2,"expires":f.expiry,"methods":NEW,"events":[],"actions":[]});
    let path = f.root.path().join("config.json");
    let run = |mode: &str, value: &Value| {
        fs::write(&path, serde_json::to_vec(value).unwrap()).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let o = std::process::Command::new(env!("CARGO_BIN_EXE_coglet-hub"))
            .args([
                mode,
                f.root.path().to_str().unwrap(),
                path.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        serde_json::from_slice::<Value>(&o.stdout).unwrap()
    };
    let before = f.saved();
    let preview = run("preview-coglet-registration", &config);
    assert_eq!(f.saved(), before);
    let rotation = json!({"expected":old,"replacement":config});
    assert_eq!(run("rotate-coglet-delegation", &rotation), preview);
    assert_eq!(run("rotate-coglet-delegation", &rotation), preview);
}
