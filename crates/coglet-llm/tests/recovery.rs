//! Synthetic SQLite recovery only, not an authenticated runtime driver proof.
use coglet_llm::{
    Admission, Call, Completion, Gateway, Route,
    recovery::{AdmissionError, AdmissionOutcome, RequestState},
};
use serde_json::json;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

struct Db(PathBuf);
impl Db {
    fn new(label: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "llm-exact-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
    fn path(&self) -> PathBuf {
        self.0.join("gateway.db")
    }
}
impl Drop for Db {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}
fn open(path: &Path) -> Gateway {
    open_route(path, "fake-v1", 10)
}
fn open_route(path: &Path, provider: &str, ceiling: i64) -> Gateway {
    Gateway::open(
        path,
        BTreeMap::from([(
            "small".into(),
            Route {
                provider: provider.into(),
                ceiling,
            },
        )]),
    )
    .unwrap()
}
fn call(n: u64) -> Call {
    Call {
        coglet: format!("coglet:{}", "a".repeat(64)),
        provider: "fake-v1".into(),
        ceiling: 10,
        request: json!({"id":format!("{n:032x}"),"correlation_id":"c".repeat(32),"capability":"llm.complete","model":"small","input":{"prompt":"synthetic"}}),
    }
}
fn auth(c: &Call) -> Admission<'_> {
    Admission {
        coglet: &c.coglet,
        llm_complete_granted: true,
    }
}
fn id(c: &Call) -> &str {
    c.request["id"].as_str().unwrap()
}
fn answer(c: &Call) -> coglet_llm::Result<Completion> {
    Ok(Completion {
        reply: json!({"request_id":id(c),"status":"succeeded","output":{"text":"synthetic reply"}}),
        cost: 7,
    })
}
fn state(g: &Gateway, c: &Call) -> RequestState {
    g.request_state(&c.coglet, id(c)).unwrap().unwrap().state
}
fn retry(g: &mut Gateway, c: &Call) {
    let before = g.ledger(&c.coglet).unwrap();
    let expected = state(g, c);
    assert_eq!(
        g.enqueue_exact_at(
            Admission {
                coglet: &c.coglet,
                llm_complete_granted: false
            },
            c,
            100
        )
        .unwrap_err(),
        AdmissionError::PermissionDenied,
    );
    let mut mismatch = c.clone();
    mismatch.request["input"] = json!({"prompt":"different synthetic request"});
    assert_eq!(
        g.enqueue_exact_at(auth(c), &mismatch, 100).unwrap_err(),
        AdmissionError::RequestMismatch
    );
    // Backwards/overflow clock does not mutate an already accepted admission.
    let AdmissionOutcome::Existing(old) = g.enqueue_exact_at(auth(c), c, u64::MAX).unwrap() else {
        panic!("not existing")
    };
    assert_eq!(old.state, expected);
    assert_eq!(old.call.request, c.request);
    assert_eq!(g.ledger(&c.coglet).unwrap(), before);
    assert_eq!(state(g, c), expected);
}

