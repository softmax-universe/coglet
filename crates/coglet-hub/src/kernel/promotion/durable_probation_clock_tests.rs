//! Scripted authenticated-local component controls, not native acceptance.
use super::*;

#[tokio::test]
async fn begin_retains_original_clock_comparison_only_after_reserved_ack() {
    for (now, peer_boot, expected) in [
        (199, BOOT, None),
        (200, BOOT, Some("health_expired")),
        (99, BOOT, Some("producer_in_future")),
        (100, "different-boot", Some("producer_epoch_mismatch")),
    ] {
        let rig = Rig::new(true).await;
        rig.now.store(now, Ordering::SeqCst);
        let mut health = rig.health(1, INITIAL_MS, 0);
        health["result"]["clock"]["supervisor_boot"] = json!(peer_boot);
        let ordinary = rig.ordinary(health.clone());
        let reserved = expected.map(|_| rig.reserved(rig.revoke_reply(), true));
        let clock_calls = Arc::new(AtomicU64::new(0));
        let observed_calls = clock_calls.clone();
        let original_now = rig.now.clone();
        let clock: Clock = Arc::new(move || {
            observed_calls.fetch_add(1, Ordering::SeqCst);
            Ok((BOOT.into(), original_now.load(Ordering::SeqCst)))
        });
        let decision = rig
            .kernel
            .supervise_probation(
                &rig.supervisor,
                Mode::Begin(Arc::new(FixtureAuthority)),
                clock,
            )
            .await
            .unwrap();
        assert_eq!(
            clock_calls.load(Ordering::SeqCst),
            1,
            "no diagnostic resampling"
        );
        ordinary.await.unwrap();
        let db = rig.db();
        if let Some(field) = expected {
            assert!(matches!(decision, SupervisionDecision::RollbackRequired(_)));
            reserved.unwrap().await.unwrap();
            let record: String = db.query_row(
                "SELECT record FROM audit WHERE json_extract(record,'$.method')='operator.promotion_probation' ORDER BY id DESC LIMIT 1",
                [], |r| r.get(0)).unwrap();
            let record: Value = serde_json::from_str(&record).unwrap();
            assert_eq!(record["reason"], "health_clock_epoch_or_age");
            let comparison = &record["clock_comparison"];
            assert_eq!(comparison[field], true);
            assert_eq!(comparison["supervisor_millis"], now.to_string());
            assert_eq!(comparison["producer_millis"], INITIAL_MS.to_string());
            assert_eq!(comparison["supervisor_boot"], BOOT);
            assert_eq!(comparison["producer_boot"], peer_boot);
            assert_eq!(comparison["health_timeout_ms"], "100");
            let raw: Vec<u8> = db
                .query_row("SELECT health FROM promotion_probation_history", [], |r| {
                    r.get(0)
                })
                .unwrap();
            let retained: Value = serde_json::from_slice(&raw).unwrap();
            assert_eq!(retained["result"], health["result"]);
            assert_eq!(terminal_count(&db), 1);
            assert_eq!(pending(&db), None);
        } else {
            assert!(matches!(decision, SupervisionDecision::Observing));
            assert_eq!(terminal_count(&db), 0);
            let record: String = db.query_row(
                "SELECT record FROM audit WHERE json_extract(record,'$.method')='operator.promotion_probation' ORDER BY id DESC LIMIT 1",
                [], |r| r.get(0)).unwrap();
            let record: Value = serde_json::from_str(&record).unwrap();
            assert!(record.get("clock_comparison").is_none());
        }
    }
}

#[tokio::test]
async fn refused_reserved_ack_does_not_publish_clock_diagnostic_or_clear_guard() {
    let rig = Rig::new(true).await;
    rig.now.store(INITIAL_MS + 100, Ordering::SeqCst);
    let ordinary = rig.ordinary(rig.health(1, INITIAL_MS, 0));
    let reserved = rig.reserved(json!({"version":1,"ok":false,"error":"unavailable"}), true);
    assert!(rig.begin().await.is_err());
    ordinary.await.unwrap();
    reserved.await.unwrap();
    let db = rig.db();
    assert!(pending(&db).is_some());
    assert_eq!(terminal_count(&db), 0);
    let count: i64 = db.query_row("SELECT count(*) FROM audit WHERE json_extract(record,'$.clock_comparison') IS NOT NULL", [], |r| r.get(0)).unwrap();
    assert_eq!(count, 0);
}
#[tokio::test]
async fn clock_diagnostic_audit_fault_rolls_back_lifecycle_pins_history_and_guard_clear() {
    let rig = Rig::new(true).await;
    let db = rig.db();
    let original = lifecycle_row(&db);
    db.execute_batch(
        "CREATE TRIGGER fail_clock_comparison BEFORE INSERT ON audit
        WHEN json_extract(NEW.record,'$.clock_comparison') IS NOT NULL
        BEGIN SELECT RAISE(ABORT,'clock comparison audit fault'); END;",
    )
    .unwrap();
    rig.now.store(INITIAL_MS + 100, Ordering::SeqCst);
    let ordinary = rig.ordinary(rig.health(1, INITIAL_MS, 0));
    let reserved = rig.reserved(rig.revoke_reply(), true);
    let result = rig.begin().await;
    ordinary.await.unwrap();
    reserved.await.unwrap();
    assert!(matches!(result,
        Err(Error::Storage(rusqlite::Error::SqliteFailure(_, Some(message))))
        if message == "clock comparison audit fault"));
    assert_eq!(lifecycle_row(&db), original);
    assert_eq!(terminal_count(&db), 0);
    assert!(pending(&db).is_some());
    let pins: i64 = db
        .query_row("SELECT count(*) FROM promotion_probation_pins", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(pins, 0);
    let diagnostics: i64 = db.query_row("SELECT count(*) FROM audit WHERE json_extract(record,'$.clock_comparison') IS NOT NULL", [], |r| r.get(0)).unwrap();
    assert_eq!(diagnostics, 0);
    assert_no_lkg(&db);
    // The original failed begin is never retried or repaired after the fault.
}
