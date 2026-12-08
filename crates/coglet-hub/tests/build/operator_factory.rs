// DEV CI fixture + real native replay; NOT protected-world acceptance.
#[tokio::test]
async fn native_operator_pending_factory_preserves_exact_reports_clocks_and_burn() {
    for case in [
        "valid",
        "wrong-key",
        "status",
        "ticket",
        "revision",
        "evidence",
        "scope",
        "epoch",
        "digest",
        "signed-forged-report",
        "signed-foreign-report",
        "expired",
        "regressed",
        "revoked",
        "reopen",
    ] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("kernel.db");
        let mut store = Store::open(&path).unwrap();
        let f = r3_fixture(&float_wat(), false);
        let (candidate, episode) = setup(&f);
        let build = || {
            candidate
                .optimizer_build("repo:game", Some("11".repeat(32)), &"aa".repeat(16))
                .unwrap()
        };
        let scope = build().scope().clone();
        let link = TicketLink {
            ticket_id: "factory:1".into(),
            revision: 2,
            evidence_ref: "factory:result".into(),
        };
        let mut pin = pins(scope.clone(), &suite(&episode));
        pin.ticket = Some(link.clone());
        let key = ed25519_dalek::SigningKey::from_bytes(&[67; 32]);
        let epoch = Arc::new(AuthorityEpoch::open(&mut store, "optimizer").unwrap());
        let clock = Arc::new(AtomicU64::new(100));
        let human = ed25519_dalek::SigningKey::from_bytes(&[69; 32]);
        let operator = Operator::new(pin.clone(), key.verifying_key(), epoch.clone(), {
            let clock = clock.clone();
            Arc::new(move || Ok(clock.load(Ordering::SeqCst)))
        })
        .unwrap()
        .with_approval_issuer(coglet_hub::build::operator::ApprovalPin {
            issuer: human.verifying_key(),
        })
        .unwrap();
        let (peer, _remote) = tokio::net::UnixStream::pair().unwrap();
        let pending = operator
            .evaluate_pending_factory(&mut store, &peer, build(), suite(&episode))
            .unwrap();
        let original_reports = serde_json::to_value(pending.reports().collect::<Vec<_>>()).unwrap();
        let mut proposal = json!({"version":"0.1","op":"propose","correlation_id":"c2".repeat(16),
            "coglet":scope.coglet,"candidate":scope.candidate,"base":scope.base,"expected_generation":1,
            "policy_revision":scope.policy_revision,"gates":original_reports,"approval_ref":"human:factory"});
        let before: Vec<u8> = rusqlite::Connection::open(&path)
            .unwrap()
            .query_row(
                "SELECT report FROM optimizer_native_evaluations_v1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        if case == "signed-forged-report" {
            proposal["gates"][0]["checked_at_ms"] = json!(101);
        }
        if case == "signed-foreign-report" {
            proposal["gates"][0]["evidence_ref"] = json!("optimizer-native:foreign");
        }
        let mut result = FactoryResult {
            ticket: link.clone(),
            scope: scope.clone(),
            proposal_sha256: hash(&coglet_proto::wire::encode(&proposal).unwrap()),
            epoch: 1,
            status: "done".into(),
            required: serde_json::from_value(
                json!([{ "kind":"journal_replay", "suite":"native-replay-v1", "max_age_ms":100 }]),
            )
            .unwrap(),
            human_approval: true,
        };
        match case {
            "status" => result.status = "failed".into(),
            "ticket" => result.ticket.ticket_id = "factory:other".into(),
            "revision" => result.ticket.revision += 1,
            "evidence" => result.ticket.evidence_ref = "factory:other".into(),
            "scope" => result.scope.manifest_sha256 = "00".repeat(32),
            "epoch" => result.epoch += 1,
            "digest" => result.proposal_sha256 = "00".repeat(32),
            "expired" => clock.store(1000, Ordering::SeqCst),
            // The same source was observed at100; it cannot be replaced/reset.
            "regressed" => clock.store(99, Ordering::SeqCst),
            "revoked" => {
                let kernel = coglet_hub::Kernel::open(
                    root.path(),
                    iroh::SecretKey::from_bytes(&[8; 32]).public(),
                    Arc::new(|| Some(100)),
                )
                .unwrap();
                kernel
                    .revoke_optimizer_authority(epoch.clone())
                    .await
                    .unwrap();
            }
            "reopen" => {
                drop(store);
                store = Store::open(&path).unwrap();
            }
            _ => {}
        }
        let signer = if case == "wrong-key" {
            ed25519_dalek::SigningKey::from_bytes(&[68; 32])
        } else {
            key
        };
        let raw = sign_factory_result(&signer, result).unwrap();
        let attached = pending.with_factory_result(&proposal, &raw);
        if matches!(case, "valid" | "reopen") {
            let authority = attached.unwrap();
            assert_eq!(
                serde_json::to_value(authority.reports().collect::<Vec<_>>()).unwrap(),
                original_reports
            );
            let caller = PromotionCaller {
                actor: pin.actor,
                ticket: Some(link.clone()),
            };
            let b = binding(&scope);
            let built = authority.built_candidate(&b).unwrap();
            let rules = authority
                .ticket(&caller, &b, &link, &proposal, &built)
                .unwrap();
            assert!(rules.human_approval);
            assert_eq!(rules.required.len(), 1);
            // Factory completion narrows policy but can never fabricate consent.
            assert!(authority.approval_proposal(&caller, &b, &proposal).is_err());
            let challenge = authority.approval_challenge(&proposal, 900).unwrap();
            assert!(
                authority
                    .attach_approval(
                        &mut store,
                        &proposal,
                        &coglet_hub::build::operator::sign_approval(&signer, challenge.clone())
                            .unwrap()
                    )
                    .is_err()
            );
            authority
                .attach_approval(
                    &mut store,
                    &proposal,
                    &coglet_hub::build::operator::sign_approval(&human, challenge).unwrap(),
                )
                .unwrap();
            authority.approval_proposal(&caller, &b, &proposal).unwrap();
            for field in [
                "correlation_id",
                "expected_generation",
                "approval_ref",
                "gates",
            ] {
                let mut changed = proposal.clone();
                changed[field] = match field {
                    "correlation_id" => json!("c3".repeat(16)),
                    "expected_generation" => json!(2),
                    "approval_ref" => json!("approval:other"),
                    _ => json!([]),
                };
                assert!(
                    authority
                        .ticket(&caller, &b, &link, &changed, &built)
                        .is_err(),
                    "{field}"
                );
            }
            // Prove burn while the ORIGINAL clock/epoch remain valid, before
            // expiry can provide an unrelated reason for refusal.
            assert!(
                operator
                    .evaluate_pending_factory(&mut store, &peer, build(), suite(&episode))
                    .is_err()
            );
            clock.store(1000, Ordering::SeqCst);
            assert!(authority.now_ms().is_err());
        } else {
            assert!(attached.is_err(), "{case}");
        }
        assert_eq!(
            rusqlite::Connection::open(&path)
                .unwrap()
                .query_row(
                    "SELECT report FROM optimizer_native_evaluations_v1",
                    [],
                    |r| r.get::<_, Vec<u8>>(0)
                )
                .unwrap(),
            before,
            "{case}"
        );
        assert!(
            operator
                .evaluate_pending_factory(&mut store, &peer, build(), suite(&episode))
                .is_err(),
            "retained attempt stays refused (invalid authority may also deny): {case}"
        );
    }
}