#[test]
fn exact_retry_reopens_queued_uncertain_terminal_intent_and_confirmed() {
    let db = Db::new("states");
    let path = db.path();
    let c = call(1);
    let mut g = open(&path);
    g.set_budget(&c.coglet, 10).unwrap();
    assert!(g.request_state(&c.coglet, id(&c)).unwrap().is_none());
    assert!(matches!(
        g.enqueue_exact_at(auth(&c), &c, 100).unwrap(),
        AdmissionOutcome::Inserted(_)
    ));
    drop(g);
    let mut g = open(&path);
    assert_eq!(state(&g, &c), RequestState::Queued);
    retry(&mut g, &c);
    assert!(
        g.enqueue(auth(&c), &c.request).is_err(),
        "legacy duplicate still conflicts"
    );
    let mut attempts = 0;
    assert!(
        g.dispatch_next_checked(
            |_| Ok(()),
            |_| {
                attempts += 1;
                Err("ambiguous synthetic receipt".into())
            }
        )
        .is_err()
    );
    assert_eq!(attempts, 1);
    drop(g);
    let mut g = open(&path);
    assert_eq!(state(&g, &c), RequestState::Uncertain);
    retry(&mut g, &c);
    assert!(
        !g.dispatch_next_checked(|_| panic!("no queued work"), |_| panic!("no resend"))
            .unwrap()
    );
    assert_eq!(g.ledger(&c.coglet).unwrap().reserved, 10);
    g.reconcile(&c.coglet, id(&c), answer(&c).unwrap()).unwrap();
    let terminal = state(&g, &c);
    assert!(matches!(terminal, RequestState::Terminal { cost: 7, .. }));
    drop(g);
    let mut g = open(&path);
    retry(&mut g, &c);
    assert_eq!(state(&g, &c), terminal);
    let delivery = g
        .reply_delivery(
            &c.coglet,
            id(&c),
            &format!("hub:{}", "1".repeat(64)),
            &"7".repeat(32),
            5,
            8,
        )
        .unwrap();
    assert!(delivery.message.get("index").is_none());
    let intent = state(&g, &c);
    assert!(matches!(intent, RequestState::DeliveryIntent { .. }));
    drop(g);
    let mut g = open(&path);
    retry(&mut g, &c);
    assert_eq!(state(&g, &c), intent);
    assert!(g.replay_inbox(&c.coglet, id(&c)).is_err());
    // Synthetic receiver fixture supplies an allocated line; API never chooses index.
    let mut message = delivery.message;
    message["index"] = json!(41);
    let mut line = serde_json::to_vec(&message).unwrap();
    line.push(b'\n');
    g.record_inbox(&c.coglet, id(&c), &line).unwrap();
    drop(g);
    let mut g = open(&path);
    retry(&mut g, &c);
    assert!(
        matches!(state(&g, &c), RequestState::ConfirmedInbox { line: actual, .. } if actual == line)
    );
    assert_eq!(g.replay_inbox(&c.coglet, id(&c)).unwrap(), line);
    assert!(
        !g.dispatch_next(|_| panic!("no provider after settlement"))
            .unwrap()
    );
    assert_eq!(g.ledger(&c.coglet).unwrap().spent, 7);
    assert_eq!(g.ledger(&c.coglet).unwrap().reserved, 0);
}

#[test]
fn exact_mismatch_and_revoked_admission_fail_without_side_effects() {
    let db = Db::new("mismatch");
    let path = db.path();
    let c = call(1);
    let mut g = open(&path);
    g.set_budget(&c.coglet, 100).unwrap();
    g.enqueue_exact_at(auth(&c), &c, 100).unwrap();
    for (field, value) in [
        ("input", json!({"prompt":"different"})),
        ("correlation_id", json!("d".repeat(32))),
    ] {
        let mut changed = c.clone();
        changed.request[field] = value;
        assert_eq!(
            g.enqueue_exact_at(auth(&c), &changed, 100).unwrap_err(),
            AdmissionError::RequestMismatch
        );
    }
    let mut changed = c.clone();
    changed.request["model"] = json!("other");
    assert_eq!(
        g.enqueue_exact_at(auth(&c), &changed, 100).unwrap_err(),
        AdmissionError::RouteMismatch
    );
    let mut changed = c.clone();
    changed.coglet = format!("coglet:{}", "b".repeat(64));
    assert_eq!(
        g.enqueue_exact_at(auth(&c), &changed, 100).unwrap_err(),
        AdmissionError::TargetMismatch
    );
    for changed in [
        Call {
            provider: "fake-v2".into(),
            ..c.clone()
        },
        Call {
            ceiling: 11,
            ..c.clone()
        },
    ] {
        assert_eq!(
            g.enqueue_exact_at(auth(&c), &changed, 100).unwrap_err(),
            AdmissionError::RouteMismatch
        );
    }
    assert_eq!(
        g.enqueue_exact_at(
            Admission {
                coglet: &c.coglet,
                llm_complete_granted: false
            },
            &c,
            100
        )
        .unwrap_err(),
        AdmissionError::PermissionDenied
    );
    drop(g);
    for (provider, ceiling) in [("fake-v2", 10), ("fake-v1", 11)] {
        let mut g = open_route(&path, provider, ceiling);
        // Caller updating its expected pin cannot adopt a different admitted route.
        let changed = Call {
            provider: provider.into(),
            ceiling,
            ..c.clone()
        };
        assert_eq!(
            g.enqueue_exact_at(auth(&c), &changed, 100).unwrap_err(),
            AdmissionError::RouteMismatch
        );
        assert_eq!(g.ledger(&c.coglet).unwrap().reserved, 10);
    }
    let mut g = open(&path);
    retry(&mut g, &c);
    assert!(
        g.request_state(&format!("coglet:{}", "b".repeat(64)), id(&c))
            .unwrap()
            .is_none()
    );
}

