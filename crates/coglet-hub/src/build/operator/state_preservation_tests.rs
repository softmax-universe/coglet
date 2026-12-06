//! Private component fixtures only: not compiled/native acceptance evidence.
use super::*;

fn scope() -> BuildScope {
    BuildScope {
        coglet: "coglet:component".into(),
        repo: "repo:component".into(),
        candidate: "22".repeat(32),
        base: Some("11".repeat(32)),
        policy_revision: "aa".repeat(16),
        wasm_sha256: "33".repeat(32),
        manifest_sha256: "44".repeat(32),
        r3_evidence_sha256: "55".repeat(32),
    }
}
fn review(s: &BuildScope) -> PrivateStateReview {
    PrivateStateReview {
        scope: s.clone(),
        evidence_ref: "component:explicit-review".into(),
        decision: PrivateStateDecision::PreserveSurvivingStateWithoutUndo,
    }
}
fn authority(
    store: &mut Store,
    sample: Arc<AtomicU64>,
    state_preservation: Option<PrivateStateReview>,
) -> OperatorAuthority {
    let s = scope();
    OperatorAuthority {
        manifest_admission: None,
        pin: OperatorPin {
            uid: 0,
            actor: "hub:component".into(),
            scope: s.clone(),
            state_preservation,
            replay: ReplayPin {
                suite: "component".into(),
                corpus_sha256: "66".repeat(32),
                prediction_sha256: "77".repeat(32),
            },
            ticket: None,
            epoch: 1,
            expires_at_ms: 1000,
        },
        build: QualifiedBuild {
            scope: s.clone(),
            files: BTreeMap::new(),
            wasm: vec![],
        },
        report: GateReport {
            kind: GateKind::JournalReplay,
            suite: "component".into(),
            candidate: s.candidate,
            base: s.base,
            policy_revision: s.policy_revision,
            checked_at_ms: 100,
            status: "passed".into(),
            evidence_ref: "component:report-not-native-proof".into(),
        },
        replay_report: None,
        ticket: None,
        epoch: Arc::new(AuthorityEpoch::open(store, "component").unwrap()),
        clock: Arc::new(ObservationClock {
            source: Arc::new(move || Ok(sample.load(Ordering::SeqCst))),
            high: AtomicU64::new(0),
            uncertain: AtomicBool::new(false),
        }),
        approval_pin: None,
        approval: None,
        approval_challenge: "component:unchanged-challenge".into(),
        approval_deadline: Arc::new(AtomicU64::new(u64::MAX)),
    }
}
fn binding(s: &BuildScope) -> GateBinding {
    GateBinding {
        coglet: s.coglet.clone(),
        repo: s.repo.clone(),
        candidate: s.candidate.clone(),
        base: s.base.clone(),
        policy_revision: s.policy_revision.clone(),
        wasm_sha256: s.wasm_sha256.clone(),
    }
}

#[test]
fn explicit_state_review_binds_every_build_field_and_rejects_undo_or_uncertainty() {
    let s = scope();
    let r = review(&s);
    r.check(&s).unwrap();
    for field in 0..8 {
        let mut changed = s.clone();
        match field {
            0 => changed.coglet.push('x'),
            1 => changed.repo.push('x'),
            2 => changed.candidate = "99".repeat(32),
            3 => changed.base = Some("99".repeat(32)),
            4 => changed.policy_revision = "99".repeat(16),
            5 => changed.wasm_sha256 = "99".repeat(32),
            6 => changed.manifest_sha256 = "99".repeat(32),
            _ => changed.r3_evidence_sha256 = "99".repeat(32),
        }
        assert!(r.check(&changed).is_err(), "field {field}");
    }
    for decision in [
        PrivateStateDecision::RequiresDataUndo,
        PrivateStateDecision::Uncertain,
    ] {
        let mut refused = review(&s);
        refused.decision = decision;
        assert!(refused.check(&s).is_err());
    }
    for evidence in [
        "".into(),
        "has whitespace".into(),
        "newline\n".into(),
        "é".into(),
        "a".repeat(1025),
    ] {
        let mut refused = review(&s);
        refused.evidence_ref = evidence;
        assert!(refused.check(&s).is_err());
    }
    let mut boundary = review(&s);
    boundary.evidence_ref = "a".repeat(1024);
    boundary.check(&s).unwrap();
    let mut no_transition = s.clone();
    no_transition.base = Some(s.candidate.clone());
    assert!(review(&no_transition).check(&no_transition).is_err());
    no_transition.base = None;
    assert!(review(&no_transition).check(&no_transition).is_err());
}

