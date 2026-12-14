#[tokio::test]
async fn optional_unverified_approval_is_rejected_without_secret_in_audit() {
    let dir = tempfile::tempdir().unwrap();
    let (k, _, target) = setup(dir.path()).await;
    let mut v = propose(&target, "1");
    v["approval_ref"] = json!("secret:must-not-reach-audit");
    assert_eq!(
        request(&k, caller(), &v).await["error"]["code"],
        "permission_denied"
    );
    assert!(
        !serde_json::to_string(&k.audit().await.unwrap())
            .unwrap()
            .contains("secret:must-not-reach-audit")
    );
}

#[tokio::test]
async fn rejection_receipt_is_exact_after_fault_and_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (k, hub, target) = setup(dir.path()).await;
    let mut v = propose(&target, "1");
    v["expected_generation"] = json!(1);
    let bytes = wire::encode(&v).unwrap();
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    let before = k.audit().await.unwrap();
    db.execute_batch("CREATE TRIGGER fail_rejection BEFORE INSERT ON audit BEGIN SELECT RAISE(ABORT,'fault'); END;").unwrap();
    assert!(
        k.promotion_request(caller(), bytes.clone(), Arc::new(FixtureAuthority),)
            .await
            .is_err()
    );
    assert_eq!(k.audit().await.unwrap(), before);
    db.execute_batch("DROP TRIGGER fail_rejection").unwrap();
    let receipt = k
        .promotion_request(caller(), bytes.clone(), Arc::new(FixtureAuthority))
        .await
        .unwrap();
    assert_eq!(wire::decode(&receipt).unwrap()["error"]["code"], "conflict");
    drop(k);
    let k = Kernel::open(dir.path(), hub, Arc::new(|| Some(1))).unwrap();
    let before = k.audit().await.unwrap();
    assert_eq!(
        k.promotion_request(caller(), bytes, Arc::new(FixtureAuthority),)
            .await
            .unwrap(),
        receipt
    );
    assert_eq!(k.audit().await.unwrap(), before);
}

#[tokio::test]
async fn proposal_rejects_wrong_base_generation_policy_and_ended_ticket() {
    let dir = tempfile::tempdir().unwrap();
    let (k, _, target) = setup(dir.path()).await;
    for (id, field, value) in [
        ("1", "base", json!("c".repeat(64))),
        ("2", "expected_generation", json!(1)),
        ("3", "policy_revision", json!("c".repeat(32))),
    ] {
        let mut v = propose(&target, id);
        v[field] = value;
        assert_eq!(
            request(&k, caller(), &v).await["error"]["code"],
            "conflict",
            "{field}"
        );
    }
    let mut c = ticket_caller();
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    db.execute(
        "INSERT INTO ended_tickets(actor,ticket) VALUES(?1,?2)",
        rusqlite::params![c.actor, "e".repeat(32)],
    )
    .unwrap();
    assert_eq!(
        request(&k, c, &propose(&target, "4")).await["error"]["code"],
        "permission_denied"
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM promotion_proposals", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn simultaneous_distinct_requests_have_one_pending_proposal() {
    let dir = tempfile::tempdir().unwrap();
    let (k, hub, target) = setup(dir.path()).await;
    let other = Kernel::open(dir.path(), hub, Arc::new(|| Some(1))).unwrap();
    let first = propose(&target, "1");
    let second = propose(&target, "2");
    let (a, b) = tokio::join!(
        request(&k, caller(), &first),
        request(&other, caller(), &second)
    );
    assert_eq!(
        [a["ok"].as_bool().unwrap(), b["ok"].as_bool().unwrap()]
            .iter()
            .filter(|&&v| v)
            .count(),
        1
    );
    let denied = if a["ok"] == true { b } else { a };
    assert_eq!(denied["error"]["code"], "conflict");
}

#[tokio::test]
async fn same_actor_and_id_on_other_target_does_not_alias_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let (k, _, target) = setup(dir.path()).await;
    assert_eq!(
        request(&k, caller(), &propose(&target, "1")).await["ok"],
        true
    );
    let other_target = format!("coglet:{}", "9".repeat(64));
    assert_eq!(
        request(&k, caller(), &propose(&other_target, "1")).await["error"]["code"],
        "permission_denied"
    );
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM promotion_receipts", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        2
    );
}

