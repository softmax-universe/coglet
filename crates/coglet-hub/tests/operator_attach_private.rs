//! ADR-0047 private observation custody (store layer of attach).
use coglet_hub::{
    Store,
    operator::{PeerIdentity, Request, private::RESULT_BOUND},
};
use serde_json::{Value, json};

fn peer() -> PeerIdentity {
    PeerIdentity {
        uid: 7,
        gid: None,
        pid: None,
    }
}
fn req(id: &str, tail: bool) -> Request {
    let (device, target) = ("11".repeat(32), format!("coglet:{}", "22".repeat(32)));
    let (op, params) = if tail {
        (
            "manage.tail_log",
            json!({"device":device,"target":target,"tail":{"from_offset":10}}),
        )
    } else {
        (
            "manage.read",
            json!({"device":device,"target":target,
            "read":{"path":"/logs/a.jsonl","offset":0,"limit":1024}}),
        )
    };
    Request::parse(
        &serde_json::to_vec(&json!({"version":"local-2","operation_id":id,
            "op":op,"timeout_ms":100,"params":params}))
        .unwrap(),
    )
    .unwrap()
}
fn tail_result() -> Value {
    json!({"hex":"6162","next_offset":12})
}

#[test]
fn operator_attach_private_result_atomicity() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.sqlite");
    let id = "ab".repeat(16);
    let r = req(&id, true);
    let mut store = Store::open(&path).unwrap();
    // No reservation without admission.
    assert!(store.attach_reserve(7, &r, 4 * RESULT_BOUND).is_err());
    store.operator_admit(peer(), &r).unwrap();
    store.attach_reserve(7, &r, 4 * RESULT_BOUND).unwrap();
    store.attach_reserve(7, &r, 4 * RESULT_BOUND).unwrap(); // idempotent
    assert_eq!(store.attach_reserved_bytes().unwrap(), RESULT_BOUND);
    // Shape/offset-consistency failures never commit or leak.
    for bad in [
        json!({"hex":"6162","next_offset":13}),
        json!({"hex":"6","next_offset":10}),
        json!({"hex":"6A","next_offset":11}),
        json!({"hex":"6162","next_offset":12,"x":1}),
        json!({"text":"x"}),
    ] {
        assert!(store.attach_commit(7, &r, bad).is_err());
    }
    let done = store.attach_commit(7, &r, tail_result()).unwrap();
    assert_eq!(done["receipt"]["state"], "applied");
    assert_eq!(done["result"], tail_result());
    drop(store);

    // Reopen: receipt row holds no payload; exact retry returns the original.
    let mut store = Store::open(&path).unwrap();
    let raw = rusqlite::Connection::open(&path).unwrap();
    let resp: String = raw
        .query_row("SELECT response FROM operator_operations", [], |r| r.get(0))
        .unwrap();
    let audit: String = raw
        .query_row("SELECT group_concat(record) FROM audit", [], |r| r.get(0))
        .unwrap();
    assert!(!resp.contains("6162") && !audit.contains("6162"));
    drop(raw);
    let again = store.attach_retrieve(7, &r).unwrap();
    assert_eq!(again["result"], tail_result());
    assert_eq!(again["receipt"], done["receipt"]);

    // Purge keeps the receipt/ID tombstone, deletes bytes, releases quota,
    // and a retry is permission-denied (never resampled).
    let device = "11".repeat(32);
    assert_eq!(store.attach_purge(7, &device, None).unwrap(), 1);
    assert_eq!(store.attach_reserved_bytes().unwrap(), 0);
    assert!(store.attach_retrieve(7, &r).is_err());
    assert!(store.attach_commit(7, &r, tail_result()).is_err());
}

#[test]
fn operator_attach_private_quota_and_failure_release() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path().join("store.sqlite")).unwrap();
    let quota = RESULT_BOUND + RESULT_BOUND / 2; // room for exactly one
    let (a, b) = (req(&"a1".repeat(16), true), req(&"b2".repeat(16), false));
    store.operator_admit(peer(), &a).unwrap();
    store.operator_admit(peer(), &b).unwrap();
    store.attach_reserve(7, &a, quota).unwrap();
    assert!(store.attach_reserve(7, &b, quota).is_err());
    let err = json!({"code":"unavailable","message":"unavailable","retryable":true,"details":{}});
    let failed = store.attach_fail(7, &a, err).unwrap();
    assert_eq!(failed["receipt"]["state"], "failed");
    assert!(failed["result"].is_null());
    assert_eq!(store.attach_reserved_bytes().unwrap(), 0);
    store.attach_reserve(7, &b, quota).unwrap();
    // A failed ID is consumed: no commit afterwards.
    assert!(store.attach_commit(7, &a, tail_result()).is_err());
}
