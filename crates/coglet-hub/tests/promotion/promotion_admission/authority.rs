#[tokio::test]
async fn admission_rejects_a_different_valid_delegation_at_the_same_generation() {
    let dir = tempfile::tempdir().unwrap();
    let key = SecretKey::generate();
    let (k, hub, target) = setup_with_coglet_key(dir.path(), &key).await;
    let path = dir.path().join("kernel.db");
    let db = rusqlite::Connection::open(&path).unwrap();
    let original: String = db
        .query_row("SELECT signed FROM proto_delegations", [], |r| r.get(0))
        .unwrap();
    let mut signed: Value = serde_json::from_str(&original).unwrap();
    let device = signed["statement"]["device"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    signed["statement"]["expires"] = json!(999);
    let signature = key.sign(&signing::preimage("delegation", &signed["statement"]).unwrap());
    signed["signature"] = json!(hex::encode(signature.to_bytes()));
    // Deliberately bypass the operator replacement rules to simulate row drift.
    assert_eq!(
        db.execute(
            "UPDATE proto_delegations SET signed=?1",
            [signed.to_string()]
        )
        .unwrap(),
        1
    );
    coglet_proto::authority::Authority::open(path)
        .unwrap()
        .authorize_delegation(hub, device, &target, "manage.patch", || Some(1), 9)
        .unwrap();
    let input = propose(&target, "1");
    let reply = request(&k, caller(), &input).await;
    assert_eq!(reply["error"]["code"], "permission_denied", "{reply}");
    db.execute("UPDATE proto_delegations SET signed=?1", [original])
        .unwrap();
    assert_eq!(request(&k, caller(), &input).await, reply);
    assert_eq!(
        request(&k, caller(), &propose(&target, "2")).await["result"]["state"],
        "proposed"
    );
}

#[tokio::test]
async fn admission_checks_canonical_authority_counters_without_narrowing_u64() {
    let dir = tempfile::tempdir().unwrap();
    let (k, _, target) = setup(dir.path()).await;
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    for (request_id, fault, repair) in [
        (
            "1",
            "UPDATE proto_grants SET expires='+1000'",
            "UPDATE proto_grants SET expires='1000'",
        ),
        (
            "2",
            "UPDATE proto_grants SET generation='03'",
            "UPDATE proto_grants SET generation='3'",
        ),
        (
            "3",
            "UPDATE proto_delegations SET generation='09'",
            "UPDATE proto_delegations SET generation='9'",
        ),
    ] {
        db.execute_batch(fault).unwrap();
        let reply = request(&k, caller(), &propose(&target, request_id)).await;
        assert_eq!(
            reply["error"]["code"], "permission_denied",
            "{fault}: {reply}"
        );
        db.execute_batch(repair).unwrap();
    }

    let config: String = db
        .query_row("SELECT config FROM registry", [], |row| row.get(0))
        .unwrap();
    let mut registration: Registration = serde_json::from_str(&config).unwrap();
    registration.grant_generation = u64::MAX;
    db.execute(
        "UPDATE registry SET config=?1",
        [serde_json::to_string(&registration).unwrap()],
    )
    .unwrap();
    db.execute(
        "UPDATE proto_grants SET generation=?1,expires=?1",
        [u64::MAX.to_string()],
    )
    .unwrap();
    assert_eq!(
        request(&k, caller(), &propose(&target, "4")).await["result"]["state"],
        "proposed"
    );
}

#[tokio::test]
async fn admission_requires_fresh_nondecreasing_unix_time() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    for (initial, final_sample, allowed) in [
        (Some(2), Some(999), true),
        (Some(2), Some(1), false),
        (Some(2), Some(1000), false),
        (Some(2), None, false),
        (None, None, false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (k, hub, target) = setup(dir.path()).await;
        drop(k);
        let reads = Arc::new(AtomicUsize::new(0));
        let samples = reads.clone();
        let k = Kernel::open(
            dir.path(),
            hub,
            Arc::new(move || match samples.fetch_add(1, Ordering::Relaxed) {
                0 => initial,
                1 => final_sample,
                _ => panic!("unexpected Unix clock read"),
            }),
        )
        .unwrap();
        let input = propose(&target, "1");
        let reply = request(&k, caller(), &input).await;
        assert_eq!(
            reply["ok"], allowed,
            "{initial:?}, {final_sample:?}: {reply}"
        );
        if !allowed {
            assert_eq!(reply["error"]["code"], "permission_denied");
        }
        let expected_reads = if initial.is_some() { 2 } else { 1 };
        assert_eq!(reads.load(Ordering::Relaxed), expected_reads);
        assert_eq!(request(&k, caller(), &input).await, reply);
        assert_eq!(reads.load(Ordering::Relaxed), expected_reads);
    }
}

#[tokio::test]
async fn dispatch_rechecks_expiry_after_preparation_and_keeps_burned_generation() {
    use coglet_hub::kernel::promotion::PromotionBoundary;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct AdvanceClock(Arc<AtomicU64>);
    impl PromotionBoundary for AdvanceClock {
        fn prepare(&self, b: &GateBinding, g: u64) -> coglet_hub::Result<BoundaryIntent> {
            self.0.store(1000, Ordering::Relaxed);
            Ok(fixture_intent(b, g))
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let (k, hub, target, device_key) = setup_dispatch(dir.path()).await;
    drop(k);
    let now = Arc::new(AtomicU64::new(1));
    let sample = now.clone();
    let k = Kernel::open(
        dir.path(),
        hub,
        Arc::new(move || Some(sample.load(Ordering::Relaxed))),
    )
    .unwrap();
    let proposed = request(&k, caller(), &propose(&target, "1")).await;
    let input = json!({"version":"0.1","op":"promote","correlation_id":"2".repeat(32),"coglet":target,
        "proposal_id":proposed["result"]["proposal_id"],"expected_generation":0});
    let reply = request(&k, caller(), &input).await;
    assert_eq!(reply["result"]["state"], "activating");
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    let operation = unsigned_operation(&db);
    let (router, peer, session) = connect_dispatch(&k, device_key).await;
    let signer = Arc::new(AdvanceClock(now.clone()));
    assert!(
        k.dispatch_promotion(
            &target,
            &operation,
            session.clone(),
            Arc::new(FixtureAuthority),
            signer.clone()
        )
        .await
        .is_err()
    );
    now.store(1, Ordering::Relaxed);
    assert!(matches!(
        k.dispatch_promotion(
            &target,
            &operation,
            session,
            Arc::new(FixtureAuthority),
            signer
        )
        .await,
        Err(coglet_hub::Error::Unavailable)
    ));
    assert_eq!(request(&k, caller(), &input).await, reply);
    peer.close().await;
    router.close().await;
    let (state, generation, watermark, outbox): (String, String, String, i64) = db
        .query_row(
            "SELECT s.state,s.generation,w.generation,(SELECT count(*) FROM promotion_outbox)
             FROM promotion_state s JOIN promotion_signing_watermarks w USING(target)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(
        (
            state.as_str(),
            generation.as_str(),
            watermark.as_str(),
            outbox
        ),
        ("activating", "1", "1", 0)
    );
}

#[tokio::test]
async fn shared_authority_storage_fault_does_not_consume_request_id() {
    for (fault, repair) in [
        (
            "ALTER TABLE proto_grants RENAME TO saved_grants",
            "ALTER TABLE saved_grants RENAME TO proto_grants",
        ),
        (
            "CREATE TABLE saved_delegations AS SELECT signed FROM proto_delegations;
             UPDATE proto_delegations SET signed='{'",
            "UPDATE proto_delegations SET signed=(SELECT signed FROM saved_delegations);
             DROP TABLE saved_delegations",
        ),
        (
            "CREATE TRIGGER fault_signed AFTER INSERT ON promotion_proposals BEGIN
                 UPDATE proto_delegations SET signed='{';
             END",
            "DROP TRIGGER fault_signed",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (k, _, target) = setup(dir.path()).await;
        let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
        db.execute_batch(fault).unwrap();
        let input = wire::encode(&propose(&target, "1")).unwrap();
        let before = k.audit().await.unwrap();
        assert!(
            k.promotion_request(caller(), input.clone(), Arc::new(FixtureAuthority),)
                .await
                .is_err(),
            "{fault}"
        );
        assert_eq!(k.audit().await.unwrap(), before);
        db.execute_batch(repair).unwrap();
        let reply = k
            .promotion_request(caller(), input, Arc::new(FixtureAuthority))
            .await
            .unwrap();
        assert_eq!(wire::decode(&reply).unwrap()["result"]["state"], "proposed");
    }
}
