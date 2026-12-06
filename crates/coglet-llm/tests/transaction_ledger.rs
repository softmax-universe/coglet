//! Same-file monetary/audit composition only. NOT hub policy, live Session,
//! compiled-guest, private provider permission or native deployment qualification.
use coglet_llm::{
    Call, Completion, Gateway,
    transaction::{self, Claim},
};
use rusqlite::{Connection, TransactionBehavior};
use serde_json::json;
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Barrier},
};

struct Db(PathBuf);
impl Db {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        // SystemTime has coarser-than-call resolution on Darwin. Two fixtures
        // in one test must not alias even when they have the same timestamp.
        let sequence = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "llm-tx-{}-{}-{}",
            std::process::id(),
            sequence,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        Self(root)
    }
    fn path(&self) -> PathBuf {
        self.0.join("kernel.db")
    }
    fn open(&self) -> Connection {
        open(self.path())
    }
}
impl Drop for Db {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}
fn open(path: PathBuf) -> Connection {
    let c = Connection::open(path).unwrap();
    c.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    c.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;")
        .unwrap();
    c
}
fn call(n: u64) -> Call {
    Call {
        coglet: format!("coglet:{}", "a".repeat(64)),
        provider: "pool-fixture".into(),
        ceiling: 10,
        request: json!({"id":format!("{n:032x}"),"correlation_id":"c".repeat(32),"capability":"llm.complete","model":"small","input":{"prompt":"public fixture"}}),
    }
}
fn answer(c: &Call) -> Completion {
    Completion {
        reply: json!({"request_id":c.request["id"],"status":"succeeded","output":{"text":"public fixture answer"}}),
        cost: 7,
    }
}
fn setup(c: &mut Connection) {
    let mut tx = c
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    transaction::initialize(&mut tx).unwrap();
    transaction::set_budget(&mut tx, &call(1).coglet, 30).unwrap();
    tx.execute_batch(
        "CREATE TABLE host_audit(kind TEXT NOT NULL); CREATE TABLE unrelated(n INTEGER);",
    )
    .unwrap();
    tx.commit().unwrap();
}
fn audit(c: &Connection, kind: &str) -> coglet_llm::Result<()> {
    if c.execute("INSERT INTO host_audit VALUES(?)", [kind])
        .map_err(|_| "audit storage")?
        != 1
    {
        return Err("audit suppressed".into());
    }
    Ok(())
}
fn claim(c: &mut Connection, call: &Call) -> Claim {
    let mut tx = c
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    let result = transaction::claim(&mut tx, call, 100, |c| audit(c, "claim")).unwrap();
    tx.commit().unwrap();
    result
}
fn counts(c: &Connection) -> (i64, i64, i64, i64) {
    c.query_row("SELECT spent,reserved,(SELECT count(*) FROM requests),(SELECT count(*) FROM host_audit) FROM accounts",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap()
}
#[test]
fn outer_writer_owns_visibility_and_rollback() {
    let db = Db::new();
    let mut c = db.open();
    setup(&mut c);
    let other = db.open();
    let call = call(1);
    let mut tx = c
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    assert_eq!(
        transaction::claim(&mut tx, &call, 100, |c| audit(c, "claim")).unwrap(),
        Claim::NewlyClaimed
    );
    assert_eq!(counts(&tx), (0, 10, 1, 1));
    assert_eq!(counts(&other), (0, 0, 0, 0));
    tx.rollback().unwrap();
    assert_eq!(counts(&other), (0, 0, 0, 0));
    assert_eq!(claim(&mut c, &call), Claim::NewlyClaimed);
    let mut tx = c
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    transaction::settle(&mut tx, &call, &answer(&call), |c| audit(c, "receipt")).unwrap();
    assert_eq!(counts(&tx), (7, 0, 1, 2));
    assert_eq!(counts(&other), (0, 10, 1, 1));
    tx.rollback().unwrap();
    assert_eq!(counts(&other), (0, 10, 1, 1));
    let mut tx = c
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    transaction::settle(&mut tx, &call, &answer(&call), |c| audit(c, "receipt")).unwrap();
    tx.commit().unwrap();
    drop(c);
    drop(other);
    let g = Gateway::open(db.path(), BTreeMap::new()).unwrap();
    assert_eq!(g.ledger(&call.coglet).unwrap().spent, 7);
    assert!(
        !g.replay(&call.coglet, call.request["id"].as_str().unwrap())
            .unwrap()
            .is_empty()
    );
}
#[test]
fn claim_failure_savepoint_survives_outer_commit() {
    for operation in [
        "INSERT ON requests",
        "UPDATE ON accounts",
        "UPDATE ON requests",
        "UPDATE ON policies",
    ] {
        for failure in ["IGNORE", "ABORT,'fault'"] {
            let db = Db::new();
            let mut c = db.open();
            setup(&mut c);
            c.execute(
                "INSERT INTO policies(coglet,max_calls,window_ms) VALUES(?,2,1000)",
                [&call(1).coglet],
            )
            .unwrap();
            c.execute_batch(&format!(
                "CREATE TRIGGER fault BEFORE {operation} BEGIN SELECT RAISE({failure}); END;"
            ))
            .unwrap();
            let mut tx = c
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            assert!(
                transaction::claim(&mut tx, &call(1), 100, |c| audit(c, "claim")).is_err(),
                "{operation} {failure}"
            );
            tx.execute("INSERT INTO unrelated VALUES(1)", []).unwrap();
            tx.commit().unwrap();
            assert_eq!(counts(&c), (0, 0, 0, 0));
            assert_eq!(
                c.query_row("SELECT calls FROM policies", [], |r| r.get::<_, i64>(0))
                    .unwrap(),
                0
            );
            c.execute_batch("DROP TRIGGER fault").unwrap();
            assert_eq!(claim(&mut c, &call(1)), Claim::NewlyClaimed);
        }
    }
}
#[test]
fn settlement_failure_keeps_full_uncertain_exposure() {
    for operation in [
        "UPDATE ON accounts",
        "UPDATE ON requests",
        "INSERT ON host_audit",
    ] {
        for failure in ["IGNORE", "ABORT,'fault'"] {
            let db = Db::new();
            let mut c = db.open();
            setup(&mut c);
            let call = call(1);
            claim(&mut c, &call);
            c.execute_batch(&format!(
                "CREATE TRIGGER fault BEFORE {operation} BEGIN SELECT RAISE({failure}); END;"
            ))
            .unwrap();
            let mut tx = c
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            assert!(
                transaction::settle(&mut tx, &call, &answer(&call), |c| audit(c, "receipt"))
                    .is_err()
            );
            tx.execute("INSERT INTO unrelated VALUES(1)", []).unwrap();
            tx.commit().unwrap();
            assert_eq!(counts(&c), (0, 10, 1, 1));
            c.execute_batch("DROP TRIGGER fault").unwrap();
            drop(c);
            let mut c = db.open();
            assert_eq!(claim(&mut c, &call), Claim::AlreadyClaimed);
            let mut tx = c
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            transaction::settle(&mut tx, &call, &answer(&call), |c| audit(c, "receipt")).unwrap();
            tx.commit().unwrap();
            assert_eq!(counts(&c), (7, 0, 1, 2));
        }
    }
}
#[test]
fn claim_audit_failure_rolls_back_rate_and_reservation() {
    let db = Db::new();
    let mut c = db.open();
    setup(&mut c);
    c.execute(
        "INSERT INTO policies(coglet,max_calls,window_ms) VALUES(?,2,1000)",
        [&call(1).coglet],
    )
    .unwrap();
    let mut tx = c
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    assert!(
        transaction::claim(&mut tx, &call(1), 100, |c| {
            audit(c, "claim")?;
            Err("after audit".into())
        })
        .is_err()
    );
    tx.commit().unwrap();
    assert_eq!(counts(&c), (0, 0, 0, 0));
    assert_eq!(
        c.query_row("SELECT calls FROM policies", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(claim(&mut c, &call(1)), Claim::NewlyClaimed);
}
#[test]
fn independent_connections_claim_original_id_once() {
    let db = Db::new();
    let mut c = db.open();
    setup(&mut c);
    drop(c);
    let barrier = Arc::new(Barrier::new(3));
    let handles: Vec<_> = (0..2)
        .map(|_| {
            let path = db.path();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                let mut c = open(path);
                barrier.wait();
                claim(&mut c, &call(1))
            })
        })
        .collect();
    barrier.wait();
    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(
        results
            .iter()
            .filter(|x| **x == Claim::NewlyClaimed)
            .count(),
        1
    );
    assert_eq!(
        results
            .iter()
            .filter(|x| **x == Claim::AlreadyClaimed)
            .count(),
        1
    );
    assert_eq!(counts(&db.open()), (0, 10, 1, 1));
}
#[test]
fn exact_binding_invalid_receipt_and_terminal_retry() {
    let db = Db::new();
    let mut c = db.open();
    setup(&mut c);
    let original = call(1);
    claim(&mut c, &original);
    for field in ["provider", "ceiling", "input", "model", "correlation_id"] {
        let mut changed = original.clone();
        match field {
            "provider" => changed.provider = "other".into(),
            "ceiling" => changed.ceiling = 11,
            "input" => changed.request["input"] = json!({"prompt":"other"}),
            "model" => changed.request["model"] = json!("other"),
            _ => changed.request["correlation_id"] = json!("d".repeat(32)),
        }
        let mut tx = c
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        assert!(
            transaction::claim(&mut tx, &changed, 100, |_| panic!("duplicate callback")).is_err()
        );
        assert!(
            transaction::settle(&mut tx, &changed, &answer(&changed), |_| panic!(
                "wrong binding retention"
            ))
            .is_err()
        );
        tx.commit().unwrap();
    }
    for n in 0..4 {
        let mut receipt = answer(&original);
        match n {
            0 => receipt.cost = -1,
            1 => receipt.cost = 11,
            2 => receipt.reply["request_id"] = json!("d".repeat(32)),
            _ => receipt.reply = json!({"request_id":original.request["id"],"status":"succeeded"}),
        }
        let mut tx = c
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        assert!(
            transaction::settle(&mut tx, &original, &receipt, |_| panic!("invalid receipt"))
                .is_err()
        );
        tx.commit().unwrap();
    }
    assert_eq!(counts(&c), (0, 10, 1, 1));
    let mut tx = c
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    transaction::settle(&mut tx, &original, &answer(&original), |c| {
        audit(c, "receipt")
    })
    .unwrap();
    tx.commit().unwrap();
    let mut tx = c
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    assert_eq!(
        transaction::claim(&mut tx, &original, 100, |_| panic!("retry callback")).unwrap(),
        Claim::Terminal
    );
    assert!(
        transaction::settle(&mut tx, &original, &answer(&original), |_| panic!(
            "duplicate receipt"
        ))
        .is_err()
    );
    tx.commit().unwrap();
    assert_eq!(counts(&c), (7, 0, 1, 2));
}
#[test]
fn budget_and_rate_limits_still_apply_to_direct_claim() {
    let db = Db::new();
    let mut c = db.open();
    setup(&mut c);
    c.execute(
        "INSERT INTO policies(coglet,max_calls,window_ms) VALUES(?,1,1000)",
        [&call(1).coglet],
    )
    .unwrap();
    claim(&mut c, &call(1));
    let mut tx = c
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    assert!(transaction::claim(&mut tx, &call(2), 101, |_| panic!("rate exceeded")).is_err());
    assert!(transaction::claim(&mut tx, &call(2), 99, |_| panic!("clock rollback")).is_err());
    assert!(transaction::set_budget(&mut tx, &call(1).coglet, 9).is_err());
    transaction::set_budget(&mut tx, &call(1).coglet, 10).unwrap();
    assert!(transaction::claim(&mut tx, &call(2), 1101, |_| panic!("budget exceeded")).is_err());
    tx.commit().unwrap();
    assert_eq!(counts(&c), (0, 10, 1, 1));
}
#[test]
fn queued_legacy_and_cached_work_are_not_repurposed() {
    let db = Db::new();
    let mut c = db.open();
    setup(&mut c);
    drop(c);
    let first = call(1);
    let mut g = Gateway::open(
        db.path(),
        BTreeMap::from([(
            "small".into(),
            coglet_llm::Route {
                provider: first.provider.clone(),
                ceiling: first.ceiling,
            },
        )]),
    )
    .unwrap();
    g.enqueue_at(
        coglet_llm::Admission {
            coglet: &first.coglet,
            llm_complete_granted: true,
        },
        &first.request,
        100,
    )
    .unwrap();
    let mut c = db.open();
    let mut tx = c
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    assert!(transaction::claim(&mut tx, &first, 100, |_| panic!("queued resumed")).is_err());
    tx.commit().unwrap();
    g.set_cache_revision(&first.coglet, Some("v1")).unwrap();
    let mut tx = c
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    assert!(transaction::claim(&mut tx, &call(2), 100, |_| panic!("cache used")).is_err());
    tx.commit().unwrap();
    assert_eq!(counts(&c), (0, 10, 1, 0));
}
#[test]
fn committed_claim_survives_abrupt_process_exit_without_resend() {
    const CHILD: &str = "COGLET_TX_LEDGER_CRASH_FIXTURE";
    if let Some(path) = std::env::var_os(CHILD) {
        let mut c = open(path.into());
        assert_eq!(claim(&mut c, &call(1)), Claim::NewlyClaimed);
        std::process::exit(0);
    }
    let db = Db::new();
    let mut c = db.open();
    setup(&mut c);
    drop(c);
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "committed_claim_survives_abrupt_process_exit_without_resend",
            "--nocapture",
        ])
        .env(CHILD, db.path())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mut c = db.open();
    assert_eq!(claim(&mut c, &call(1)), Claim::AlreadyClaimed);
    assert_eq!(counts(&c), (0, 10, 1, 1));
    // Ordinary dispatch also cannot pick this request up: state is already uncertain.
    let mut g = Gateway::open(db.path(), BTreeMap::new()).unwrap();
    assert!(
        !g.dispatch_next(|_| panic!("uncertain call resent"))
            .unwrap()
    );
}
#[test]
fn independent_corruption_cannot_become_typed_retry_success() {
    for sql in [
        "UPDATE requests SET cost=0",
        "UPDATE requests SET reply=x'00'",
        "UPDATE requests SET inbox=x'00'",
        "UPDATE requests SET request=x'00'",
        "UPDATE accounts SET reserved=0,spent=31",
    ] {
        let db = Db::new();
        let mut c = db.open();
        setup(&mut c);
        claim(&mut c, &call(1));
        db.open().execute(sql, []).unwrap();
        let mut tx = c
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        assert!(
            transaction::claim(&mut tx, &call(1), 100, |_| panic!("corruption retry")).is_err(),
            "{sql}"
        );
        assert!(
            transaction::settle(&mut tx, &call(1), &answer(&call(1)), |_| panic!(
                "corruption settle"
            ))
            .is_err()
        );
        tx.commit().unwrap();
    }
}

