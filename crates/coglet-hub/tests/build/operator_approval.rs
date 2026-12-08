// Real native evaluation; synthetic CI provisioning is not hosted custody.
#[tokio::test]
async fn native_operator_human_approval_authenticates_original_live_bindings() {
    use coglet_hub::build::operator::{ApprovalPin, sign_approval};
    let root = tempfile::tempdir().unwrap();
    let mut store = Store::open(root.path().join("kernel.db")).unwrap();
    let f = r3_fixture(&float_wat(), false);
    let (candidate, episode) = setup(&f);
    let q = candidate
        .optimizer_build("repo:game", Some("11".repeat(32)), &"aa".repeat(16))
        .unwrap();
    let scope = q.scope().clone();
    let factory = ed25519_dalek::SigningKey::from_bytes(&[67; 32]);
    let human = ed25519_dalek::SigningKey::from_bytes(&[68; 32]);
    let epoch = Arc::new(AuthorityEpoch::open(&mut store, "optimizer").unwrap());
    let clock = Arc::new(AtomicU64::new(100));
    let pin = pins(scope.clone(), &suite(&episode));
    let make = |epoch| {
        Operator::new(pin.clone(), factory.verifying_key(), epoch, {
            let clock = clock.clone();
            Arc::new(move || Ok(clock.load(Ordering::SeqCst)))
        })
        .unwrap()
        .with_approval_issuer(ApprovalPin {
            issuer: human.verifying_key(),
        })
        .unwrap()
    };
    assert!(
        Operator::new(
            pin.clone(),
            factory.verifying_key(),
            epoch.clone(),
            Arc::new(|| Ok(100))
        )
        .unwrap()
        .with_approval_issuer(ApprovalPin {
            issuer: factory.verifying_key()
        })
        .is_err()
    );
    let (peer, _remote) = tokio::net::UnixStream::pair().unwrap();
    let authority = make(epoch)
        .evaluate(&mut store, &peer, q, suite(&episode), None)
        .unwrap();
    let caller = PromotionCaller {
        actor: pin.actor.clone(),
        ticket: None,
    };
    let b = binding(&scope);
    let proposal = json!({"version":"0.1","op":"propose","correlation_id":"ab".repeat(16),
        "coglet":scope.coglet,"candidate":scope.candidate,"base":scope.base,
        "expected_generation":1,"policy_revision":scope.policy_revision,
        "gates":authority.reports().collect::<Vec<_>>(),"approval_ref":"human:one"});
    assert!(authority.approval_proposal(&caller, &b, &proposal).is_err());
    assert!(authority.approval_challenge(&proposal, 1001).is_err());
    assert!(authority.approval_challenge(&proposal, 100).is_err());
    let decision = authority.approval_challenge(&proposal, 200).unwrap();
    assert!(
        authority
            .attach_approval(
                &mut store,
                &proposal,
                &sign_approval(&factory, decision.clone()).unwrap()
            )
            .is_err()
    );
    for field in 0..10 {
        let mut wrong = decision.clone();
        match field {
            0 => wrong.scope.repo.push_str("-wrong"),
            1 => wrong.scope.manifest_sha256 = "00".repeat(32),
            2 => wrong.scope.r3_evidence_sha256 = "00".repeat(32),
            3 => wrong.caller.actor.push_str("-wrong"),
            4 => {
                wrong.caller.ticket = Some(TicketLink {
                    ticket_id: "wrong".into(),
                    revision: 1,
                    evidence_ref: "wrong".into(),
                })
            }
            5 => wrong.evaluation_sha256 = "00".repeat(32),
            6 => wrong.proposal_sha256 = "00".repeat(32),
            7 => wrong.challenge = "00".repeat(32),
            8 => wrong.epoch += 1,
            _ => wrong.scope.policy_revision = "bb".repeat(16),
        }
        assert!(
            authority
                .attach_approval(
                    &mut store,
                    &proposal,
                    &sign_approval(&human, wrong).unwrap()
                )
                .is_err(),
            "field {field}"
        );
    }
    // Equal labels, same issuer, same evidence, distinct live Store/evaluation.
    let mut other = Store::open(root.path().join("other.db")).unwrap();
    let epoch = Arc::new(AuthorityEpoch::open(&mut other, "optimizer").unwrap());
    let q = candidate
        .optimizer_build("repo:game", scope.base.clone(), &scope.policy_revision)
        .unwrap();
    let other_authority = make(epoch)
        .evaluate(&mut other, &peer, q, suite(&episode), None)
        .unwrap();
    let certificate = sign_approval(&human, decision.clone()).unwrap();
    assert!(
        other_authority
            .attach_approval(&mut other, &proposal, &certificate)
            .is_err()
    );
    assert!(
        authority
            .attach_approval(&mut other, &proposal, &certificate)
            .is_err()
    );
    authority
        .attach_approval(&mut store, &proposal, &certificate)
        .unwrap();
    authority.approval_proposal(&caller, &b, &proposal).unwrap();
    assert!(
        authority
            .attach_approval(&mut store, &proposal, &certificate)
            .is_err()
    );
    let mut changed = proposal.clone();
    changed["expected_generation"] = json!(2);
    assert!(authority.approval_proposal(&caller, &b, &changed).is_err());
    let mut changed = proposal.clone();
    changed["gates"][0]["checked_at_ms"] = json!(101);
    assert!(authority.approval_proposal(&caller, &b, &changed).is_err());
    // Failed audited publication must burn the original live object, even
    // though the OnceLock has already published consent to preissued readers.
    let mut other_proposal = proposal.clone();
    other_proposal["gates"] = json!(other_authority.reports().collect::<Vec<_>>());
    let other_decision = other_authority
        .approval_challenge(&other_proposal, 200)
        .unwrap();
    let db = rusqlite::Connection::open(root.path().join("other.db")).unwrap();
    db.execute_batch("CREATE TRIGGER fail_approval_audit BEFORE INSERT ON audit WHEN json_extract(NEW.record,'$.method')='local.optimizer.approval.attach' BEGIN SELECT RAISE(ABORT,'audit fault'); END;").unwrap();
    assert!(
        other_authority
            .attach_approval(
                &mut other,
                &other_proposal,
                &sign_approval(&human, other_decision).unwrap()
            )
            .is_err()
    );
    assert!(
        other_authority
            .approval_proposal(&caller, &b, &other_proposal)
            .is_err()
    );
    assert!(other_authority.now_ms().is_err());
    db.execute_batch("DROP TRIGGER fail_approval_audit")
        .unwrap();
    assert!(
        other_authority
            .approval_challenge(&other_proposal, 200)
            .is_err()
    );
    // Human consent is independent of exact private-state compatibility review.
    let mut unreviewed_store = Store::open(root.path().join("unreviewed.db")).unwrap();
    let mut unreviewed_pin = pin.clone();
    unreviewed_pin.state_preservation = None;
    let unreviewed = Operator::new(
        unreviewed_pin,
        factory.verifying_key(),
        Arc::new(AuthorityEpoch::open(&mut unreviewed_store, "optimizer").unwrap()),
        {
            let clock = clock.clone();
            Arc::new(move || Ok(clock.load(Ordering::SeqCst)))
        },
    )
    .unwrap()
    .with_approval_issuer(ApprovalPin {
        issuer: human.verifying_key(),
    })
    .unwrap()
    .evaluate(
        &mut unreviewed_store,
        &peer,
        candidate
            .optimizer_build("repo:game", scope.base.clone(), &scope.policy_revision)
            .unwrap(),
        suite(&episode),
        None,
    )
    .unwrap();
    let mut unreviewed_proposal = proposal.clone();
    unreviewed_proposal["gates"] = json!(unreviewed.reports().collect::<Vec<_>>());
    let decision = unreviewed
        .approval_challenge(&unreviewed_proposal, 200)
        .unwrap();
    unreviewed
        .attach_approval(
            &mut unreviewed_store,
            &unreviewed_proposal,
            &sign_approval(&human, decision).unwrap(),
        )
        .unwrap();
    unreviewed
        .approval_proposal(&caller, &b, &unreviewed_proposal)
        .unwrap();
    assert!(
        unreviewed
            .compatibility(&b, &unreviewed.built_candidate(&b).unwrap())
            .is_err()
    );
    // Original clock, equality expiry, no reconstruction/refresh.
    clock.store(200, Ordering::SeqCst);
    assert!(authority.approval_proposal(&caller, &b, &proposal).is_err());
    assert!(
        authority
            .authorize(&caller, &scope.coglet, "promote")
            .is_err()
    );
}
