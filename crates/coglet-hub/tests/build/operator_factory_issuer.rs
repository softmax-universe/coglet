// Real compiled Factory + original native replay; protected local issuer only.
// No hosted dispatcher, paid worker, remote wire or physical output claim.
#[tokio::test]
#[cfg_attr(not(feature = "optimizer-operator"), ignore = "explicit native tools and compiled Factory issuer controls")]
async fn committed_factory_issuer_refuses_foreign_unfinished_and_expired_work_before_key_use() {
    use coglet_hub::build::operator::{FactoryCompletionIssuer, FactoryDeployment};
    for case in ["valid", "wrong-key", "owner", "ticket", "code", "manifest", "target", "base",
        "request", "unfinished", "failed", "revoked-source", "candidate", "proposal", "reports",
        "forged-reports", "logical-expired", "authority-expired", "revoked-authority"] {
        eprintln!("Factory issuer control: {case}");
        let root = tempfile::tempdir().unwrap();
        let mut store = Store::open(root.path().join("kernel.db")).unwrap();
        let f = r3_fixture(&float_wat(), false);
        let (candidate, episode) = setup(&f);
        let build = || candidate.optimizer_build("repo:game", Some("11".repeat(32)), &"aa".repeat(16)).unwrap();
        let scope = build().scope().clone();
        let link = TicketLink { ticket_id: "f1".repeat(16), revision: 1, evidence_ref: "factory:result".into() };
        let key = ed25519_dalek::SigningKey::from_bytes(&[67; 32]);
        let epoch = Arc::new(AuthorityEpoch::open(&mut store, "optimizer").unwrap());
        let clock = Arc::new(AtomicU64::new(100));
        let mut pin = pins(scope.clone(), &suite(&episode));
        pin.ticket = Some(link.clone());
        let operator = Operator::new(pin, key.verifying_key(), epoch.clone(), {
            let clock = clock.clone(); Arc::new(move || Ok(clock.load(Ordering::SeqCst)))
        }).unwrap();
        let (peer, _remote) = tokio::net::UnixStream::pair().unwrap();
        let mut guest = local_factory::driver::TicketFactory::new();
        let admitted = json!({"target":scope.coglet,"base":scope.base,"goal":"native toy change","expires_at":1000});
        let mut expected = admitted.clone();
        let (mut manifest, mut code) = guest.deployment();
        let mut source = guest.owner.clone();
        let mut issuer_ticket = link.clone();
        match case {
            "owner" => source = "adapter:foreign".into(),
            "ticket" => issuer_ticket.ticket_id = "f2".repeat(16),
            "code" => { code.insert("/code/foreign.txt".into(), "00".into()); },
            "manifest" => manifest["budgets"]["compute"] = json!(1),
            "target" => expected["target"] = json!(format!("coglet:{}", "00".repeat(32))),
            "base" => expected["base"] = json!("00".repeat(32)),
            "request" => expected["goal"] = json!("foreign goal"),
            _ => {}
        }
        // Provision the issuer BEFORE building/evaluation and guest completion.
        let issuer = FactoryCompletionIssuer::new(
            if case == "wrong-key" { ed25519_dalek::SigningKey::from_bytes(&[68; 32]) } else { key },
            FactoryDeployment { manifest, code, source }, issuer_ticket, &expected,
            serde_json::from_value(json!([{"kind":"journal_replay","suite":"native-replay-v1","max_age_ms":100}])).unwrap(), true,
        ).unwrap();
        assert_eq!(guest.command(&link.ticket_id, json!({"op":"submit","request":admitted}))["state"], "queued");
        guest.command(&link.ticket_id, json!({"op":"building"}));
        guest.command(&link.ticket_id, json!({"op":"trial"}));
        let pending = operator.evaluate_pending_factory(&mut store, &peer, build(), suite(&episode)).unwrap();
        let original = serde_json::to_value(pending.reports().collect::<Vec<_>>()).unwrap();
        let mut proposal = json!({"version":"0.1","op":"propose","correlation_id":"c2".repeat(16),
            "coglet":scope.coglet,"candidate":scope.candidate,"base":scope.base,"expected_generation":1,
            "policy_revision":scope.policy_revision,"gates":original,"approval_ref":"human:factory"});
        if case == "forged-reports" { proposal["gates"][0]["checked_at_ms"] = json!(101); }
        let mut completion = json!({"candidate":scope.candidate,
            "proposal_sha256":hash(&coglet_proto::wire::encode(&proposal).unwrap()),
            "reports_sha256":hash(&coglet_proto::wire::encode(&proposal["gates"]).unwrap())});
        match case {
            "candidate" => completion["candidate"] = json!("00".repeat(32)),
            "proposal" => completion["proposal_sha256"] = json!("00".repeat(32)),
            "reports" => completion["reports_sha256"] = json!("00".repeat(32)),
            _ => {}
        }
        if case == "failed" {
            guest.command(&link.ticket_id, json!({"op":"failed","reason":"native trial failed"}));
        } else if case != "unfinished" {
            guest.command(&link.ticket_id, json!({"op":"done","completion":completion}));
        }
        if case == "logical-expired" {
            guest.advance_to(1000);
            // Historical result remains readable; it cannot renew completion authority.
            guest.command(&link.ticket_id, json!({"op":"result"}));
        }
        if case == "revoked-source" { guest.revoke_source_policy(); }
        if case == "authority-expired" { clock.store(1000, Ordering::SeqCst); }
        if case == "revoked-authority" {
            let kernel = coglet_hub::Kernel::open(root.path(), iroh::SecretKey::from_bytes(&[8; 32]).public(), Arc::new(|| Some(100))).unwrap();
            kernel.revoke_optimizer_authority(epoch).await.unwrap();
        }
        let before = rusqlite::Connection::open(root.path().join("kernel.db")).unwrap()
            .query_row("SELECT report FROM optimizer_native_evaluations_v1", [], |r| r.get::<_, Vec<u8>>(0)).unwrap();
        let result = guest.committed(|runtime, db| issuer.complete(pending, &proposal, runtime, db));
        if case == "valid" {
            let (authority, certificate) = result.unwrap();
            assert_eq!(issuer.signing_invocations(), 1);
            assert!(!certificate.is_empty());
            assert_eq!(serde_json::to_value(authority.reports().collect::<Vec<_>>()).unwrap(), original);
        } else {
            assert!(result.is_err(), "{case}");
            assert_eq!(issuer.signing_invocations(), 0, "{case}: pre-key refusal");
        }
        assert_eq!(rusqlite::Connection::open(root.path().join("kernel.db")).unwrap()
            .query_row("SELECT report FROM optimizer_native_evaluations_v1", [], |r| r.get::<_, Vec<u8>>(0)).unwrap(), before, "{case}");
        assert!(operator.evaluate_pending_factory(&mut store, &peer, build(), suite(&episode)).is_err(), "burn retained: {case}");
    }
}
