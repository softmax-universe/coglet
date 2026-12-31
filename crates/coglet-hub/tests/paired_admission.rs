#![cfg(unix)]
use coglet_hub::{
    Kernel,
    operator::{
        PeerIdentity, Request,
        server::{Handler, Reply},
        service::{Provisioning, Service},
    },
};
use iroh::{EndpointId, SecretKey};
use serde_json::{Value, json};
use std::{path::Path, sync::Arc};

fn req(id: u8, op: &str, params: Value) -> Request {
    Request::parse(&serde_json::to_vec(&json!({"version":"local-1","operation_id":format!("{id:032x}"),"op":op,"params":params,"timeout_ms":1000})).unwrap()).unwrap()
}
fn policy(peer: EndpointId, node: &str) -> Value {
    json!({"peer":peer.to_string(),"role":"pod","node_id":node,"browser_allowed":false})
}
fn pair(id: u8, peers: [EndpointId; 2]) -> Request {
    req(
        id,
        "peer.policy.admit_pair",
        json!({"policies":[policy(peers[0],"one"),policy(peers[1],"two")]}),
    )
}
fn provision(peers: &[EndpointId]) -> Provisioning {
    serde_json::from_value(json!({"uid":100,"actor":format!("coglet:{}", "11".repeat(32)),"operations":["peer.policy.admit_pair","issuance.get","peer.policy.set","enrollment.window","enrollment.invite"],"max_window_ms":300000,"grants":peers.iter().map(|p| json!({"peer":p.to_string(),"method":"hub.status","target":null,"max_expires_unix_s":100})).collect::<Vec<_>>()})).unwrap()
}
fn open(root: &Path, hub: EndpointId, peers: &[EndpointId]) -> (Kernel, Service) {
    let kernel = Kernel::open(root, hub, Arc::new(|| Some(10))).unwrap();
    let service = Service::new(kernel.clone(), 100, provision(peers)).unwrap();
    (kernel, service)
}
async fn call_as(service: &Service, request: Request, uid: u32) -> Value {
    match service
        .admit(
            PeerIdentity {
                uid,
                gid: None,
                pid: None,
            },
            request,
        )
        .await
        .unwrap()
    {
        Reply::Admitted(rx) => rx.borrow().clone(),
        Reply::Rejected(v) => v,
        Reply::Async { future, .. } => future.await.unwrap(),
        reply @ Reply::Observation { .. } => {
            reply.response(tokio::time::Instant::now()).await.unwrap()
        }
    }
}
async fn call(service: &Service, request: Request) -> Value {
    call_as(service, request, 100).await
}
fn db(root: &Path) -> rusqlite::Connection {
    rusqlite::Connection::open(root.join("kernel.db")).unwrap()
}
fn count(root: &Path) -> i64 {
    db(root)
        .query_row("SELECT count(*) FROM peer_policies", [], |r| r.get(0))
        .unwrap()
}
fn peers() -> [EndpointId; 2] {
    [
        SecretKey::generate().public(),
        SecretKey::generate().public(),
    ]
}

#[tokio::test]
async fn policy_only_either_peer_refuses_without_mutation() {
    for index in 0..2 {
        let dir = tempfile::tempdir().unwrap();
        let peers = peers();
        let (kernel, service) = open(dir.path(), SecretKey::generate().public(), &peers);
        kernel
            .set_peer_policy(
                peers[index],
                Some("client".into()),
                Some("existing".into()),
                true,
            )
            .await
            .unwrap();
        assert!(kernel.list_devices().await.unwrap().is_empty());
        let outcome = call(&service, pair(1, peers)).await;
        assert_eq!(outcome["receipt"]["error"]["code"], "conflict", "{outcome}");
        assert_eq!(count(dir.path()), 1);
        assert_eq!(call(&service, pair(1, peers)).await, outcome);
        let pins: i64 = db(dir.path())
            .query_row("SELECT count(*) FROM paired_policy_pins", [], |r| r.get(0))
            .unwrap();
        assert_eq!(pins, 0);
    }
}

