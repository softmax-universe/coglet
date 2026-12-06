//! ReceiptTests: real Store/iroh custody, not a native/provider execution proof.
use super::*;
use coglet_hub::work_router::{AdapterEpoch, AdapterNow};
use rusqlite::Connection;

#[tokio::test]
async fn receipt_tests_suppressed_complete_never_commits_adapter_success_receipt() {
    let env = Env::new().await;
    let req = to_assigned(&env, "a6", 1_000_000).await;
    let id = req["request"].as_str().unwrap();
    let surface = format!("surface:{}", "ab".repeat(32));
    env.b()
        .work_adapter_pin_epoch(&AdapterEpoch {
            surface: surface.clone(),
            role: WorkRole::Executor,
            coglet: env.exec.clone(),
            grant_epoch: 1,
            expires_us: 10_000_000,
            witness: WitnessPin::of(&env.b.witness),
        })
        .unwrap();
    let now = AdapterNow {
        adapter_us: Some(1000),
        work: NOW,
    };
    let action_id = "a7".repeat(16);
    let act = json!({"grant_epoch":1,"action":{
        "coglet":env.exec,"id":action_id,"capability":"intent.complete",
        "args":env.complete(&req,"succeeded"),"deadline":500_000,"correlation_id":"94".repeat(16)}});
    let db = Connection::open(&env.b.path).unwrap();
    suppress_terminal(&db);
    let before = env.b().audit().unwrap();
    assert!(matches!(
        env.b()
            .work_adapter_act(&surface, &env.b.witness, &act, &now),
        Err(Error::Storage(_))
    ));
    assert!(
        env.b()
            .work_adapter_action(&env.exec, &action_id)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        retained(&db, "executor", id),
        ("assigned".into(), false, true, 0)
    );
    assert_eq!(env.b().audit().unwrap(), before);
    db.execute_batch("DROP TRIGGER suppress_work_terminal")
        .unwrap();
    // Same original action, not a fresh execution or renewed deadline.
    let accepted = env
        .b()
        .work_adapter_act(&surface, &env.b.witness, &act, &now)
        .unwrap();
    assert!(accepted.accepted && !accepted.replayed);
    assert_eq!(accepted.state.as_deref(), Some("terminal"));
    assert_eq!(
        retained(&db, "executor", id),
        ("terminal".into(), true, false, 0)
    );
    env.close().await;
}

#[tokio::test]
async fn intent_work_admission_tests_browser_adapter_does_not_widen_frozen_request_kind() {
    let env = Env::new().await;
    let req = env.request("a8", 1_000_000);
    let id = req["request"].as_str().unwrap();
    let before = env.a().audit().unwrap();
    for app in [None, Some("browser"), Some("browser.navigate")] {
        let mut unsupported = req.clone();
        unsupported["kind"] = json!("do");
        if let Some(app) = app {
            unsupported["app"] = json!(app);
        }
        assert!(matches!(
            env.a()
                .work_router_admit_request(&env.a.witness, &unsupported, &NOW),
            Err(Error::Invalid)
        ));
        assert!(
            env.a()
                .work_router_state(WorkRole::Origin, id)
                .unwrap()
                .is_none()
        );
    }
    assert_eq!(env.a().audit().unwrap(), before);
    // Authorized existing-contract positive control: neither the fixture nor
    // the whole route is unavailable. Only the unreviewed do shape is refused.
    env.a()
        .work_router_admit_request(&env.a.witness, &req, &NOW)
        .unwrap();
    assert_eq!(
        env.a()
            .work_router_state(WorkRole::Origin, id)
            .unwrap()
            .as_deref(),
        Some("admitted")
    );
    env.close().await;
}

#[tokio::test]
async fn receipt_tests_late_dispatch_refusal_reconciles_without_replacing_unknown() {
    let env = Env::new().await;
    let req = env.request("a9", 500);
    let id = req["request"].as_str().unwrap();
    env.a()
        .work_router_admit_request(&env.a.witness, &req, &NOW)
        .unwrap();
    let plan = env
        .a()
        .work_router_begin_dispatch(
            WorkRole::Origin,
            id,
            MsgKind::Request,
            true,
            Some(0),
            true,
            &NOW,
        )
        .unwrap()
        .unwrap();
    // The attempt is outstanding when a separate lifecycle tick expires it.
    env.a().work_router_expire(Some(500)).unwrap();
    let unknown = env
        .a()
        .work_router_take_report(&env.a.witness, id, true, &NOW)
        .unwrap();
    assert_eq!(unknown["error"]["details"], json!({"effect":"unknown"}));
    let refusal = json!({"method":"peer.failure","correlation_id":plan.corr,
        "error":{"code":"permission_denied","message":"refused","retryable":false}});
    assert_eq!(
        env.a()
            .work_router_record_dispatch(WorkRole::Origin, &plan, Some(&refusal))
            .unwrap(),
        "refused"
    );
    *env.a.store.lock().unwrap() = Store::open(&env.a.path).unwrap();
    assert!(
        !env.a()
            .work_router_recover()
            .unwrap()
            .iter()
            .any(|p| p.corr == plan.corr)
    );
    assert_eq!(
        env.a()
            .work_router_take_report(&env.a.witness, id, true, &NOW)
            .unwrap(),
        unknown
    );
    env.close().await;
}

