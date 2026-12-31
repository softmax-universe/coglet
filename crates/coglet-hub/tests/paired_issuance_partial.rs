#![cfg(unix)]
use coglet_hub::{
    Kernel,
    operator::{
        PeerIdentity, Request,
        server::Handler,
        service::{Provisioning, Service},
    },
};
use iroh::SecretKey;
use serde_json::{Value, json};
use std::sync::Arc;
fn request(id: u8, op: &str, params: Value) -> Request {
    Request::parse(&serde_json::to_vec(&json!({"version":"local-1","operation_id":format!("{id:032x}"),"op":op,"timeout_ms":1000,"params":params})).unwrap()).unwrap()
}
async fn call(s: &Service, r: Request) -> Value {
    s.admit(
        PeerIdentity {
            uid: 100,
            gid: None,
            pid: None,
        },
        r,
    )
    .await
    .unwrap()
    .response(tokio::time::Instant::now())
    .await
    .unwrap()
}
#[tokio::test]
async fn partial_invites_reconcile_independently_and_lookup_rechecks_grant_ceiling() {
    use sha2::{Digest, Sha256};
    let dir = tempfile::tempdir().unwrap();
    let hub = SecretKey::generate().public();
    let a = SecretKey::generate().public();
    let b = SecretKey::generate().public();
    let kernel = Kernel::open(dir.path(), hub, Arc::new(|| Some(10))).unwrap();
    let p:Provisioning=serde_json::from_value(json!({"uid":100,"actor":format!("coglet:{}","11".repeat(32)),"operations":["enrollment.window","enrollment.invite","issuance.get"],"max_window_ms":60000,"grants":[{"peer":a.to_string(),"method":"hub.status","target":null,"max_expires_unix_s":100},{"peer":b.to_string(),"method":"hub.status","target":null,"max_expires_unix_s":100}]})).unwrap();
    let service = Service::new(kernel.clone(), 100, p.clone()).unwrap();
    let window = request(1, "enrollment.window", json!({"duration_ms":60000}));
    assert_eq!(
        call(&service, window.clone()).await["receipt"]["state"],
        "applied"
    );
    let hash = hex::encode(Sha256::digest("secret".as_bytes()));
    let invite = |id, peer: iroh::EndpointId| {
        request(
            id,
            "enrollment.invite",
            json!({"window_id":window.value()["operation_id"],"expected_device":peer.to_string(),"secret_sha256":hash,"ttl_ms":60000,"grants":[{"peer":peer.to_string(),"method":"hub.status","target":null,"generation":1,"expires_unix_s":90}]}),
        )
    };
    let first = invite(2, a);
    let second = invite(3, b);
    let applied = call(&service, first.clone()).await;
    assert_eq!(applied["receipt"]["state"], "applied");
    // Reusing an invite hash for another peer is a durable semantic refusal.
    let refused = call(&service, second.clone()).await;
    assert_eq!(refused["receipt"]["state"], "failed");
    let lookup = |id| {
        request(
            4,
            "issuance.get",
            json!({"operation_id":format!("{id:032x}")}),
        )
    };
    assert_eq!(call(&service, lookup(2)).await, applied);
    assert_eq!(call(&service, lookup(3)).await, refused);
    let mut narrower = p.clone();
    narrower.grants[0].max_expires_unix_s = 80;
    let restricted = Service::new(kernel.clone(), 100, narrower).unwrap();
    assert_eq!(
        call(&restricted, lookup(2)).await["error"]["code"],
        "permission_denied"
    );
    let mut no_lookup = p;
    no_lookup.operations.retain(|o| o != "issuance.get");
    let restricted = Service::new(kernel.clone(), 100, no_lookup).unwrap();
    assert_eq!(
        call(&restricted, lookup(2)).await["error"]["code"],
        "permission_denied"
    );
    assert_eq!(call(&service, first).await, applied);
    assert_eq!(call(&service, second).await, refused);
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM proto_invites", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
}
