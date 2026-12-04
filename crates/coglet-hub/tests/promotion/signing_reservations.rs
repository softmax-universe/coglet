//! Fixture signing/storage regressions only, not runtime activation qualification.
use super::*;
use coglet_hub::kernel::promotion::PromotionBoundary;
use std::sync::Mutex;

#[derive(Default)]
pub(super) struct RecordingSigner {
    pub(super) generations: Mutex<Vec<u64>>,
    pub(super) base_files: BTreeMap<String, String>,
    pub(super) fail_after_sign: bool,
}
impl PromotionBoundary for RecordingSigner {
    fn prepare(&self, b: &GateBinding, generation: u64) -> coglet_hub::Result<BoundaryIntent> {
        self.generations.lock().unwrap().push(generation);
        let mut signed = fixture_intent(b, generation);
        if !self.base_files.is_empty() {
            // This fixture preserves the executable from the base and deletes
            // an old file. Applying just the delta to an empty tree cannot pass.
            let mut value = wire::decode(&signed.patch).unwrap();
            value["files"] = json!([{"path":"old.txt"}]);
            sign_fixture(&mut value, &SecretKey::from_bytes(&[42; 32]), &b.coglet);
            signed.patch = wire::encode(&value).unwrap();
            signed.sha256 = hex::encode(Sha256::digest(&signed.patch));
            signed.base_files = self.base_files.clone();
        }
        if self.fail_after_sign {
            Err(coglet_hub::Error::Full)
        } else {
            Ok(signed)
        }
    }
}
fn promote(target: &str, proposal: &Value, id: &str) -> Vec<u8> {
    wire::encode(
        &json!({"version":"0.1","op":"promote","correlation_id":id.repeat(32),
        "coglet":target,"proposal_id":proposal["result"]["proposal_id"],"expected_generation":0}),
    )
    .unwrap()
}
fn watermark(db: &rusqlite::Connection) -> u64 {
    db.query_row(
        "SELECT generation FROM promotion_signing_watermarks",
        [],
        |r| r.get::<_, String>(0),
    )
    .unwrap()
    .parse()
    .unwrap()
}