fn suppress_terminal(db: &Connection) {
    db.execute_batch(
        "CREATE TRIGGER suppress_work_terminal BEFORE UPDATE ON work_router_items
         WHEN NEW.terminal IS NOT NULL AND OLD.terminal IS NULL
         BEGIN SELECT RAISE(IGNORE); END;",
    )
    .unwrap();
}

fn retained(db: &Connection, role: &str, id: &str) -> (String, bool, bool, i64) {
    db.query_row(
        "SELECT state,terminal IS NOT NULL,body IS NOT NULL,cancel
         FROM work_router_items WHERE role=?1 AND request=?2",
        rusqlite::params![role, id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )
    .unwrap()
}

#[tokio::test]
async fn receipt_tests_suppressed_complete_cannot_ack_or_scrub_request() {
    let env = Env::new().await;
    let req = to_assigned(&env, "a1", 1_000_000).await;
    let id = req["request"].as_str().unwrap();
    let db = Connection::open(&env.b.path).unwrap();
    let before = env.b().audit().unwrap();
    suppress_terminal(&db);
    assert!(
        env.b()
            .work_router_complete(&env.b.witness, &env.complete(&req, "succeeded"), &NOW)
            .is_err(),
        "a completion acknowledgement requires a retained terminal receipt"
    );
    assert_eq!(
        retained(&db, "executor", id),
        ("assigned".into(), false, true, 0)
    );
    assert_eq!(env.b().audit().unwrap(), before);
    db.execute_batch("DROP TRIGGER suppress_work_terminal")
        .unwrap();
    assert_eq!(
        env.b()
            .work_router_complete(&env.b.witness, &env.complete(&req, "succeeded"), &NOW)
            .unwrap(),
        "terminal"
    );
    assert_eq!(
        retained(&db, "executor", id),
        ("terminal".into(), true, false, 0)
    );
    env.close().await;
}

#[tokio::test]
async fn receipt_tests_suppressed_expiry_and_cancel_roll_back_atomically() {
    let env = Env::new().await;
    let req = env.request("a2", 500);
    let id = req["request"].as_str().unwrap();
    env.a()
        .work_router_admit_request(&env.a.witness, &req, &NOW)
        .unwrap();
    let db = Connection::open(&env.a.path).unwrap();
    let before = env.a().audit().unwrap();
    suppress_terminal(&db);
    assert!(env.a().work_router_expire(Some(500)).is_err());
    let mut cancel = req.clone();
    for key in ["kind", "text"] {
        cancel.as_object_mut().unwrap().remove(key);
    }
    assert!(
        env.a()
            .work_router_cancel(&env.a.witness, &cancel, &NOW)
            .is_err()
    );
    assert_eq!(
        retained(&db, "origin", id),
        ("admitted".into(), false, true, 0)
    );
    assert_eq!(env.a().audit().unwrap(), before);
    db.execute_batch("DROP TRIGGER suppress_work_terminal")
        .unwrap();
    assert_eq!(env.a().work_router_expire(Some(500)).unwrap(), vec![id]);
    assert_eq!(
        retained(&db, "origin", id),
        ("terminal".into(), true, false, 0)
    );
    env.close().await;
}

#[tokio::test]
async fn receipt_tests_failed_return_persistence_rolls_back_dequeue_and_retries() {
    let env = Env::new().await;
    for (tag, trigger) in [
        (
            "a3",
            "CREATE TRIGGER suppress_work_terminal BEFORE UPDATE ON work_router_items
                 WHEN NEW.terminal IS NOT NULL AND OLD.terminal IS NULL
                 BEGIN SELECT RAISE(IGNORE); END;",
        ),
        (
            "a4",
            "CREATE TRIGGER suppress_work_terminal BEFORE INSERT ON audit
                 WHEN json_extract(NEW.record,'$.method')='work_router.terminal'
                 BEGIN SELECT RAISE(IGNORE); END;",
        ),
    ] {
        let req = to_assigned(&env, tag, 1_000_000).await;
        let id = req["request"].as_str().unwrap();
        env.b()
            .work_router_complete(&env.b.witness, &env.complete(&req, "succeeded"), &NOW)
            .unwrap();
        env.b_dispatch(id, MsgKind::Report).await.unwrap();
        let db = Connection::open(&env.a.path).unwrap();
        let before = env.a().audit().unwrap();
        db.execute_batch(trigger).unwrap();
        assert!(
            env.a().work_router_ingest_inbox(true).is_err(),
            "a storage refusal is not malformed remote input to consume"
        );
        assert!(!retained(&db, "origin", id).1);
        // Peering dequeue and Work apply share one writer. A durability refusal
        // preserves the original inbox bytes instead of committing a stale
        // authorization snapshot to a separate recovery transaction.
        let staged: i64 = db
            .query_row("SELECT COUNT(*) FROM work_router_staged", [], |r| r.get(0))
            .unwrap();
        assert_eq!(staged, 0);
        assert_eq!(env.a().peering_inbox_len().unwrap(), 1);
        assert!(
            !env.a()
                .audit()
                .unwrap()
                .iter()
                .skip(before.len())
                .any(|r| r["method"] == "work_router.terminal"
                    || r["method"] == "work_router.ingest")
        );
        db.execute_batch("DROP TRIGGER suppress_work_terminal")
            .unwrap();
        *env.a.store.lock().unwrap() = Store::open(&env.a.path).unwrap();
        assert!(matches!(
            env.a().work_router_ingest_inbox(true).unwrap(),
            Ingested::Report { terminal: true, .. }
        ));
        assert_eq!(
            retained(&db, "origin", id),
            ("terminal".into(), true, false, 0)
        );
        let report = env
            .a()
            .work_router_take_report(&env.a.witness, id, true, &NOW)
            .unwrap();
        assert_eq!(report, env.complete(&req, "succeeded"));
        // This Store API permits authorized replay of the SAME retained report;
        // provider/event exactly-once fencing belongs to the adapter/Face ledger.
        assert_eq!(
            env.a()
                .work_router_take_report(&env.a.witness, id, true, &NOW)
                .unwrap(),
            report
        );
        assert_eq!(
            db.query_row("SELECT COUNT(*) FROM work_router_staged", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    env.close().await;
}

#[tokio::test]
async fn receipt_tests_late_authenticated_report_after_unknown_is_audit_only_after_reopen() {
    let env = Env::new().await;
    let req = to_assigned(&env, "a5", 500).await;
    let id = req["request"].as_str().unwrap();
    env.a().work_router_expire(Some(500)).unwrap();
    let unknown = env
        .a()
        .work_router_take_report(&env.a.witness, id, true, &NOW)
        .unwrap();
    assert_eq!(unknown["error"]["details"], json!({"effect":"unknown"}));
    assert_eq!(unknown["error"]["retryable"], false);
    // The executor's actual retained receipt was delayed in transit. Original
    // logical time here is deliberately before its deadline; no work is retried.
    env.b()
        .work_router_complete(&env.b.witness, &env.complete(&req, "succeeded"), &NOW)
        .unwrap();
    env.b_dispatch(id, MsgKind::Report).await.unwrap();
    *env.a.store.lock().unwrap() = Store::open(&env.a.path).unwrap();
    assert_eq!(
        env.a().work_router_ingest_inbox(true).unwrap(),
        Ingested::Report {
            request: id.into(),
            terminal: true
        }
    );
    assert_eq!(
        env.a()
            .work_router_take_report(&env.a.witness, id, true, &NOW)
            .unwrap(),
        unknown,
        "late success must not replace or renew the retained unknown terminal"
    );
    assert!(
        env.a()
            .work_router_begin_dispatch(
                WorkRole::Origin,
                id,
                MsgKind::Request,
                true,
                Some(0),
                true,
                &NOW
            )
            .unwrap()
            .is_none(),
        "an accepted original request has no redispatch plan after unknown"
    );
    let db = Connection::open(&env.a.path).unwrap();
    let terminal: String = db
        .query_row(
            "SELECT terminal FROM work_router_items WHERE role='origin' AND request=?1",
            [id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(serde_json::from_str::<Value>(&terminal).unwrap(), unknown);
    assert!(
        env.a()
            .audit()
            .unwrap()
            .iter()
            .any(|r| r["method"] == "work_router.report.ingest"
                && r["request"] == id
                && r["outcome"] == "audit_only")
    );
    env.close().await;
}
