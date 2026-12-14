
struct ChangingAuthority(std::sync::atomic::AtomicUsize);
impl GateAuthority for ChangingAuthority {
    fn verify(&self, _: &GateReport, _: &GateBinding) -> coglet_hub::Result<()> {
        Ok(())
    }
}
impl PromotionAuthority for ChangingAuthority {
    fn executable_policy(
        &self,
        _: &GateBinding,
        _: &BuiltCandidate,
        files: &BTreeMap<String, String>,
    ) -> coglet_hub::Result<()> {
        fixture_executable_policy(files)
    }
    fn now_ms(&self) -> coglet_hub::Result<u64> {
        Ok(10)
    }
    fn authorize(&self, _: &PromotionCaller, _: &str, _: &str) -> coglet_hub::Result<String> {
        Ok(format!(
            "grant-{}",
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        ))
    }
    fn built_candidate(&self, b: &GateBinding) -> coglet_hub::Result<BuiltCandidate> {
        FixtureAuthority.built_candidate(b)
    }
    fn approval(
        &self,
        c: &PromotionCaller,
        b: &GateBinding,
        id: &str,
        r: &str,
    ) -> coglet_hub::Result<()> {
        FixtureAuthority.approval(c, b, id, r)
    }
    fn compatibility(&self, b: &GateBinding, built: &BuiltCandidate) -> coglet_hub::Result<()> {
        FixtureAuthority.compatibility(b, built)
    }
    fn ticket(
        &self,
        c: &PromotionCaller,
        b: &GateBinding,
        t: &TicketLink,
        v: &Value,
        built: &BuiltCandidate,
    ) -> coglet_hub::Result<coglet_hub::kernel::promotion::TicketRules> {
        FixtureAuthority.ticket(c, b, t, v, built)
    }
}
#[tokio::test]
async fn authority_cas_rejection_rolls_back_proposal_but_retains_receipt_and_audit() {
    let dir = tempfile::tempdir().unwrap();
    let (k, _, target) = setup(dir.path()).await;
    let authority = Arc::new(ChangingAuthority(std::sync::atomic::AtomicUsize::new(0)));
    let bytes = wire::encode(&propose(&target, "2")).unwrap();
    let reply = k
        .promotion_request(caller(), bytes, authority)
        .await
        .unwrap();
    assert_eq!(wire::decode(&reply).unwrap()["error"]["code"], "conflict");
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM promotion_proposals", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM promotion_receipts", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        k.audit().await.unwrap().last().unwrap()["phase"],
        "rejected"
    );
    assert_eq!(
        request(&k, caller(), &propose(&target, "3")).await["result"]["state"],
        "proposed"
    );
}
#[tokio::test]
async fn promote_admits_one_exact_unsigned_intent_without_claiming_activation() {
    let dir = tempfile::tempdir().unwrap();
    let (k, hub, target) = setup(dir.path()).await;
    let p = request(&k, caller(), &propose(&target, "1")).await;
    let v = json!({"version":"0.1","op":"promote","correlation_id":"2".repeat(32),"coglet":target,
        "proposal_id":p["result"]["proposal_id"],"expected_generation":0});
    let input = wire::encode(&v).unwrap();
    let receipt = k
        .promotion_request(caller(), input.clone(), Arc::new(FixtureAuthority))
        .await
        .unwrap();
    assert_eq!(
        wire::decode(&receipt).unwrap()["result"]["state"],
        "activating"
    );
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM promotion_unsigned_intents_v1",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    let (bytes, operation_id): (Vec<u8>, String) = db
        .query_row(
            "SELECT intent,operation_id FROM promotion_unsigned_intents_v1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    let metadata = wire::decode(&bytes).unwrap();
    assert_eq!(metadata["domain"], "coglet.promotion.unsigned/v1");
    assert!(metadata.get("intent").is_none());
    assert_eq!(
        db.query_row("SELECT count(*) FROM promotion_outbox", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        metadata["proposal_request"]["correlation_id"],
        "1".repeat(32)
    );
    assert_eq!(metadata["operation_id"], operation_id);
    assert_eq!(metadata["proposal_context"]["actor"], caller().actor);
    assert_eq!(
        metadata["promote_request"]["correlation_id"],
        v["correlation_id"]
    );
    let (live, g): (Option<String>, String) = db
        .query_row(
            "SELECT live_commit,generation FROM promotion_state",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(live, None);
    assert_eq!(g, "1");
    let before_replacement = k.audit().await.unwrap();
    assert!(matches!(
        k.install_policy(
            wire::encode(&policy(&target, "b")).unwrap(),
            Some("a".repeat(32))
        )
        .await,
        Err(coglet_hub::Error::Conflict(_))
    ));
    assert_eq!(k.audit().await.unwrap(), before_replacement);
    assert_eq!(
        db.query_row("SELECT revision FROM policy_current", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "a".repeat(32)
    );
    assert_eq!(
        db.query_row("SELECT generation FROM promotion_state", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "1"
    );
    assert_eq!(
        db.query_row(
            "SELECT intent FROM promotion_unsigned_intents_v1",
            [],
            |r| r.get::<_, Vec<u8>>(0)
        )
        .unwrap(),
        bytes
    );
    drop(k);
    let k = Kernel::open(dir.path(), hub, Arc::new(|| Some(1))).unwrap();
    assert_eq!(
        k.promotion_request(caller(), input, Arc::new(FixtureAuthority))
            .await
            .unwrap(),
        receipt
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM promotion_unsigned_intents_v1",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
}

#[tokio::test]
async fn policy_replacement_invalidates_unactivated_proposal_and_audit_failure_is_atomic() {
    let dir = tempfile::tempdir().unwrap();
    let (k, _, target) = setup(dir.path()).await;
    request(&k, caller(), &propose(&target, "1")).await;
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER fail_audit BEFORE INSERT ON audit BEGIN SELECT RAISE(ABORT,'fault'); END;",
    )
    .unwrap();
    let next = wire::encode(&policy(&target, "b")).unwrap();
    assert!(
        k.install_policy(next.clone(), Some("a".repeat(32)))
            .await
            .is_err()
    );
    assert_eq!(
        db.query_row("SELECT state FROM promotion_proposals", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "proposed"
    );
    db.execute_batch("DROP TRIGGER fail_audit").unwrap();
    k.install_policy(next, Some("a".repeat(32))).await.unwrap();
    assert_eq!(
        db.query_row("SELECT state FROM promotion_proposals", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "invalidated"
    );
    let mut v = propose(&target, "2");
    v["policy_revision"] = json!("b".repeat(32));
    v["gates"][0]["policy_revision"] = json!("b".repeat(32));
    assert_eq!(
        request(&k, caller(), &v).await["result"]["state"],
        "proposed"
    );
}
