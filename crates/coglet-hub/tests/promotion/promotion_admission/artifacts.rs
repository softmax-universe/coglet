struct ArtifactAuthority {
    compatible: bool,
    approved_id: String,
}
impl GateAuthority for ArtifactAuthority {
    fn verify(&self, r: &GateReport, b: &GateBinding) -> coglet_hub::Result<()> {
        FixtureAuthority.verify(r, b)
    }
}
impl PromotionAuthority for ArtifactAuthority {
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
    fn compatibility(&self, _: &GateBinding, _: &BuiltCandidate) -> coglet_hub::Result<()> {
        if self.compatible {
            Ok(())
        } else {
            Err(coglet_hub::Error::Denied)
        }
    }
    fn approval(
        &self,
        _: &PromotionCaller,
        _: &GateBinding,
        id: &str,
        _: &str,
    ) -> coglet_hub::Result<()> {
        if id == self.approved_id {
            Ok(())
        } else {
            Err(coglet_hub::Error::Denied)
        }
    }
    fn ticket(
        &self,
        _: &PromotionCaller,
        _: &GateBinding,
        t: &TicketLink,
        v: &Value,
        b: &BuiltCandidate,
    ) -> coglet_hub::Result<coglet_hub::kernel::promotion::TicketRules> {
        if t.evidence_ref != "artifact:done"
            || b.signature_ref != "artifact:build"
            || v["candidate"] != fixture_revision()
        {
            return Err(coglet_hub::Error::Denied);
        }
        Ok(coglet_hub::kernel::promotion::TicketRules {
            required: vec![coglet_hub::kernel::promotion::GateRequirement {
                kind: coglet_hub::kernel::promotion::GateKind::HeadlessGame,
                suite: "game-v1".into(),
                max_age_ms: 50,
            }],
            human_approval: true,
        })
    }
}
#[tokio::test]
async fn ticket_only_human_approval_rejects_missing_reference_without_proposal_or_outbox() {
    let dir = tempfile::tempdir().unwrap();
    let (k, _, target) = setup(dir.path()).await;
    assert_eq!(policy(&target, "a")["human_approval"], false);
    let mut c = ticket_caller();
    let mut v = propose(&target, "1");
    let mut game = v["gates"][0].clone();
    game["kind"] = json!("headless_game");
    game["suite"] = json!("game-v1");
    v["gates"].as_array_mut().unwrap().push(game);
    assert!(v.get("approval_ref").is_none());
    let authority = Arc::new(ArtifactAuthority {
        compatible: true,
        approved_id: "2".repeat(32),
    });
    let before = k.audit().await.unwrap();
    let rejected = k
        .promotion_request(c.clone(), wire::encode(&v).unwrap(), authority.clone())
        .await
        .unwrap();
    assert_eq!(
        wire::decode(&rejected).unwrap()["error"]["code"],
        "permission_denied"
    );
    let audit = k.audit().await.unwrap();
    assert_eq!(audit.len(), before.len() + 1);
    assert_eq!(audit.last().unwrap()["phase"], "rejected");
    assert_eq!(audit.last().unwrap()["reason"], "permission_denied");
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    for table in ["promotion_proposals", "promotion_state", "promotion_outbox"] {
        assert_eq!(
            db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0,
            "missing ticket approval must not change {table}"
        );
    }

    // A fresh request with authorized approval admits the same ticket and gates.
    v["correlation_id"] = json!("2".repeat(32));
    v["approval_ref"] = json!("artifact:approval");
    let admitted = k
        .promotion_request(c, wire::encode(&v).unwrap(), authority)
        .await
        .unwrap();
    assert_eq!(
        wire::decode(&admitted).unwrap()["result"]["state"],
        "proposed"
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM promotion_proposals", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn ticket_union_approval_request_binding_and_compatibility_are_independent() {
    let dir = tempfile::tempdir().unwrap();
    let (k, _, target) = setup(dir.path()).await;
    let mut c = ticket_caller();
    let mut v = propose(&target, "1");
    v["approval_ref"] = json!("artifact:approval");
    let mut game = v["gates"][0].clone();
    game["kind"] = json!("headless_game");
    game["suite"] = json!("game-v1");
    v["gates"].as_array_mut().unwrap().push(game);
    let run = |v: Value, c: PromotionCaller, compatible: bool| {
        let k = k.clone();
        async move {
            wire::decode(
                &k.promotion_request(
                    c,
                    wire::encode(&v).unwrap(),
                    Arc::new(ArtifactAuthority {
                        compatible,
                        approved_id: "3".repeat(32),
                    }),
                )
                .await
                .unwrap(),
            )
            .unwrap()
        }
    };
    assert_eq!(
        run(v.clone(), c.clone(), true).await["error"]["code"],
        "permission_denied"
    );
    v["correlation_id"] = json!("2".repeat(32));
    assert_eq!(
        run(v.clone(), c.clone(), false).await["error"]["code"],
        "permission_denied"
    );
    v["correlation_id"] = json!("3".repeat(32));
    assert_eq!(run(v, c, true).await["result"]["state"], "proposed");
}
#[tokio::test]
async fn admitted_audit_links_verified_build_gate_and_ticket_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let (k, _, target) = setup(dir.path()).await;
    request(&k, caller(), &propose(&target, "1")).await;
    let audit = k.audit().await.unwrap();
    let record = audit.last().unwrap();
    assert_eq!(record["policy_revision"], "a".repeat(32));
    assert_eq!(
        record["evidence_refs"],
        json!(["artifact:build", "artifact:replay"])
    );
    assert_eq!(record["proposal_id"].as_str().unwrap().len(), 32);
}