#[test]
fn installed_compatibility_and_qualification_need_a_separate_positive_review() {
    let s = scope();
    let b = binding(&s);
    let mut uncertain = review(&s);
    uncertain.decision = PrivateStateDecision::Uncertain;
    let mut undo = review(&s);
    undo.decision = PrivateStateDecision::RequiresDataUndo;
    let mut foreign = review(&s);
    foreign.scope.manifest_sha256 = "99".repeat(32);
    for pin in [None, Some(uncertain), Some(undo), Some(foreign)] {
        let root = tempfile::tempdir().unwrap();
        let mut store = Store::open(root.path().join("kernel.db")).unwrap();
        let a = authority(&mut store, Arc::new(AtomicU64::new(100)), pin);
        let built = a.built_candidate(&b).unwrap();
        // Passing immutable report + exact code still does not grant state safety.
        a.verify(a.report(), &b).unwrap();
        assert!(a.compatibility(&b, &built).is_err());
        assert!(a.executable_policy(&b, &built, &BTreeMap::new()).is_err());
        assert!(a.installed_qualification().is_err());
        assert_eq!(a.approval_challenge, "component:unchanged-challenge");
    }
}

#[test]
fn positive_review_preserves_original_clock_expiry_and_shared_approval_deadline() {
    let root = tempfile::tempdir().unwrap();
    let mut store = Store::open(root.path().join("kernel.db")).unwrap();
    let sample = Arc::new(AtomicU64::new(100));
    let a = authority(&mut store, sample.clone(), Some(review(&scope())));
    let b = binding(&scope());
    let built = a.built_candidate(&b).unwrap();
    a.compatibility(&b, &built).unwrap();
    let q = a.installed_qualification().unwrap();
    assert!(a.installed_manifest(&b).is_err());
    assert!(
        q.check_new_publication(&BTreeMap::new()).is_err(),
        "positive review/report alone cannot sign a NEW installed effect"
    );
    assert!(Arc::ptr_eq(&a.clock, &q.clock));
    assert!(Arc::ptr_eq(&a.epoch, &q.epoch));
    assert!(Arc::ptr_eq(&a.approval_deadline, &q.approval_deadline));
    assert_eq!(q.expires_at_ms, a.pin.expires_at_ms);
    a.approval_deadline.store(300, Ordering::SeqCst);
    sample.store(299, Ordering::SeqCst);
    q.check(scope().base.as_deref().unwrap(), &scope().candidate)
        .unwrap();
    sample.store(300, Ordering::SeqCst);
    assert!(
        q.check(scope().base.as_deref().unwrap(), &scope().candidate)
            .is_err()
    );
    assert!(a.compatibility(&b, &built).is_err());
    // Clock rollback is sticky and cannot be rescued by this positive review.
    sample.store(299, Ordering::SeqCst);
    assert!(a.now_ms().is_err());
    sample.store(301, Ordering::SeqCst);
    assert!(a.now_ms().is_err());
}

// Structural fixture only, not authenticated build or native acceptance proof.
fn structural_files() -> (BTreeMap<String, String>, Vec<u8>) {
    let wasm = b"\0asm\x01\0\0\0".to_vec();
    let record = coglet_types_current::HubBuildRecord {
        version: "2.0".into(),
        source_tree: "11".repeat(32),
        recipe_sha256: "22".repeat(32),
        policy_sha256: "33".repeat(32),
        transform_sha256: "44".repeat(32),
        original_sha256: "55".repeat(32),
        rewritten_sha256: hash(&wasm),
    }
    .to_cbor()
    .unwrap();
    (
        BTreeMap::from([
            ("bin/step.wasm".into(), hex::encode(&wasm)),
            ("build/provenance.cbor".into(), hex::encode(record)),
            ("manifest.json".into(), hex::encode(b"{}")),
        ]),
        wasm,
    )
}