#[tokio::test]
async fn competing_admissions_and_legacy_setter_never_rebind() {
    let dir = tempfile::tempdir().unwrap();
    let peers = peers();
    let (kernel, service) = open(dir.path(), SecretKey::generate().public(), &peers);
    let (a, b) = tokio::join!(
        call(&service, pair(1, peers)),
        call(&service, pair(2, peers))
    );
    assert_eq!(
        [&a, &b]
            .iter()
            .filter(|v| v["receipt"]["state"] == "applied")
            .count(),
        1
    );
    assert_eq!(count(dir.path()), 2);
    assert!(
        kernel
            .set_peer_policy(
                peers[0],
                Some("client".into()),
                Some("changed".into()),
                true
            )
            .await
            .is_err()
    );
    assert_eq!(
        call(
            &service,
            req(3, "peer.policy.set", policy(peers[0], "changed"))
        )
        .await["receipt"]["state"],
        "failed"
    );
    kernel
        .set_peer_policy(peers[0], Some("pod".into()), Some("one".into()), false)
        .await
        .unwrap();
    assert!(
        db(dir.path())
            .execute(
                "DELETE FROM peer_policies WHERE peer=?1",
                [peers[0].to_string()]
            )
            .is_err()
    );
    assert!(
        db(dir.path())
            .execute(
                "UPDATE peer_policies SET node_id='changed' WHERE peer=?1",
                [peers[0].to_string()]
            )
            .is_err()
    );
}

#[tokio::test]
async fn concurrency_against_policy_set_has_only_serial_outcomes() {
    let dir = tempfile::tempdir().unwrap();
    let peers = peers();
    let (_, service) = open(dir.path(), SecretKey::generate().public(), &peers);
    let (a, b) = tokio::join!(
        call(&service, pair(1, peers)),
        call(
            &service,
            req(2, "peer.policy.set", policy(peers[0], "other"))
        )
    );
    if a["receipt"]["state"] == "applied" {
        assert_eq!(b["receipt"]["state"], "failed");
        assert_eq!(count(dir.path()), 2);
    } else {
        assert_eq!(b["receipt"]["state"], "applied");
        assert_eq!(count(dir.path()), 1);
    }
}

#[tokio::test]
async fn identical_retry_mismatch_restart_lookup_and_authorization() {
    let dir = tempfile::tempdir().unwrap();
    let peers = peers();
    let hub = SecretKey::generate().public();
    let (kernel, service) = open(dir.path(), hub, &peers);
    let request = pair(1, peers);
    let outcome = call(&service, request.clone()).await;
    assert_eq!(outcome["receipt"]["state"], "applied", "{outcome}");
    assert_eq!(call(&service, request.clone()).await, outcome);
    let mut changed = request.value().clone();
    changed["params"]["policies"][1]["node_id"] = json!("different");
    assert_eq!(
        call(
            &service,
            Request::parse(&serde_json::to_vec(&changed).unwrap()).unwrap()
        )
        .await["error"]["code"],
        "conflict"
    );
    let lookup = req(
        2,
        "issuance.get",
        json!({"operation_id":request.value()["operation_id"]}),
    );
    assert_eq!(
        call_as(&service, lookup.clone(), 101).await["error"]["code"],
        "permission_denied"
    );
    let mut limited = provision(&peers);
    limited.operations = vec!["issuance.get".into()];
    let limited = Service::new(kernel.clone(), 100, limited).unwrap();
    assert_eq!(
        call(&limited, lookup.clone()).await["error"]["code"],
        "permission_denied"
    );
    drop(limited);
    drop(service);
    drop(kernel);
    let (_, service) = open(dir.path(), hub, &peers);
    assert_eq!(call(&service, lookup).await, outcome);
    assert_eq!(call(&service, request).await, outcome);
    assert_eq!(count(dir.path()), 2);
    assert_eq!(
        call(
            &service,
            req(4, "issuance.get", json!({"operation_id":"ff".repeat(16)}))
        )
        .await["error"]["code"],
        "permission_denied"
    );
}