#[test]
fn aggregate_exposure_corruption_refuses_claim_settlement_and_budget_change() {
    for outstanding in [1, 2] {
        let db = Db::new();
        let mut c = db.open();
        setup(&mut c);
        for n in 1..=outstanding {
            claim(&mut c, &call(n));
        }
        // Multiple requests leave reserved >= the target ceiling; an individual
        // comparison cannot detect that another request's reservation was lost.
        db.open()
            .execute("UPDATE accounts SET reserved=reserved-10", [])
            .unwrap();
        let before = counts(&c);
        let mut tx = c
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        assert!(
            transaction::claim(&mut tx, &call(3), 100, |_| panic!(
                "under-reserved new claim"
            ))
            .is_err(),
            "new claim admitted under-reserved aggregate"
        );
        assert!(transaction::claim(&mut tx, &call(1), 100, |_| panic!("retry callback")).is_err());
        assert!(
            transaction::settle(&mut tx, &call(1), &answer(&call(1)), |_| panic!(
                "foreign reservation released"
            ))
            .is_err()
        );
        assert!(transaction::set_budget(&mut tx, &call(1).coglet, 30).is_err());
        tx.execute("INSERT INTO unrelated VALUES(1)", []).unwrap();
        tx.commit().unwrap();
        assert_eq!(counts(&c), before);
    }
}

