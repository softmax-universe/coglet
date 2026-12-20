//! Fixture signing/storage regressions, including real process death.
use super::*;
use coglet_hub::kernel::promotion::PromotionBoundary;
use std::sync::Mutex;

#[derive(Default)]
pub(super) struct RecordingSigner {
    pub(super) generations: Mutex<Vec<u64>>,
    pub(super) base_files: BTreeMap<String, String>,
    fail_after_sign: bool,
}
impl PromotionBoundary for RecordingSigner {
    fn prepare(&self, b: &GateBinding, generation: u64) -> coglet_hub::Result<BoundaryIntent> {
        self.generations.lock().unwrap().push(generation);
        let mut signed = fixture_intent(b, generation);
        if !self.base_files.is_empty() {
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

async fn admit(k: &Kernel, bytes: Vec<u8>) -> coglet_hub::Result<Vec<u8>> {
    k.promotion_request(caller(), bytes, Arc::new(FixtureAuthority))
        .await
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
async fn admission_faults_preserve_reserved_id_and_leave_generation_gap() {
    for table in [
        "promotion_unsigned_intents_v1",
        "promotion_receipts",
        "audit",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (k, hub, target) = setup(dir.path()).await;
        let p = request(&k, caller(), &propose(&target, "1")).await;
        let input = promote(&target, &p, "2");
        let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
        let predicate = if table == "audit" {
            "WHEN json_extract(NEW.record,'$.operation')='promote'"
        } else {
            ""
        };
        db.execute_batch(&format!("CREATE TRIGGER fail_admission BEFORE INSERT ON {table} {predicate} BEGIN SELECT RAISE(ABORT,'fault'); END;")).unwrap();
        let before = k.audit().await.unwrap();
        assert!(admit(&k, input.clone()).await.is_err(), "{table}");
        assert_eq!(watermark(&db), 1);
        let after = k.audit().await.unwrap();
        assert_eq!(&after[..before.len()], &before);
        assert_eq!(after.len(), before.len() + 1);
        assert_eq!(after.last().unwrap()["outcome"], "burned");
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM promotion_unsigned_intents_v1",
                [],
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
        db.execute_batch("DROP TRIGGER fail_admission").unwrap();
        drop(k);
        let k = Kernel::open(dir.path(), hub, Arc::new(|| Some(1))).unwrap();
        assert!(matches!(
            admit(&k, input.clone()).await,
            Err(coglet_hub::Error::Full)
        ));
        let mut malformed = wire::decode(&input).unwrap();
        malformed["version"] = json!("invalid");
        let (malformed, cross_kind) = tokio::join!(
            admit(&k, wire::encode(&malformed).unwrap()),
            admit(&k, wire::encode(&propose(&target, "2")).unwrap()),
        );
        for reply in [malformed.unwrap(), cross_kind.unwrap()] {
            assert_eq!(wire::decode(&reply).unwrap()["error"]["code"], "conflict");
        }
        assert_eq!(k.audit().await.unwrap(), after);

        let next = promote(&target, &p, "3");
        let receipt = admit(&k, next.clone()).await.unwrap();
        assert_eq!(
            wire::decode(&receipt).unwrap()["result"]["state"],
            "activating"
        );
        assert_eq!(watermark(&db), 2);
        let (operation, generation): (String, String) = db.query_row(
            "SELECT i.operation_id,i.generation FROM promotion_unsigned_intents_v1 i
             JOIN promotion_signing_reservations r USING(operation_id,generation) WHERE r.request_id=?1",
            ["3".repeat(32)], |r| Ok((r.get(0)?,r.get(1)?)),
        ).unwrap();
        assert_eq!(operation, unsigned_operation(&db));
        assert_eq!(generation, "2");
        assert_eq!(admit(&k, next).await.unwrap(), receipt);
    }
}

#[tokio::test]
async fn signer_error_preserves_burn_and_exact_admission_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let (k, hub, target, device_key) = setup_dispatch(dir.path()).await;
    let p = request(&k, caller(), &propose(&target, "1")).await;
    let input = promote(&target, &p, "2");
    let failing = Arc::new(RecordingSigner {
        fail_after_sign: true,
        ..Default::default()
    });
    let receipt = admit(&k, input.clone()).await.unwrap();
    assert_eq!(
        wire::decode(&receipt).unwrap()["result"]["state"],
        "activating"
    );
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    let operation = unsigned_operation(&db);
    let (router, peer, session) = connect_dispatch(&k, device_key).await;
    assert!(matches!(
        k.dispatch_promotion(
            &target,
            &operation,
            session.clone(),
            Arc::new(FixtureAuthority),
            failing.clone()
        )
        .await,
        Err(coglet_hub::Error::Full)
    ));
    let reopened = Kernel::open(dir.path(), hub, Arc::new(|| Some(1))).unwrap();
    assert!(matches!(
        reopened
            .dispatch_promotion(
                &target,
                &operation,
                session,
                Arc::new(FixtureAuthority),
                failing.clone()
            )
            .await,
        Err(coglet_hub::Error::Unavailable)
    ));
    assert_eq!(*failing.generations.lock().unwrap(), [1]);
    assert_eq!(watermark(&db), 1);
    assert_eq!(admit(&reopened, input).await.unwrap(), receipt);
    peer.close().await;
    router.close().await;
}

#[tokio::test]
async fn reservation_audit_failure_does_not_burn() {
    let dir = tempfile::tempdir().unwrap();
    let (k, _, target) = setup(dir.path()).await;
    let p = request(&k, caller(), &propose(&target, "1")).await;
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    db.execute_batch("CREATE TRIGGER fail_reservation BEFORE INSERT ON audit BEGIN SELECT RAISE(ABORT,'fault'); END;").unwrap();
    let input = promote(&target, &p, "2");
    let before = k.audit().await.unwrap();
    assert!(admit(&k, input.clone()).await.is_err());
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
    let receipt = admit(&k, input).await.unwrap();
    assert_eq!(
        wire::decode(&receipt).unwrap()["result"]["state"],
        "activating"
    );
    assert_eq!(watermark(&db), 1);
}

#[tokio::test]
async fn distinct_kernel_connections_reserve_distinct_generations_and_admit_one_intent() {
    let dir = tempfile::tempdir().unwrap();
    let (k, hub, target) = setup(dir.path()).await;
    let other = Kernel::open(dir.path(), hub, Arc::new(|| Some(1))).unwrap();
    let p = request(&k, caller(), &propose(&target, "1")).await;
    let (a, b) = tokio::join!(
        admit(&k, promote(&target, &p, "2")),
        admit(&other, promote(&target, &p, "3"))
    );
    let a = wire::decode(&a.unwrap()).unwrap();
    let b = wire::decode(&b.unwrap()).unwrap();
    assert_ne!(a["ok"], b["ok"]);
    for reply in [a, b] {
        if reply["ok"] == true {
            assert_eq!(reply["result"]["state"], "activating");
        } else {
            assert_eq!(reply["error"]["code"], "conflict");
        }
    }
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    let mut query = db
        .prepare("SELECT generation FROM promotion_signing_reservations ORDER BY generation")
        .unwrap();
    let generations = query
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(generations, ["1", "2"]);
    assert_eq!(watermark(&db), 2);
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
            std::fs::write(self.0.join("escaped-patch.cbor"), &signed.patch).unwrap();
            std::process::exit(73);
        }
    }
    let root = std::path::PathBuf::from(root);
    let hub = SecretKey::from_bytes(&[42; 32]).public();
    let k = Kernel::open(&root, hub, Arc::new(|| Some(1))).unwrap();
    let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    let target: String = db
        .query_row("SELECT target FROM promotion_state", [], |r| r.get(0))
        .unwrap();
    let device_key = SecretKey::from_bytes(
        &std::fs::read(root.join("fixture-device.key"))
            .unwrap()
            .try_into()
            .unwrap(),
    );
    let (_router, _peer, session) = connect_dispatch(&k, device_key).await;
    let result = k
        .dispatch_promotion(
            &target,
            &unsigned_operation(&db),
            session,
            Arc::new(FixtureAuthority),
            Arc::new(CrashSigner(root)),
        )
        .await;
    panic!("crash signer was not entered: {result:?}");
}

#[tokio::test]
async fn process_death_after_signing_never_reuses_escaped_generation() {
    let dir = tempfile::tempdir().unwrap();
    let (k, hub, target, device_key) = setup_dispatch(dir.path()).await;
    let p = request(&k, caller(), &propose(&target, "1")).await;
    let input = promote(&target, &p, "2");
    let original = admit(&k, input.clone()).await.unwrap();
    std::fs::write(dir.path().join("fixture-device.key"), device_key.to_bytes()).unwrap();
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "promotion_admission::signing_reservations::signing_crash_child",
            "--nocapture",
        ])
        .env("COGLET_TEST_SIGNING_CRASH_ROOT", dir.path())
        .output()
        .unwrap();
    assert_eq!(
        child.status.code(),
        Some(73),
        "stdout: {} stderr: {}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );
    let escaped = std::fs::read(dir.path().join("escaped-patch.cbor")).unwrap();
    let signed = Patch::decode(&escaped).unwrap();
    signed.verify(&hub.to_string(), &target).unwrap();
    assert_eq!(signed.value()["generation"], 1);

    let other = Kernel::open(dir.path(), hub, Arc::new(|| Some(1))).unwrap();
    let signer = Arc::new(RecordingSigner::default());
    let (router, peer, session) = connect_dispatch(&other, device_key).await;
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    let operation = unsigned_operation(&db);
    assert!(matches!(
        other
            .dispatch_promotion(
                &target,
                &operation,
                session,
                Arc::new(FixtureAuthority),
                signer.clone()
            )
            .await,
        Err(coglet_hub::Error::Unavailable)
    ));
    assert!(signer.generations.lock().unwrap().is_empty());
    assert_eq!(admit(&other, input).await.unwrap(), original);
    assert_eq!(watermark(&db), 1);
    for (table, expected) in [
        ("promotion_signing_reservations", 1),
        ("promotion_dispatch_signing_v1", 1),
        ("promotion_outbox", 0),
        ("promotion_dispatch_attempts", 0),
    ] {
        assert_eq!(
            db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            expected
        );
    }
    let fresh = admit(&other, promote(&target, &p, "3")).await.unwrap();
    assert_eq!(wire::decode(&fresh).unwrap()["error"]["code"], "conflict");
    assert_eq!(watermark(&db), 2);
    peer.close().await;
    router.close().await;
}

#[tokio::test]
async fn allocator_exhaustion_leaves_no_unsigned_intent() {
    let dir = tempfile::tempdir().unwrap();
    let (k, _, target) = setup(dir.path()).await;
    let p = request(&k, caller(), &propose(&target, "1")).await;
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    db.execute(
        "INSERT INTO promotion_signing_watermarks VALUES(?1,?2)",
        rusqlite::params![target, u64::MAX.to_string()],
    )
    .unwrap();
    let receipt = admit(&k, promote(&target, &p, "2")).await.unwrap();
    assert_eq!(
        wire::decode(&receipt).unwrap()["error"]["code"],
        "unavailable"
    );
    assert_eq!(watermark(&db), u64::MAX);
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM promotion_unsigned_intents_v1",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}
