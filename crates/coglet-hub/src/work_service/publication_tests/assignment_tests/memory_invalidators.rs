//! Actual installed Adapter/AF_UNIX owner + OS-credential operator. Memory grant
//! is synthetic and NOT a dependency of this NONPRIVATE Work assignment. These
//! controls qualify local invalidator ordering, not private/provider authority.
use super::*;
use crate::memory_boundary::{AccessGrant, Purpose, SourceBinding};

fn unix_now() -> Option<u64> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|v| v.as_secs())
}

fn memory(root: &Path, w: &Witness) -> (AccessGrant, Operator, Value) {
    let grant = AccessGrant {
        source: SourceBinding {
            source: "synthetic-memory".into(),
            target: w.target.clone(),
            owner: "synthetic-owner".into(),
            scope: "synthetic-scope".into(),
            generation: 1,
        },
        actor: w.scope.actor.clone(),
        purpose: Purpose::Query,
        generation: 1,
        expires_unix_s: unix_now().unwrap() + 3600,
    };
    let mut store = Store::open(root.join("kernel.db")).unwrap();
    store.memory_bind_source(&grant.source).unwrap();
    store.memory_provision_grant(&grant, unix_now()).unwrap();
    let operator = Operator::with_clock(
        root,
        w,
        json!({"uid":tests::uid(),
        "actor":format!("coglet:{}","11".repeat(32)), "operations":["memory.grant.revoke"],
        "max_window_ms":0,"grants":[],"memory_sources":[{"source":grant.source,
            "operations":["memory.grant.revoke"],"grants":[{"actor":grant.actor,
                "purpose":grant.purpose,"max_expires_unix_s":grant.expires_unix_s}]}]}),
        Arc::new(unix_now),
    );
    let mut revoked = grant.clone();
    revoked.generation = 2;
    revoked.expires_unix_s = 0;
    let request = json!({"version":"local-1","operation_id":"97".repeat(16),
        "op":"memory.grant.revoke","timeout_ms":1000,"params":revoked});
    (grant, operator, request)
}
fn current(path: &Path) -> AccessGrant {
    let db = rusqlite::Connection::open(path).unwrap();
    let body: String = db
        .query_row("SELECT body FROM scoped_memory_grants", [], |r| r.get(0))
        .unwrap();
    serde_json::from_str(&body).unwrap()
}
#[test]
fn executor_memory_revoke_after_entry_denies_first_byte_before_original_receipt() {
    use std::io::Read;
    let (root, mut adapter, peer, witness, _) = ready_executor();
    let path = root.path().join("kernel.db");
    let (grant, operator, request) = memory(root.path(), &witness);
    let operator = Arc::new(operator);
    let op = operator.clone();
    let req = request.clone();
    let p = path.clone();
    let original = grant.clone();
    adapter.link.before_report_write = Some(Box::new(move |offset| {
        assert_eq!(offset, 0);
        assert_eq!(active(&p), 1);
        let mut other = Store::open(&p).unwrap();
        assert!(matches!(
            other.memory_revoke_grant(&original, 2, unix_now()),
            Err(Error::Storage(_))
        ));
        assert!(matches!(
            other.memory_fence_source(&original.source),
            Err(Error::Storage(_))
        ));
        let queued = op.call(&req);
        assert_eq!(queued["receipt"]["state"], "queued", "{queued}");
        assert_eq!(queued["receipt"]["operation_id"], req["operation_id"]);
        assert_eq!(current(&p), original, "no premature configuration effect");
    }));
    assert!(matches!(adapter.deliver_one(), Err(Error::Unavailable)));
    peer.stream.set_nonblocking(false).unwrap();
    peer.stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut byte = [0];
    let mut stream = &peer.stream;
    assert_eq!(
        stream.read(&mut byte).unwrap(),
        0,
        "actual closed fd, no first assignment byte"
    );
    assert_eq!(
        active(&path),
        1,
        "fd shutdown alone does not drop its registered owner"
    );
    assert_eq!(operator.call(&request)["receipt"]["state"], "queued");
    drop(adapter);
    assert_eq!(active(&path), 0);
    let applied = operator.call(&request);
    assert_eq!(applied["receipt"]["state"], "applied", "{applied}");
    assert_eq!(applied["receipt"]["operation_id"], request["operation_id"]);
    assert_eq!(
        (current(&path).generation, current(&path).expires_unix_s),
        (2, 0)
    );
    assert_eq!(operator.call(&request), applied);
}

#[test]
fn executor_memory_revoke_waits_for_closed_fd_and_extra_owner_after_terminal() {
    use std::io::Read;
    let (root, mut adapter, mut peer, witness, work) = ready_executor();
    let path = root.path().join("kernel.db");
    let (grant, operator, request) = memory(root.path(), &witness);
    assert!(adapter.deliver_one().unwrap());
    let frame = peer.recv(Duration::from_secs(5)).unwrap().unwrap();
    assert_eq!(frame["body"]["kind"], "intent.assign");
    assert_eq!(frame["body"]["payload"], work);
    let extra = adapter.link.publications[0].clone();
    complete(&mut adapter, &work);
    assert_eq!(
        peer.recv(Duration::from_secs(5)).unwrap().unwrap()["type"],
        "accept"
    );
    adapter.deliver_outcomes().unwrap();
    assert_eq!(
        peer.recv(Duration::from_secs(5)).unwrap().unwrap()["body"]["kind"],
        "action.outcome"
    );
    let mut other = Store::open(&path).unwrap();
    assert!(other.memory_revoke_grant(&grant, 2, unix_now()).is_err());
    let queued = operator.call(&request);
    assert_eq!(queued["receipt"]["state"], "queued", "{queued}");
    assert_eq!(current(&path), grant);
    assert!(adapter.link.check_publications().is_err());
    drop(adapter);
    peer.stream.set_nonblocking(false).unwrap();
    peer.stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut stream = &peer.stream;
    assert_eq!(
        stream.read(&mut [0]).unwrap(),
        0,
        "observe actual EOF before last-owner retirement"
    );
    assert_eq!(active(&path), 1);
    assert_eq!(operator.call(&request), queued);
    assert_eq!(current(&path), grant);
    drop(extra);
    assert_eq!(active(&path), 0);
    // Inject final audit failure: revoke/history/drain/receipt MUST all roll back.
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TRIGGER injected_finish BEFORE INSERT ON audit WHEN json_extract(NEW.record,'$.method')='operator.finish' BEGIN SELECT RAISE(ABORT,'finish audit'); END").unwrap();
    assert_eq!(operator.call(&request), queued);
    assert_eq!(current(&path), grant);
    let counts: (i64,i64) = db.query_row("SELECT (SELECT COUNT(*) FROM scoped_memory_grant_history),(SELECT COUNT(*) FROM proto_publication_drains WHERE completed=0)", [], |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
    assert_eq!(counts, (1, 1));
    db.execute_batch("DROP TRIGGER injected_finish").unwrap();
    let applied = operator.call(&request);
    assert_eq!(applied["receipt"]["state"], "applied", "{applied}");
    assert_eq!(applied["receipt"]["operation_id"], request["operation_id"]);
    drop(other);
    let _reopened = Store::open(&path).unwrap();
    assert_eq!(
        (current(&path).generation, current(&path).expires_unix_s),
        (2, 0)
    );
    let count: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM scoped_memory_grant_history",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 2);
    assert_eq!(operator.call(&request), applied);
}