#[tokio::test]
async fn signed_generation_survives_outbox_receipt_and_post_sign_audit_failure() {
    for table in [
        "promotion_outbox",
        "promotion_outbox_bases",
        "promotion_outbox_commitments",
        "promotion_receipts",
        "audit",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (k, hub, target) = setup(dir.path()).await;
        let p = request(&k, caller(), &propose(&target, "1")).await;
        let input = promote(&target, &p, "2");
        let signer = Arc::new(RecordingSigner::default());
        let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
        let predicate = if table == "audit" {
            "WHEN json_extract(NEW.record,'$.operation')='promote'"
        } else {
            ""
        };
        db.execute_batch(&format!("CREATE TRIGGER fail_after_sign BEFORE INSERT ON {table} {predicate} BEGIN SELECT RAISE(ABORT,'fault'); END;")).unwrap();
        let before = k.audit().await.unwrap();
        assert!(
            k.promotion_request(
                caller(),
                input.clone(),
                Arc::new(FixtureAuthority),
                Some(signer.clone())
            )
            .await
            .is_err(),
            "{table}"
        );
        assert_eq!(*signer.generations.lock().unwrap(), [1]);
        assert_eq!(watermark(&db), 1);
        for table in ["promotion_outbox_bases", "promotion_outbox_commitments"] {
            assert_eq!(
                db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                    .get::<_, i64>(0))
                    .unwrap(),
                0
            );
        }
        let after = k.audit().await.unwrap();
        assert_eq!(&after[..before.len()], &before);
        assert_eq!(after.len(), before.len() + 1);
        assert_eq!(after.last().unwrap()["outcome"], "burned");
        assert_eq!(
            db.query_row("SELECT count(*) FROM promotion_outbox", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM promotion_receipts WHERE id=?1",
                ["2".repeat(32)],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
        assert_eq!(
            db.query_row("SELECT state FROM promotion_state", [], |r| r
                .get::<_, String>(0))
                .unwrap(),
            "proposed"
        );
        db.execute_batch("DROP TRIGGER fail_after_sign").unwrap();
        drop(k);
        let k = Kernel::open(dir.path(), hub, Arc::new(|| Some(1))).unwrap();
        // An interrupted signer is never reentered, even on byte-identical retry.
        assert!(matches!(
            k.promotion_request(
                caller(),
                input,
                Arc::new(FixtureAuthority),
                Some(signer.clone())
            )
            .await,
            Err(coglet_hub::Error::Full)
        ));
        assert_eq!(*signer.generations.lock().unwrap(), [1]);
        let next = promote(&target, &p, "3");
        let receipt = k
            .promotion_request(
                caller(),
                next.clone(),
                Arc::new(FixtureAuthority),
                Some(signer.clone()),
            )
            .await
            .unwrap();
        assert_eq!(
            wire::decode(&receipt).unwrap()["result"]["state"],
            "activating"
        );
        assert_eq!(*signer.generations.lock().unwrap(), [1, 2]);
        assert_eq!(watermark(&db), 2);
        let retained: Vec<u8> = db
            .query_row("SELECT bundle FROM promotion_outbox", [], |r| r.get(0))
            .unwrap();
        assert_eq!(Patch::decode(&retained).unwrap().value()["generation"], 2);
        let operation: String = db
            .query_row("SELECT operation_id FROM promotion_outbox", [], |r| {
                r.get(0)
            })
            .unwrap();
        let reserved: String = db
            .query_row(
                "SELECT operation_id FROM promotion_signing_reservations WHERE request_id=?1",
                ["3".repeat(32)],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(operation, reserved);
        assert_eq!(
            k.promotion_request(caller(), next, Arc::new(FixtureAuthority), None)
                .await
                .unwrap(),
            receipt
        );
        assert_eq!(*signer.generations.lock().unwrap(), [1, 2]);
    }
}

#[tokio::test]
async fn signer_error_burns_generation_and_exact_rejection_replays() {
    let dir = tempfile::tempdir().unwrap();
    let (k, hub, target) = setup(dir.path()).await;
    let p = request(&k, caller(), &propose(&target, "1")).await;
    let input = promote(&target, &p, "2");
    let failing = Arc::new(RecordingSigner {
        fail_after_sign: true,
        ..Default::default()
    });
    let receipt = k
        .promotion_request(
            caller(),
            input.clone(),
            Arc::new(FixtureAuthority),
            Some(failing.clone()),
        )
        .await
        .unwrap();
    assert_eq!(
        wire::decode(&receipt).unwrap()["error"]["code"],
        "unavailable"
    );
    assert_eq!(*failing.generations.lock().unwrap(), [1]);
    drop(k);
    let k = Kernel::open(dir.path(), hub, Arc::new(|| Some(1))).unwrap();
    assert_eq!(
        k.promotion_request(
            caller(),
            input.clone(),
            Arc::new(FixtureAuthority),
            Some(failing.clone())
        )
        .await
        .unwrap(),
        receipt
    );
    assert_eq!(*failing.generations.lock().unwrap(), [1]);
    let mut conflict = wire::decode(&input).unwrap();
    conflict["expected_generation"] = json!(1);
    let conflict = k
        .promotion_request(
            caller(),
            wire::encode(&conflict).unwrap(),
            Arc::new(FixtureAuthority),
            Some(failing.clone()),
        )
        .await
        .unwrap();
    assert_eq!(
        wire::decode(&conflict).unwrap()["error"]["code"],
        "conflict"
    );
    let next = Arc::new(RecordingSigner::default());
    k.promotion_request(
        caller(),
        promote(&target, &p, "3"),
        Arc::new(FixtureAuthority),
        Some(next.clone()),
    )
    .await
    .unwrap();
    assert_eq!(*next.generations.lock().unwrap(), [2]);
}

#[tokio::test]
async fn reservation_audit_failure_prevents_signing_and_does_not_burn() {
    let dir = tempfile::tempdir().unwrap();
    let (k, _, target) = setup(dir.path()).await;
    let p = request(&k, caller(), &propose(&target, "1")).await;
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    db.execute_batch("CREATE TRIGGER fail_reservation BEFORE INSERT ON audit BEGIN SELECT RAISE(ABORT,'fault'); END;").unwrap();
    let signer = Arc::new(RecordingSigner::default());
    let input = promote(&target, &p, "2");
    let before = k.audit().await.unwrap();
    assert!(
        k.promotion_request(
            caller(),
            input.clone(),
            Arc::new(FixtureAuthority),
            Some(signer.clone())
        )
        .await
        .is_err()
    );
    assert!(signer.generations.lock().unwrap().is_empty());
    assert_eq!(k.audit().await.unwrap(), before);
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM promotion_signing_reservations",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    db.execute_batch("DROP TRIGGER fail_reservation").unwrap();
    k.promotion_request(
        caller(),
        input,
        Arc::new(FixtureAuthority),
        Some(signer.clone()),
    )
    .await
    .unwrap();
    assert_eq!(*signer.generations.lock().unwrap(), [1]);
}

#[tokio::test]
async fn distinct_kernel_connections_never_sign_the_same_reserved_generation() {
    let dir = tempfile::tempdir().unwrap();
    let (k, hub, target) = setup(dir.path()).await;
    let other = Kernel::open(dir.path(), hub, Arc::new(|| Some(1))).unwrap();
    let p = request(&k, caller(), &propose(&target, "1")).await;
    // Refuse AFTER signing so both distinct requests can reach the signer while
    // promotion_state stays proposed. Their allocator transactions must serialize.
    let signer = Arc::new(RecordingSigner {
        fail_after_sign: true,
        ..Default::default()
    });
    let (a, b) = tokio::join!(
        k.promotion_request(
            caller(),
            promote(&target, &p, "2"),
            Arc::new(FixtureAuthority),
            Some(signer.clone())
        ),
        other.promotion_request(
            caller(),
            promote(&target, &p, "3"),
            Arc::new(FixtureAuthority),
            Some(signer.clone())
        )
    );
    assert_eq!(
        wire::decode(&a.unwrap()).unwrap()["error"]["code"],
        "unavailable"
    );
    assert_eq!(
        wire::decode(&b.unwrap()).unwrap()["error"]["code"],
        "unavailable"
    );
    let mut generations = signer.generations.lock().unwrap().clone();
    generations.sort_unstable();
    assert_eq!(generations, [1, 2]);
}

#[tokio::test]
async fn signing_crash_child() {
    let Some(root) = std::env::var_os("COGLET_TEST_SIGNING_CRASH_ROOT") else {
        return;
    };
    struct CrashSigner(std::path::PathBuf);
    impl PromotionBoundary for CrashSigner {
        fn prepare(&self, b: &GateBinding, generation: u64) -> coglet_hub::Result<BoundaryIntent> {
            let signed = fixture_intent(b, generation);
            // Leave actual valid signed bytes outside SQLite, then die without
            // running the admission transaction's destructor or retaining receipt.
            std::fs::write(self.0.join("escaped-patch.cbor"), &signed.patch).unwrap();
            std::process::exit(73);
        }
    }
    let root = std::path::PathBuf::from(root);
    let k = Kernel::open(
        &root,
        SecretKey::from_bytes(&[42; 32]).public(),
        Arc::new(|| Some(1)),
    )
    .unwrap();
    let input = std::fs::read(root.join("promote.cbor")).unwrap();
    let _ = k
        .promotion_request(
            caller(),
            input,
            Arc::new(FixtureAuthority),
            Some(Arc::new(CrashSigner(root))),
        )
        .await;
    panic!("crash signer was not entered");
}

#[tokio::test]
async fn process_death_after_signing_never_reuses_escaped_generation() {
    let dir = tempfile::tempdir().unwrap();
    let (k, hub, target) = setup(dir.path()).await;
    let p = request(&k, caller(), &propose(&target, "1")).await;
    let input = promote(&target, &p, "2");
    std::fs::write(dir.path().join("promote.cbor"), &input).unwrap();
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "signing_reservations::signing_crash_child",
            "--nocapture",
        ])
        .env("COGLET_TEST_SIGNING_CRASH_ROOT", dir.path())
        .output()
        .unwrap();
    assert_eq!(
        child.status.code(),
        Some(73),
        "{}",
        String::from_utf8_lossy(&child.stdout)
    );
    let escaped = std::fs::read(dir.path().join("escaped-patch.cbor")).unwrap();
    let signed = Patch::decode(&escaped).unwrap();
    signed.verify(&hub.to_string(), &target).unwrap();
    assert_eq!(signed.value()["generation"], 1);
    drop(k);
    let k = Kernel::open(dir.path(), hub, Arc::new(|| Some(1))).unwrap();
    let signer = Arc::new(RecordingSigner::default());
    assert!(matches!(
        k.promotion_request(
            caller(),
            input.clone(),
            Arc::new(FixtureAuthority),
            Some(signer.clone())
        )
        .await,
        Err(coglet_hub::Error::Full)
    ));
    assert!(signer.generations.lock().unwrap().is_empty());
    // A different Kernel must reject every conflicting shape before retaining
    // any receipt in the scope owned by this interrupted reservation.
    let other = Kernel::open(dir.path(), hub, Arc::new(|| Some(1))).unwrap();
    let mut malformed = wire::decode(&input).unwrap();
    malformed["version"] = json!("invalid");
    let mut cross_kind = propose(&target, "2");
    cross_kind["candidate"] = json!("c".repeat(64));
    let before = other.audit().await.unwrap();
    let (a, b) = tokio::join!(
        k.promotion_request(
            caller(),
            wire::encode(&malformed).unwrap(),
            Arc::new(FixtureAuthority),
            Some(signer.clone())
        ),
        other.promotion_request(
            caller(),
            wire::encode(&cross_kind).unwrap(),
            Arc::new(FixtureAuthority),
            Some(signer.clone())
        )
    );
    for reply in [a.unwrap(), b.unwrap()] {
        assert_eq!(wire::decode(&reply).unwrap()["error"]["code"], "conflict");
    }
    assert_eq!(other.audit().await.unwrap(), before);
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM promotion_receipts WHERE id=?1",
            ["2".repeat(32)],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    let mut changed = wire::decode(&input).unwrap();
    changed["expected_generation"] = json!(1);
    let reply = k
        .promotion_request(
            caller(),
            wire::encode(&changed).unwrap(),
            Arc::new(FixtureAuthority),
            Some(signer.clone()),
        )
        .await
        .unwrap();
    assert_eq!(wire::decode(&reply).unwrap()["error"]["code"], "conflict");
    let mut changed_context = caller();
    changed_context.ticket = Some(TicketLink {
        ticket_id: "f".repeat(32),
        revision: 1,
        evidence_ref: "artifact:other".into(),
    });
    let reply = k
        .promotion_request(
            changed_context,
            input,
            Arc::new(FixtureAuthority),
            Some(signer.clone()),
        )
        .await
        .unwrap();
    assert_eq!(wire::decode(&reply).unwrap()["error"]["code"], "conflict");
    k.promotion_request(
        caller(),
        promote(&target, &p, "3"),
        Arc::new(FixtureAuthority),
        Some(signer.clone()),
    )
    .await
    .unwrap();
    assert_eq!(*signer.generations.lock().unwrap(), [2]);
}

#[tokio::test]
async fn allocator_exhaustion_never_enters_signer() {
    let dir = tempfile::tempdir().unwrap();
    let (k, _, target) = setup(dir.path()).await;
    let p = request(&k, caller(), &propose(&target, "1")).await;
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    db.execute(
        "INSERT INTO promotion_signing_watermarks VALUES(?1,?2)",
        rusqlite::params![target, u64::MAX.to_string()],
    )
    .unwrap();
    let signer = Arc::new(RecordingSigner::default());
    let receipt = k
        .promotion_request(
            caller(),
            promote(&target, &p, "2"),
            Arc::new(FixtureAuthority),
            Some(signer.clone()),
        )
        .await
        .unwrap();
    assert_eq!(
        wire::decode(&receipt).unwrap()["error"]["code"],
        "unavailable"
    );
    assert!(signer.generations.lock().unwrap().is_empty());
    assert_eq!(watermark(&db), u64::MAX);
}