#[test]
fn concurrent_exact_admission_reserves_and_counts_once() {
    let db = Db::new("concurrent");
    let path = db.path();
    let c = call(1);
    let mut g = open(&path);
    g.set_budget(&c.coglet, 10).unwrap();
    g.set_rate_limit(&c.coglet, 1, 1000).unwrap();
    let first = open(&path);
    let second = open(&path);
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    let handles: Vec<_> = [first, second]
        .into_iter()
        .map(|mut gateway| {
            let barrier = barrier.clone();
            let c = c.clone();
            std::thread::spawn(move || {
                barrier.wait();
                gateway.enqueue_exact_at(auth(&c), &c, 100).unwrap()
            })
        })
        .collect();
    let outcomes: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(
        outcomes
            .iter()
            .filter(|o| matches!(o, AdmissionOutcome::Inserted(_)))
            .count(),
        1
    );
    assert_eq!(
        outcomes
            .iter()
            .filter(|o| matches!(o, AdmissionOutcome::Existing(_)))
            .count(),
        1
    );
    assert_eq!(g.ledger(&c.coglet).unwrap().reserved, 10);
    g.dispatch_next_checked(|_| Ok(()), answer).unwrap();
    assert!(
        !g.dispatch_next(|_| panic!("only one queued request"))
            .unwrap()
    );
    let sql = rusqlite::Connection::open(&path).unwrap();
    let count: i64 = sql
        .query_row("SELECT calls FROM policies", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 1);
}

#[test]
fn duplicate_preserves_rate_cache_binding_and_current_dispatch_authority() {
    let db = Db::new("policy");
    let path = db.path();
    let c = call(1);
    let mut g = open(&path);
    g.set_budget(&c.coglet, 100).unwrap();
    g.set_rate_limit(&c.coglet, 2, 1000).unwrap();
    g.set_cache_revision(&c.coglet, Some("v1")).unwrap();
    g.enqueue_exact_at(auth(&c), &c, 100).unwrap();
    g.set_cache_revision(&c.coglet, Some("v2")).unwrap();
    drop(g);
    let mut g = open(&path);
    let mut other = open(&path);
    retry(&mut g, &c);
    retry(&mut other, &c);
    let sql = rusqlite::Connection::open(&path).unwrap();
    let (count, revision): (i64, String) = sql.query_row("SELECT p.calls,b.revision FROM policies p JOIN cache_bindings b USING(coglet) WHERE b.id=?", [id(&c)], |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
    assert_eq!((count, revision), (1, "v1".into()));
    g.dispatch_next_checked(|_| Ok(()), answer).unwrap();
    g.set_cache_revision(&c.coglet, Some("v1")).unwrap();
    let second = call(2);
    g.enqueue_exact_at(auth(&second), &second, 101).unwrap();
    retry(&mut other, &second);
    assert!(
        g.enqueue_exact_at(auth(&c), &call(3), 102).is_err(),
        "only two real admissions fit"
    );
    // Cache hit still checks current authority and becomes uncertain on refusal.
    assert!(
        g.dispatch_next_checked(
            |_| Err("revoked".into()),
            |_| panic!("cache or provider must not bypass check")
        )
        .is_err()
    );
    drop(other);
    drop(g);
    let mut g = open(&path);
    assert_eq!(state(&g, &second), RequestState::Uncertain);
    retry(&mut g, &second);
    assert!(
        !g.dispatch_next(|_| panic!("uncertain cache hit must not requeue"))
            .unwrap()
    );
    assert_eq!(g.ledger(&c.coglet).unwrap().reserved, 10);
    assert_eq!(g.ledger(&c.coglet).unwrap().spent, 7);
    let count: i64 = sql
        .query_row("SELECT count(*) FROM response_cache", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 1);
    drop(sql);
}