#[test]
fn qualified_build_constructor_rejects_invalid_immutable_structure() {
    let (files, wasm) = structural_files();
    let build = QualifiedBuild::new(scope(), files.clone(), wasm.clone()).unwrap();
    assert_eq!(build.files(), &files);
    for case in 0..6 {
        let mut changed = files.clone();
        match case {
            0 => {
                changed.remove("bin/step.wasm");
            }
            1 => {
                changed.insert("bin/step.wasm".into(), hex::encode(b"not Wasm"));
            }
            // Correct header followed by an invalid module section.
            2 => {
                changed.insert(
                    "bin/step.wasm".into(),
                    hex::encode([&wasm[..], &[1, 1, 255]].concat()),
                );
            }
            3 => {
                changed.insert("build/provenance.cbor".into(), "00".into());
            }
            4 => {
                changed.insert("extra".into(), "AA".into());
            }
            _ => {
                changed.insert("extra".into(), "0".into());
            }
        }
        assert!(
            QualifiedBuild::new(scope(), changed, wasm.clone()).is_err(),
            "case {case}"
        );
    }
    // Independently valid Wasm still needs matching provenance.
    let mut changed = files;
    changed.insert(
        "bin/step.wasm".into(),
        hex::encode([&wasm[..], &[0, 1, 0]].concat()),
    );
    assert!(QualifiedBuild::new(scope(), changed, wasm.clone()).is_err());
    let (mut oversized, _) = structural_files();
    oversized.insert("extra".into(), "00".repeat(64 * 1024 * 1024));
    assert!(QualifiedBuild::new(scope(), oversized, wasm).is_err());
}

#[test]
fn structurally_validated_exact_tree_never_caches_live_authorization() {
    for fault in 0..5 {
        let root = tempfile::tempdir().unwrap();
        let mut store = Store::open(root.path().join("kernel.db")).unwrap();
        let sample = Arc::new(AtomicU64::new(100));
        let mut a = authority(&mut store, sample.clone(), Some(review(&scope())));
        let (files, wasm) = structural_files();
        a.build = QualifiedBuild::new(scope(), files.clone(), wasm).unwrap();
        let b = binding(&scope());
        let built = a.built_candidate(&b).unwrap();
        a.executable_policy(&b, &built, &files).unwrap();
        a.executable_policy(&b, &built, &files).unwrap();
        match fault {
            0 => {
                let tx = store.db.transaction().unwrap();
                a.epoch.revoke_in(&tx).unwrap();
                tx.commit().unwrap();
            }
            1 => {
                a.approval_deadline.store(100, Ordering::SeqCst);
            }
            2 => {
                sample.store(1000, Ordering::SeqCst);
            }
            3 => {
                sample.store(99, Ordering::SeqCst);
            }
            _ => {
                a.pin.state_preservation.as_mut().unwrap().decision =
                    PrivateStateDecision::RequiresDataUndo;
            }
        }
        assert!(
            a.executable_policy(&b, &built, &files).is_err(),
            "fault {fault}"
        );
        if fault == 3 {
            sample.store(101, Ordering::SeqCst);
            assert!(
                a.executable_policy(&b, &built, &files).is_err(),
                "clock fault stays sticky"
            );
        }
    }
}

#[test]
fn executable_policy_still_compares_complete_tree_and_binding_each_time() {
    let root = tempfile::tempdir().unwrap();
    let mut store = Store::open(root.path().join("kernel.db")).unwrap();
    let mut a = authority(
        &mut store,
        Arc::new(AtomicU64::new(100)),
        Some(review(&scope())),
    );
    let (files, wasm) = structural_files();
    a.build = QualifiedBuild::new(scope(), files.clone(), wasm).unwrap();
    let b = binding(&scope());
    let built = a.built_candidate(&b).unwrap();
    for key in [
        "manifest.json",
        "build/provenance.cbor",
        "bin/step.wasm",
        "extra",
    ] {
        let mut changed = files.clone();
        changed.insert(key.into(), "00".into());
        assert!(a.executable_policy(&b, &built, &changed).is_err(), "{key}");
    }
    let mut changed = files.clone();
    changed.insert("extra".into(), "00".into());
    coglet_proto::manage_code::validate_code(&changed, 64 * 1024 * 1024).unwrap();
    assert!(
        a.executable_policy(&b, &built, &changed).is_err(),
        "valid structure is not reviewed-code equality"
    );
    let mut wrong_binding = b.clone();
    wrong_binding.candidate = "99".repeat(32);
    assert!(a.executable_policy(&wrong_binding, &built, &files).is_err());
    let mut wrong_built = built.clone();
    wrong_built.signature_ref.push('x');
    assert!(a.executable_policy(&b, &wrong_built, &files).is_err());
    a.executable_policy(&b, &built, &files).unwrap();
}

#[test]
fn initial_install_is_not_an_installed_state_review_or_qualification() {
    let root = tempfile::tempdir().unwrap();
    let mut store = Store::open(root.path().join("kernel.db")).unwrap();
    let mut a = authority(&mut store, Arc::new(AtomicU64::new(100)), None);
    a.pin.scope.base = None;
    a.build.scope.base = None;
    let b = binding(&a.build.scope);
    a.compatibility(&b, &a.built_candidate(&b).unwrap())
        .unwrap();
    assert!(a.installed_qualification().is_err());
}