#[tokio::test]
async fn generation_overflow_leaves_proposal_unactivated() {
    let dir = tempfile::tempdir().unwrap();
    let (k, _, target) = setup(dir.path()).await;
    let p = request(&k, caller(), &propose(&target, "1")).await;
    let mut v = json!({"version":"0.1","op":"promote","correlation_id":"2".repeat(32),"coglet":target,
        "proposal_id":p["result"]["proposal_id"],"expected_generation":0});
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    db.execute(
        "UPDATE promotion_state SET generation=?1",
        [u64::MAX.to_string()],
    )
    .unwrap();
    v["expected_generation"] = json!(u64::MAX);
    v["correlation_id"] = json!("3".repeat(32));
    assert_eq!(
        request(&k, caller(), &v).await["error"]["code"],
        "unavailable"
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM promotion_outbox", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        db.query_row("SELECT state FROM promotion_state", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "proposed"
    );
}

#[tokio::test]
async fn invalid_boundary_bindings_or_bundle_hash_never_enter_outbox() {
    use coglet_hub::kernel::promotion::{BoundaryIntent, PromotionBoundary};
    struct InvalidBoundary(EndpointId, &'static str);
    impl PromotionBoundary for InvalidBoundary {
        fn prepare(&self, b: &GateBinding, g: u64) -> coglet_hub::Result<BoundaryIntent> {
            assert_eq!(self.0, SecretKey::from_bytes(&[42; 32]).public());
            let mut intent = fixture_intent(b, g);
            let mut value = wire::decode(&intent.patch).unwrap();
            match self.1 {
                "generation" => value["generation"] = json!(g + 1),
                "sha256" => intent.sha256 = "0".repeat(64),
                "revision" => value["revision"] = json!("c".repeat(64)),
                "base" => value["base"] = json!("c".repeat(64)),
                "path" => value["files"][0]["path"] = json!("../data/private"),
                "tree" => value["files"][0]["bytes"] = json!("00"),
                "missing_executable" => value["files"][0]["path"] = json!("other"),
                "initial_snapshot" => intent.base_files = fixture_files(),
                "signature" => value["signature"] = json!("0".repeat(128)),
                "router" | "coglet" | "encoding" => {}
                _ => unreachable!(),
            }
            if !matches!(self.1, "signature" | "sha256") {
                let key = if self.1 == "router" {
                    SecretKey::generate()
                } else {
                    SecretKey::from_bytes(&[42; 32])
                };
                let target = if self.1 == "coglet" {
                    format!("coglet:{}", "9".repeat(64))
                } else {
                    b.coglet.clone()
                };
                sign_fixture(&mut value, &key, &target);
            }
            intent.patch = wire::encode(&value).unwrap();
            if self.1 == "encoding" {
                intent.patch.push(0);
            }
            if self.1 != "sha256" {
                intent.sha256 = hex::encode(Sha256::digest(&intent.patch));
            }
            Ok(intent)
        }
    }
    for (id, field) in [
        ("2", "generation"),
        ("3", "sha256"),
        ("4", "revision"),
        ("5", "base"),
        ("6", "path"),
        ("7", "signature"),
        ("8", "router"),
        ("9", "coglet"),
        ("a", "encoding"),
        ("b", "tree"),
        ("c", "missing_executable"),
        ("d", "initial_snapshot"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (k, hub, target, device_key) = setup_dispatch(dir.path()).await;
        let p = request(&k, caller(), &propose(&target, "1")).await;
        let v = json!({"version":"0.1","op":"promote","correlation_id":id.repeat(32),"coglet":target,
            "proposal_id":p["result"]["proposal_id"],"expected_generation":0});
        assert_eq!(
            request(&k, caller(), &v).await["result"]["state"],
            "activating"
        );
        let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
        let (router, peer, session) = connect_dispatch(&k, device_key).await;
        assert!(
            k.dispatch_promotion(
                &target,
                &unsigned_operation(&db),
                session,
                Arc::new(FixtureAuthority),
                Arc::new(InvalidBoundary(hub, field)),
            )
            .await
            .is_err(),
            "{field}"
        );
        assert_eq!(
            db.query_row("SELECT count(*) FROM promotion_outbox", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0,
            "{field}"
        );
        assert_eq!(
            db.query_row("SELECT generation FROM promotion_state", [], |r| r
                .get::<_, String>(0))
                .unwrap(),
            "1"
        );
        peer.close().await;
        router.close().await;
    }
}

#[test]
fn incompatible_unreleased_outbox_schema_fails_closed_on_open() {
    let dir = tempfile::tempdir().unwrap();
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    db.execute_batch(
        "CREATE TABLE promotion_outbox(operation_id TEXT PRIMARY KEY,intent BLOB NOT NULL);",
    )
    .unwrap();
    assert!(
        Kernel::open(
            dir.path(),
            SecretKey::generate().public(),
            Arc::new(|| Some(1))
        )
        .is_err()
    );
}
