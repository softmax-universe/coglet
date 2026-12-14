struct RevocableArtifacts(Arc<std::sync::atomic::AtomicBool>);
impl GateAuthority for RevocableArtifacts {
    fn verify(&self, _: &GateReport, _: &GateBinding) -> coglet_hub::Result<()> {
        if self.0.load(std::sync::atomic::Ordering::SeqCst) {
            Ok(())
        } else {
            Err(coglet_hub::Error::Denied)
        }
    }
}
impl PromotionAuthority for RevocableArtifacts {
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
    fn authorize(&self, c: &PromotionCaller, t: &str, o: &str) -> coglet_hub::Result<String> {
        FixtureAuthority.authorize(c, t, o)
    }
    fn built_candidate(&self, b: &GateBinding) -> coglet_hub::Result<BuiltCandidate> {
        FixtureAuthority.built_candidate(b)
    }
    fn compatibility(&self, b: &GateBinding, c: &BuiltCandidate) -> coglet_hub::Result<()> {
        FixtureAuthority.compatibility(b, c)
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
async fn artifact_revocation_during_boundary_preparation_rejects_without_outbox() {
    use coglet_hub::kernel::promotion::{BoundaryIntent, PromotionBoundary};
    struct Revoke(EndpointId, Arc<std::sync::atomic::AtomicBool>);
    impl PromotionBoundary for Revoke {
        fn prepare(&self, b: &GateBinding, g: u64) -> coglet_hub::Result<BoundaryIntent> {
            self.1.store(false, std::sync::atomic::Ordering::SeqCst);
            assert_eq!(self.0, SecretKey::from_bytes(&[42; 32]).public());
            Ok(fixture_intent(b, g))
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let (k, hub, target, device_key) = setup_dispatch(dir.path()).await;
    let p = request(&k, caller(), &propose(&target, "1")).await;
    let flag = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let v = json!({"version":"0.1","op":"promote","correlation_id":"2".repeat(32),"coglet":target,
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
            Arc::new(RevocableArtifacts(flag.clone())),
            Arc::new(Revoke(hub, flag)),
        )
        .await
        .is_err()
    );
    peer.close().await;
    router.close().await;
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
        "activating"
    );
}
#[tokio::test]
async fn signed_matching_tree_still_requires_built_digest_and_executable_policy() {
    use coglet_hub::kernel::promotion::PromotionBoundary;
    struct AlteredTree(BTreeMap<String, String>);
    impl PromotionBoundary for AlteredTree {
        fn prepare(&self, b: &GateBinding, g: u64) -> coglet_hub::Result<BoundaryIntent> {
            let mut value = json!({"revision":b.candidate,"generation":g,"signature":"0".repeat(128),
                "files":self.0.iter().map(|(path,bytes)|json!({"path":path,"bytes":bytes})).collect::<Vec<_>>()});
            sign_fixture(&mut value, &SecretKey::from_bytes(&[42; 32]), &b.coglet);
            let patch = wire::encode(&value).unwrap();
            Ok(BoundaryIntent {
                sha256: hex::encode(Sha256::digest(&patch)),
                patch,
                base_files: BTreeMap::new(),
            })
        }
    }
    for kind in ["digest", "policy", "missing_executable"] {
        let dir = tempfile::tempdir().unwrap();
        let (k, _, target, device_key) = setup_dispatch(dir.path()).await;
        let mut files = fixture_files();
        if kind == "digest" {
            files.insert(
                "bin/step.wasm".into(),
                hex::encode(wat::parse_str("(module (func))").unwrap()),
            );
        } else {
            files.insert("other".into(), "00".into());
        }
        if kind == "missing_executable" {
            files.remove("bin/step.wasm");
        }
        let mut proposal = propose(&target, "1");
        let revision = code_tree_hash(&files).unwrap();
        proposal["candidate"] = json!(revision);
        proposal["gates"][0]["candidate"] = json!(revision);
        let p = request(&k, caller(), &proposal).await;
        assert_eq!(p["result"]["state"], "proposed");
        let v = json!({"version":"0.1","op":"promote","correlation_id":"2".repeat(32),"coglet":target,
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
                Arc::new(AlteredTree(files)),
            )
            .await
            .is_err(),
            "{kind}"
        );
        peer.close().await;
        router.close().await;
        assert_eq!(
            db.query_row("SELECT count(*) FROM promotion_outbox", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
        assert_eq!(
            db.query_row("SELECT generation FROM promotion_state", [], |r| r
                .get::<_, String>(0))
                .unwrap(),
            "1"
        );
    }
}

#[tokio::test]
async fn proposal_receipt_is_exact_and_survives_restart_without_new_audit() {
    let dir = tempfile::tempdir().unwrap();
    let (k, hub, target) = setup(dir.path()).await;
    let input = propose(&target, "1");
    let result = request(&k, caller(), &input).await;
    assert_eq!(result["result"]["state"], "proposed");
    let before = k.audit().await.unwrap();
    assert_eq!(request(&k, caller(), &input).await, result);
    assert_eq!(k.audit().await.unwrap(), before);
    drop(k);
    let k = Kernel::open(dir.path(), hub, Arc::new(|| Some(1))).unwrap();
    assert_eq!(request(&k, caller(), &input).await, result);
    let mut conflicting = input.clone();
    conflicting["candidate"] = json!("c".repeat(64));
    assert_eq!(
        request(&k, caller(), &conflicting).await["error"]["code"],
        "conflict"
    );
    assert_eq!(request(&k, caller(), &input).await, result);
    assert_eq!(k.audit().await.unwrap(), before);
}