#[tokio::test]
async fn lost_reply_before_after_commit_and_queued_restart() {
    let dir = tempfile::tempdir().unwrap();
    let peers = peers();
    let hub = SecretKey::generate().public();
    let (kernel, service) = open(dir.path(), hub, &peers);
    let request = pair(1, peers);
    // Fail the SECOND insert: first insert, pins and terminal receipt must roll back.
    db(dir.path()).execute_batch(&format!("CREATE TRIGGER fail_pair BEFORE INSERT ON peer_policies WHEN NEW.peer='{}' BEGIN SELECT RAISE(ABORT,'injected'); END;",peers[1])).unwrap();
    let uncertain = call(&service, request.clone()).await;
    assert_eq!(uncertain["receipt"]["state"], "queued", "{uncertain}");
    assert_eq!(count(dir.path()), 0);
    let lookup = req(
        2,
        "issuance.get",
        json!({"operation_id":request.value()["operation_id"]}),
    );
    assert_eq!(call(&service, lookup.clone()).await, uncertain);
    drop(service);
    drop(kernel);
    let (_, service) = open(dir.path(), hub, &peers);
    assert_eq!(call(&service, lookup.clone()).await, uncertain);
    db(dir.path())
        .execute_batch("DROP TRIGGER fail_pair")
        .unwrap();
    // Drop the successful reply; read-only lookup reconciles the original commit.
    drop(call(&service, request.clone()).await);
    let applied = call(&service, lookup).await;
    assert_eq!(applied["receipt"]["state"], "applied");
    assert_eq!(call(&service, request).await, applied);
    assert_eq!(count(dir.path()), 2);
}

#[tokio::test]
async fn invite_partial_uncertain_recovery_is_hash_only_and_does_not_rearm() {
    use sha2::{Digest, Sha256};
    let dir = tempfile::tempdir().unwrap();
    let peers = peers();
    let hub = SecretKey::generate().public();
    let (kernel, service) = open(dir.path(), hub, &peers);
    assert_eq!(
        call(&service, pair(1, peers)).await["receipt"]["state"],
        "applied"
    );
    let window = req(2, "enrollment.window", json!({"duration_ms":60000}));
    assert_eq!(
        call(&service, window.clone()).await["receipt"]["state"],
        "applied"
    );
    let secret = "42".repeat(32);
    let hash = hex::encode(Sha256::digest(secret.as_bytes()));
    let invite = req(
        3,
        "enrollment.invite",
        json!({"window_id":window.value()["operation_id"],"expected_device":peers[0].to_string(),"secret_sha256":hash,"ttl_ms":60000,"grants":[]}),
    );
    db(dir.path()).execute_batch("CREATE TRIGGER fail_invite BEFORE INSERT ON audit WHEN json_extract(NEW.record,'$.method')='operator.finish' BEGIN SELECT RAISE(ABORT,'injected'); END;").unwrap();
    let queued = call(&service, invite.clone()).await;
    assert_eq!(queued["receipt"]["state"], "queued");
    assert_eq!(count(dir.path()), 2); // Policy admission is independently committed, not enrollment.
    db(dir.path())
        .execute_batch("DROP TRIGGER fail_invite")
        .unwrap();
    let applied = call(&service, invite.clone()).await;
    assert_eq!(applied["receipt"]["state"], "applied", "{applied}");
    let lookup = req(
        4,
        "issuance.get",
        json!({"operation_id":invite.value()["operation_id"]}),
    );
    let result = call(&service, lookup.clone()).await;
    assert_eq!(result, applied);
    assert!(!result.to_string().contains(&hash));
    assert!(!result.to_string().contains(&secret));
    assert_eq!(
        call_as(&service, lookup.clone(), 101).await["error"]["code"],
        "permission_denied"
    );
    drop(service);
    drop(kernel);
    let (_, service) = open(dir.path(), hub, &peers);
    assert_eq!(call(&service, lookup).await, applied);
    assert_eq!(call(&service, invite).await, applied); // Historical commit, not a new active window.
}