#[test]
fn aggregate_cost_overflow_and_foreign_outstanding_corruption_fail_closed() {
    for damage in 0..4 {
        let db = Db::new();
        let mut c = db.open();
        setup(&mut c);
        claim(&mut c, &call(1));
        claim(&mut c, &call(2));
        match damage {
            0 => {
                db.open()
                    .execute("UPDATE accounts SET reserved=30", [])
                    .unwrap();
            }
            1 => {
                db.open()
                    .execute("UPDATE requests SET ceiling=9223372036854775807", [])
                    .unwrap();
            }
            2 => {
                db.open()
                    .execute(
                        "UPDATE requests SET ceiling=0 WHERE id=?",
                        [call(2).request["id"].as_str().unwrap()],
                    )
                    .unwrap();
            }
            _ => {
                let mut tx = c
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .unwrap();
                transaction::settle(&mut tx, &call(1), &answer(&call(1)), |c| {
                    audit(c, "receipt")
                })
                .unwrap();
                tx.commit().unwrap();
                db.open()
                    .execute("UPDATE accounts SET spent=0", [])
                    .unwrap();
            }
        }
        let before = counts(&c);
        let mut tx = c
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        assert!(
            transaction::claim(&mut tx, &call(3), 100, |_| panic!(
                "corrupt aggregate admitted"
            ))
            .is_err()
        );
        assert!(
            transaction::settle(&mut tx, &call(2), &answer(&call(2)), |_| panic!(
                "corrupt aggregate settled"
            ))
            .is_err()
        );
        tx.commit().unwrap();
        assert_eq!(counts(&c), before);
    }
}

