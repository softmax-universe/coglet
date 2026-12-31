#![cfg(unix)]
// Exercise independent kernel connections, not only the in-process State mutex.
use coglet_hub::{
    Kernel,
    operator::{
        PeerIdentity, Request,
        server::Handler,
        service::{Provisioning, Service},
    },
};
use iroh::{EndpointId, SecretKey};
use serde_json::{Value, json};
use std::sync::Arc;
fn request(id: u8, op: &str, params: Value) -> Value {
    json!({"version":"local-1","operation_id":format!("{id:032x}"),"op":op,"timeout_ms":1000,"params":params})
}
fn parse(v: &Value) -> Request {
    Request::parse(&serde_json::to_vec(v).unwrap()).unwrap()
}
fn policy(p: EndpointId, n: &str) -> Value {
    json!({"peer":p.to_string(),"node_id":n,"role":"pod","browser_allowed":false})
}
fn pair(id: u8, a: EndpointId, b: EndpointId) -> Value {
    request(
        id,
        "peer.policy.admit_pair",
        json!({"policies":[policy(a,"one"),policy(b,"two")]}),
    )
}
fn service(kernel: Kernel) -> Service {
    let p:Provisioning=serde_json::from_value(json!({"uid":100,"actor":format!("coglet:{}","11".repeat(32)),"operations":["peer.policy.admit_pair","issuance.get"],"max_window_ms":0,"grants":[]})).unwrap();
    Service::new(kernel, 100, p).unwrap()
}
async fn call(s: &Service, v: &Value) -> Value {
    s.admit(
        PeerIdentity {
            uid: 100,
            gid: None,
            pid: None,
        },
        parse(v),
    )
    .await
    .unwrap()
    .response(tokio::time::Instant::now())
    .await
    .unwrap()
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn separate_sqlite_connections_compete_for_overlapping_pair() {
    let root = tempfile::tempdir().unwrap();
    let hub = SecretKey::generate().public();
    let k1 = Kernel::open(root.path(), hub, Arc::new(|| Some(10))).unwrap();
    let k2 = Kernel::open(root.path(), hub, Arc::new(|| Some(10))).unwrap();
    let a = SecretKey::generate().public();
    let b = SecretKey::generate().public();
    let c = SecretKey::generate().public();
    let s1 = service(k1);
    let s2 = service(k2);
    let p1 = pair(1, a, b);
    let p2 = pair(2, a, c);
    let (r1, r2) = tokio::join!(call(&s1, &p1), call(&s2, &p2));
    // A busy connection can return queued; original-ID retry resolves it.
    let r1 = if r1["receipt"]["state"] == "queued" {
        call(&s1, &p1).await
    } else {
        r1
    };
    let r2 = if r2["receipt"]["state"] == "queued" {
        call(&s2, &p2).await
    } else {
        r2
    };
    assert_eq!(
        [&r1, &r2]
            .iter()
            .filter(|r| r["receipt"]["state"] == "applied")
            .count(),
        1,
        "{r1} {r2}"
    );
    let loser = if r1["receipt"]["state"] == "applied" {
        r2
    } else {
        r1
    };
    assert_eq!(loser["receipt"]["error"]["code"], "conflict");
    let db = rusqlite::Connection::open(root.path().join("kernel.db")).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM peer_policies", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        2
    );
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn independent_policy_writer_is_serialized_with_pair() {
    let root = tempfile::tempdir().unwrap();
    let hub = SecretKey::generate().public();
    let k1 = Kernel::open(root.path(), hub, Arc::new(|| Some(10))).unwrap();
    let k2 = Kernel::open(root.path(), hub, Arc::new(|| Some(10))).unwrap();
    let a = SecretKey::generate().public();
    let b = SecretKey::generate().public();
    let s = service(k1);
    let p = pair(1, a, b);
    let (r, set) = tokio::join!(
        call(&s, &p),
        k2.set_peer_policy(a, Some("client".into()), Some("other".into()), false)
    );
    let r = if r["receipt"]["state"] == "queued" {
        call(&s, &p).await
    } else {
        r
    };
    let db = rusqlite::Connection::open(root.path().join("kernel.db")).unwrap();
    let n: i64 = db
        .query_row("SELECT count(*) FROM peer_policies", [], |r| r.get(0))
        .unwrap();
    if r["receipt"]["state"] == "applied" {
        assert!(set.is_err());
        assert_eq!(n, 2);
    } else {
        assert!(set.is_ok());
        assert_eq!(n, 1);
    }
}
#[tokio::test]
async fn failure_before_durable_admission_does_not_allocate_id() {
    let root = tempfile::tempdir().unwrap();
    let hub = SecretKey::generate().public();
    let s = service(Kernel::open(root.path(), hub, Arc::new(|| Some(10))).unwrap());
    let p = pair(
        1,
        SecretKey::generate().public(),
        SecretKey::generate().public(),
    );
    let db = rusqlite::Connection::open(root.path().join("kernel.db")).unwrap();
    db.execute_batch("CREATE TRIGGER fail_admission BEFORE INSERT ON audit WHEN json_extract(NEW.record,'$.method')='operator.admit' BEGIN SELECT RAISE(ABORT,'injected'); END;").unwrap();
    let failed = call(&s, &p).await;
    assert!(failed["receipt"].is_null());
    assert_eq!(
        db.query_row("SELECT count(*) FROM operator_operations", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM peer_policies", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    let get = request(2, "issuance.get", json!({"operation_id":p["operation_id"]}));
    assert_eq!(call(&s, &get).await["error"]["code"], "permission_denied");
    db.execute_batch("DROP TRIGGER fail_admission").unwrap();
    assert_eq!(call(&s, &p).await["receipt"]["state"], "applied");
}
#[test]
fn paired_schema_is_closed_and_requires_two_distinct_immutable_bindings() {
    let a = SecretKey::generate().public();
    let b = SecretKey::generate().public();
    let good = pair(1, a, b);
    assert!(Request::parse(&serde_json::to_vec(&good).unwrap()).is_ok());
    for bad in [
        {
            let mut v = good.clone();
            v["params"]["extra"] = json!(true);
            v
        },
        {
            let mut v = good.clone();
            v["params"]["policies"][0]["extra"] = json!(true);
            v
        },
        {
            let mut v = good.clone();
            v["params"]["policies"][0]["role"] = Value::Null;
            v
        },
        {
            let mut v = good.clone();
            v["params"]["policies"][1]["node_id"] = Value::Null;
            v
        },
        pair(1, a, a),
        {
            let mut v = good.clone();
            v["params"]["policies"] = json!([policy(a, "one")]);
            v
        },
    ] {
        assert!(
            Request::parse(&serde_json::to_vec(&bad).unwrap()).is_err(),
            "{bad}"
        );
    }
}
