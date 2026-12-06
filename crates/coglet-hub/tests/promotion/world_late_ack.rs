//! Authentic-world installed dispatch with an applied but unacknowledged patch.
//! Only the dispatch observer is cancelled; this is NOT receiver/process restart
//! proof. The original live Optimizer authority/clock remains the trusted owner.
use super::*;
use coglet_hub::build::operator::OperatorAuthority;
use coglet_hub::kernel::promotion::PromotionAuthority;

#[allow(clippy::too_many_arguments)]
pub(super) async fn exercise(
    kernel: &Kernel,
    root: &Path,
    target: &str,
    operation: &str,
    session: &coglet_proto::transport::Session,
    authority: Arc<OperatorAuthority>,
    signer: Arc<InstalledSigner>,
    boundary: &Arc<CrashBoundary>,
    clock: &NativeClock,
    clock_fault: u8,
) {
    *boundary.pause_operation.lock().unwrap() = Some(operation.into());
    let signer_owners = Arc::strong_count(&signer);
    let pending = tokio::spawn({
        let (kernel, target, operation, session, authority, signer) = (
            kernel.clone(),
            target.to_owned(),
            operation.to_owned(),
            session.clone(),
            authority.clone(),
            signer.clone(),
        );
        async move {
            kernel
                .dispatch_promotion(&target, &operation, session, authority, signer)
                .await
        }
    });
    if tokio::time::timeout(Duration::from_secs(10), boundary.reached.notified())
        .await
        .is_err()
    {
        // Terminal diagnostics only. Preserve the original timeout, never extend
        // the dispatch deadline or rerun the failed candidate to obtain green.
        let finished = pending.is_finished();
        if !finished {
            pending.abort();
        }
        let outcome = format!("{:?}", pending.await);
        let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
        let custody = super::admission_atomic::custody(&db);
        let inventory: Vec<Value> = custody
            .iter()
            .map(|(table, rows)| {
                json!({"table":table,"row_count":rows.len(),
                "typed_sorted_rows_sha256":hash(&serde_json::to_vec(rows).unwrap())})
            })
            .collect();
        let diagnostics = json!({"operation":operation,"clock_mode":clock_fault,
            "dispatch_finished":finished,"dispatch_outcome":outcome,
            "signer_calls":signer.calls.load(Ordering::SeqCst),
            "authority_now":format!("{:?}",authority.now_ms()),
            "evaluation":authority.report(),
            "requests":boundary.requests.lock().unwrap().clone(),
            "receipts":boundary.receipts.lock().unwrap().clone(),
            "custody_inventory":inventory,
            "custody_limitation":"complete typed rows hashed in memory; raw SQL contents omitted from this bounded failure diagnostic; actual native report/archive retained separately"});
        if let Some(path) = std::env::var_os("COGLET_M3_EVIDENCE_DIR") {
            let path = std::path::PathBuf::from(path)
                .join(format!("failed-native-dispatch-{clock_fault}"));
            std::fs::create_dir_all(&path).unwrap();
            std::fs::write(
                path.join("diagnostics.json"),
                serde_json::to_vec(&diagnostics).unwrap(),
            )
            .unwrap();
        }
        panic!(
            "actual receiver did not reach held acknowledgement within original deadline: {diagnostics}"
        );
    }
    assert!(
        !pending.is_finished(),
        "transport acknowledgement remains held"
    );
    let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    let count = |sql: &str| {
        db.query_row(sql, [operation], |r| r.get::<_, i64>(0))
            .unwrap()
    };
    assert_eq!(
        count("SELECT count(*) FROM promotion_dispatch_attempts WHERE operation_id=?1"),
        1
    );
    assert_eq!(
        count("SELECT count(*) FROM promotion_dispatch_receipts WHERE operation_id=?1"),
        0
    );
    let original_attempt: Vec<u8> = db
        .query_row(
            "SELECT request FROM promotion_dispatch_attempts WHERE operation_id=?1",
            [operation],
            |r| r.get(0),
        )
        .unwrap();
    let saved_evaluation: Vec<u8> = db
        .query_row(
            "SELECT report FROM optimizer_native_evaluations_v1 WHERE report IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    // Observe the actual applied receipt independently while the original patch
    // reply is still held. A synthetic success is never supplied by the harness.
    let actual = session
        .request(json!({
            "method":"hub.receipt", "target":target, "correlation_id":"d4".repeat(16),
            "timeout_ms":1000, "context":{"actor":format!("hub:{}", signer.key.public())},
            "params":{"operation_id":operation}
        }))
        .await
        .unwrap();
    assert_eq!(actual["result"]["state"], "applied", "{actual}");
    pending.abort();
    assert!(pending.await.unwrap_err().is_cancelled());
    // The observer owns a detached blocking Driver. It must drop its signer
    // before any acknowledgement release or SQL fault can mask a late write.
    tokio::time::timeout(Duration::from_secs(2), async {
        while Arc::strong_count(&signer) != signer_owners {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("cancelled blocking dispatch driver relinquished its owned signer");
    boundary.release.notify_one();
    assert_eq!(
        count("SELECT count(*) FROM promotion_dispatch_receipts WHERE operation_id=?1"),
        0
    );
    assert_eq!(
        count(
            "SELECT count(*) FROM audit WHERE json_extract(record,'$.operation_id')=?1 AND json_extract(record,'$.method')='promotion.dispatch.receipt'"
        ),
        0
    );
    let reopened = Kernel::open(root, signer.key.public(), Arc::new(|| Some(NOW))).unwrap();
    // Fault the receipt+audit commit, not the native candidate. Re-observing an
    // already-applied receipt below never re-evaluates, re-signs or re-sends code.
    for (message, trigger) in [
        (
            Some("native receipt insert fault"),
            "CREATE TRIGGER native_receipt_fault BEFORE INSERT ON promotion_dispatch_receipts BEGIN SELECT RAISE(ABORT,'native receipt insert fault'); END;",
        ),
        (
            None,
            "CREATE TRIGGER native_receipt_fault BEFORE INSERT ON promotion_dispatch_receipts BEGIN SELECT RAISE(IGNORE); END;",
        ),
        (
            Some("native receipt audit fault"),
            "CREATE TRIGGER native_receipt_fault BEFORE INSERT ON audit WHEN json_extract(NEW.record,'$.method')='promotion.dispatch.receipt' BEGIN SELECT RAISE(ABORT,'native receipt audit fault'); END;",
        ),
    ] {
        db.execute_batch(trigger).unwrap();
        let observations = boundary.receipts.lock().unwrap().len();
        let error = reopened
            .dispatch_promotion(
                target,
                operation,
                session.clone(),
                authority.clone(),
                signer.clone(),
            )
            .await
            .unwrap_err();
        match (message, error) {
            (
                Some(expected),
                coglet_hub::Error::Storage(rusqlite::Error::SqliteFailure(_, Some(actual))),
            ) => assert_eq!(actual, expected),
            (None, coglet_hub::Error::Unavailable) => {}
            (expected, error) => {
                panic!("receipt fault branch not reached: expected {expected:?}, got {error:?}")
            }
        }
        let observed = boundary.receipts.lock().unwrap();
        assert_eq!(
            observed.len(),
            observations + 1,
            "each fault reaches an actual receiver receipt lookup"
        );
        let (request, response, _) = observed.last().unwrap();
        assert_eq!(request["params"]["operation_id"], operation);
        assert_eq!(response["result"], actual["result"]);
        drop(observed);
        assert_eq!(
            count("SELECT count(*) FROM promotion_dispatch_receipts WHERE operation_id=?1"),
            0
        );
        assert_eq!(
            count(
                "SELECT count(*) FROM audit WHERE json_extract(record,'$.operation_id')=?1 AND json_extract(record,'$.method')='promotion.dispatch.receipt'"
            ),
            0
        );
        db.execute_batch("DROP TRIGGER native_receipt_fault")
            .unwrap();
    }
    let reconciled = reopened
        .dispatch_promotion(
            target,
            operation,
            session.clone(),
            authority.clone(),
            signer.clone(),
        )
        .await
        .unwrap();
    assert_eq!(reconciled["result"], actual["result"]);
    let again = Kernel::open(root, signer.key.public(), Arc::new(|| Some(NOW))).unwrap();
    assert_eq!(
        again
            .dispatch_promotion(
                target,
                operation,
                session.clone(),
                authority.clone(),
                signer.clone()
            )
            .await
            .unwrap(),
        reconciled,
        "reopened sole Store replays the exact retained terminal acknowledgement"
    );
    assert_eq!(
        count(
            "SELECT count(*) FROM promotion_dispatch_receipts WHERE operation_id=?1 AND terminal=1"
        ),
        1
    );
    assert_eq!(
        count(
            "SELECT count(*) FROM audit WHERE json_extract(record,'$.operation_id')=?1 AND json_extract(record,'$.method')='promotion.dispatch.receipt'"
        ),
        1
    );
    assert_eq!(
        count("SELECT count(*) FROM promotion_dispatch_signing_v1 WHERE operation_id=?1"),
        1
    );
    assert_eq!(signer.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        boundary
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r["method"] == "manage.patch" && r["correlation_id"] == operation)
            .count(),
        1
    );
    assert_eq!(
        db.query_row(
            "SELECT request FROM promotion_dispatch_attempts WHERE operation_id=?1",
            [operation],
            |r| r.get::<_, Vec<u8>>(0)
        )
        .unwrap(),
        original_attempt
    );
    assert_eq!(
        db.query_row(
            "SELECT report FROM optimizer_native_evaluations_v1 WHERE report IS NOT NULL",
            [],
            |r| r.get::<_, Vec<u8>>(0)
        )
        .unwrap(),
        saved_evaluation
    );
    if clock_fault != 0 {
        authority.now_ms().unwrap();
        clock.fault.store(clock_fault, Ordering::SeqCst);
        let faulted = Kernel::open(root, signer.key.public(), Arc::new(|| Some(NOW))).unwrap();
        assert!(
            faulted
                .dispatch_promotion(
                    target,
                    operation,
                    session.clone(),
                    authority.clone(),
                    signer.clone()
                )
                .await
                .is_err()
        );
        assert!(authority.now_ms().is_err());
        // Repairing the test source is NOT repairing authority. Error/regression
        // poison is sticky; expiry must not be reset via a lower healthy sample.
        clock.fault.store(0, Ordering::SeqCst);
        assert!(authority.now_ms().is_err());
        assert!(
            faulted
                .dispatch_promotion(
                    target,
                    operation,
                    session.clone(),
                    authority.clone(),
                    signer.clone()
                )
                .await
                .is_err()
        );
    }
    // A retained terminal result is not a capability. Revocation must defeat
    // even the cached branch, after reopening the sole Store, without movement.
    let mut store = Store::open(root.join("kernel.db")).unwrap();
    let epoch = Arc::new(AuthorityEpoch::open(&mut store, "optimizer").unwrap());
    assert_eq!(
        again
            .revoke_optimizer_authority(epoch.clone())
            .await
            .unwrap(),
        2
    );
    assert_eq!(epoch.current().unwrap(), 2);
    assert!(authority.now_ms().is_err());
    let revoked = Kernel::open(root, signer.key.public(), Arc::new(|| Some(NOW))).unwrap();
    assert!(
        revoked
            .dispatch_promotion(
                target,
                operation,
                session.clone(),
                authority,
                signer.clone()
            )
            .await
            .is_err()
    );
    assert_eq!(signer.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        boundary
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r["method"] == "manage.patch" && r["correlation_id"] == operation)
            .count(),
        1
    );
    let unchanged = session
        .request(json!({
            "method":"hub.receipt", "target":target, "correlation_id":"d5".repeat(16),
            "timeout_ms":1000, "context":{"actor":format!("hub:{}", signer.key.public())},
            "params":{"operation_id":operation}
        }))
        .await
        .unwrap();
    assert_eq!(unchanged["result"], actual["result"]);
    if let Some(out) = std::env::var_os("COGLET_M3_EVIDENCE_DIR") {
        let out = std::path::PathBuf::from(out).join(format!("late-ack-{clock_fault}"));
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(
            out.join("retained-terminal.cbor"),
            coglet_proto::wire::encode(&reconciled).unwrap(),
        )
        .unwrap();
        std::fs::write(out.join("original-attempt.cbor"), original_attempt).unwrap();
    }
}
