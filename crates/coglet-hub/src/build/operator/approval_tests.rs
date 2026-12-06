//! Component-only private authority fixture for the pre-attachment signer race.
//! Does not claim compilation, native evaluation, admission or human UI proof.
use super::*;

#[test]
fn already_qualified_signer_observes_later_approval_deadline_at_equality() {
    let root = tempfile::tempdir().unwrap();
    let mut store = Store::open(root.path().join("kernel.db")).unwrap();
    let epoch = Arc::new(AuthorityEpoch::open(&mut store, "optimizer").unwrap());
    let sample = Arc::new(AtomicU64::new(100));
    let clock = Arc::new(ObservationClock {
        source: {
            let sample = sample.clone();
            Arc::new(move || Ok(sample.load(Ordering::SeqCst)))
        },
        high: AtomicU64::new(0),
        uncertain: AtomicBool::new(false),
    });
    let human = SigningKey::from_bytes(&[69; 32]);
    let scope = BuildScope {
        coglet: "coglet:unit".into(),
        repo: "repo:unit".into(),
        candidate: "22".repeat(32),
        base: Some("11".repeat(32)),
        policy_revision: "aa".repeat(16),
        wasm_sha256: "33".repeat(32),
        manifest_sha256: "44".repeat(32),
        r3_evidence_sha256: "55".repeat(32),
    };
    let authority = OperatorAuthority {
        manifest_admission: None,
        pin: OperatorPin {
            uid: 0,
            actor: "hub:unit".into(),
            state_preservation: Some(crate::build::operator::PrivateStateReview {
                scope: scope.clone(),
                evidence_ref: "fixture:asserted-state-review-not-production-proof".into(),
                decision:
                    crate::build::operator::PrivateStateDecision::PreserveSurvivingStateWithoutUndo,
            }),
            scope: scope.clone(),
            replay: ReplayPin {
                suite: "unit".into(),
                corpus_sha256: "66".repeat(32),
                prediction_sha256: "77".repeat(32),
            },
            ticket: None,
            epoch: 1,
            expires_at_ms: 1000,
        },
        build: QualifiedBuild {
            scope: scope.clone(),
            files: BTreeMap::new(),
            wasm: vec![],
        },
        report: GateReport {
            kind: GateKind::JournalReplay,
            suite: "unit".into(),
            candidate: scope.candidate.clone(),
            base: scope.base.clone(),
            policy_revision: scope.policy_revision.clone(),
            checked_at_ms: 100,
            status: "passed".into(),
            evidence_ref: "unit:fixture".into(),
        },
        replay_report: None,
        ticket: None,
        epoch,
        clock,
        approval_pin: Some(HumanApprovalPin::new(human.verifying_key(), 400).unwrap()),
        approval: None,
        approval_challenge: "unit:original-live-authority".into(),
        approval_deadline: Arc::new(AtomicU64::new(u64::MAX)),
    };
    // Use the EXACT production qualification constructor, before attachment.
    let before = authority.installed_qualification().unwrap();
    assert_eq!(before.expires_at_ms, 1000);
    assert!(Arc::ptr_eq(
        &before.approval_deadline,
        &authority.approval_deadline
    ));
    before
        .check(scope.base.as_deref().unwrap(), &scope.candidate)
        .unwrap();
    let approval = HumanApproval {
        actor: authority.pin.actor.clone(),
        ticket: None,
        scope: scope.clone(),
        proposal_request_id: "ab".repeat(16),
        approval_ref: "approval:unit".into(),
        evidence_ref: authority.report.evidence_ref.clone(),
        authority_id: "optimizer".into(),
        authority_instance: authority.human_approval_challenge().into(),
        epoch: 1,
        issued_at_ms: 100,
        expires_at_ms: 500,
    };
    let authority = authority
        .with_human_approval(&sign_human_approval(&human, approval).unwrap())
        .unwrap();
    sample.store(499, Ordering::SeqCst);
    before
        .check(scope.base.as_deref().unwrap(), &scope.candidate)
        .unwrap();
    let after = authority.installed_qualification().unwrap();
    sample.store(500, Ordering::SeqCst);
    assert!(
        before
            .check(scope.base.as_deref().unwrap(), &scope.candidate)
            .is_err(),
        "pre-attachment signer must not retain longer permission"
    );
    assert!(
        after
            .check(scope.base.as_deref().unwrap(), &scope.candidate)
            .is_err()
    );
    assert!(authority.now_ms().is_err());
}