#[test]
fn tcp_codec_receipt_settles_only_in_the_actual_writer() {
    use coglet_llm::{
        http::{Api, HttpConfig, pool::Prepared},
        pool_http::{Control, Error, Gate, Phase},
    };
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::atomic::AtomicBool,
        time::{Duration, Instant},
    };
    struct Host(Connection);
    impl Gate for Host {
        type Writer<'a> = rusqlite::Transaction<'a>;
        fn with_writer<T>(
            &mut self,
            _: Phase,
            control: &Control<'_>,
            f: impl FnOnce(&mut Self::Writer<'_>) -> std::result::Result<T, Error>,
        ) -> std::result::Result<T, Error> {
            let mut tx = self
                .0
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|_| Error::Denied)?;
            // Fixture gate, NOT production authority. The actual callback and
            // monetary/audit retention share this exact writer through commit.
            control.check()?;
            let result = f(&mut tx)?;
            tx.commit().map_err(|_| Error::Denied)?;
            Ok(result)
        }
    }
    for suppress_audit in [false, true] {
        let db = Db::new();
        let mut c = db.open();
        setup(&mut c);
        let mut call = call(1);
        call.ceiling = 4096;
        let mut tx = c
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        transaction::set_budget(&mut tx, &call.coglet, 5000).unwrap();
        tx.commit().unwrap();
        assert_eq!(claim(&mut c, &call), Claim::NewlyClaimed);
        if suppress_audit {
            c.execute_batch("CREATE TRIGGER fault BEFORE INSERT ON host_audit WHEN NEW.kind='receipt' BEGIN SELECT RAISE(IGNORE); END;").unwrap();
        }
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut raw = Vec::new();
            loop {
                let mut b = [0; 4096];
                let n = stream.read(&mut b).unwrap();
                assert_ne!(n, 0);
                raw.extend_from_slice(&b[..n]);
                if let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = std::str::from_utf8(&raw[..i]).unwrap();
                    let len: usize = head
                        .lines()
                        .find_map(|l| l.strip_prefix("Content-Length: "))
                        .unwrap()
                        .parse()
                        .unwrap();
                    if raw.len() == i + 4 + len {
                        break;
                    }
                }
            }
            let body=serde_json::to_vec(&json!({"choices":[{"message":{"content":"public answer"}}],"usage":{"prompt_tokens":2,"completion_tokens":3}})).unwrap();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                body.len()
            )
            .unwrap();
            stream.write_all(&body).unwrap();
            // Return only public request shape, never headers/secret material.
            let i = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
            serde_json::from_slice::<serde_json::Value>(&raw[i + 4..]).unwrap()
        });
        let config = HttpConfig {
            api: Api::OpenAi,
            endpoint: format!("http://{address}/v1/chat/completions"),
            model: "fixed".into(),
            secret_name: "fixture".into(),
            max_output_tokens: 16,
            max_prompt_bytes: 64,
            input_micro_per_token: 2,
            output_micro_per_token: 3,
            timeout: Duration::from_secs(5),
        };
        let prepared = Prepared::new(
            config,
            &call,
            &mut |_: &str| Ok("synthetic-only-key".into()),
        )
        .unwrap();
        let mut host = Host(c);
        let cancel = AtomicBool::new(false);
        let result = prepared.dispatch(
            &mut host,
            &Control {
                deadline: Instant::now() + Duration::from_secs(5),
                cancelled: &cancel,
            },
            |tx, completion| {
                assert_eq!(completion.cost, 13);
                transaction::settle(tx, &call, completion, |c| audit(c, "receipt"))
                    .map_err(|_| Error::Denied)
            },
        );
        assert_eq!(
            result,
            if suppress_audit {
                Err(Error::Denied)
            } else {
                Ok(())
            }
        );
        assert_eq!(
            server.join().unwrap()["messages"][0]["content"],
            "public fixture"
        );
        drop(host);
        let mut c = db.open();
        assert_eq!(
            claim(&mut c, &call),
            if suppress_audit {
                Claim::AlreadyClaimed
            } else {
                Claim::Terminal
            }
        );
        assert_eq!(
            counts(&c),
            if suppress_audit {
                (0, 4096, 1, 1)
            } else {
                (13, 0, 1, 2)
            }
        );
        let mut gateway = Gateway::open(db.path(), BTreeMap::new()).unwrap();
        assert!(
            !gateway
                .dispatch_next(|_| panic!("already sent request resent"))
                .unwrap()
        );
    }
}
