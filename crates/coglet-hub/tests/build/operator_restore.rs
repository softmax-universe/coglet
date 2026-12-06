// Component controls only; this does not claim a native retained restore receipt.
fn restore_owner(
    pin: &coglet_hub::build::operator::RetainedRestorePin,
    epoch: Arc<AuthorityEpoch>,
    clock: Arc<dyn Fn() -> coglet_hub::Result<u64> + Send + Sync>,
) -> Operator {
    let mut failed_scope = pin.scope.clone();
    failed_scope.candidate = pin.scope.base.clone().unwrap();
    failed_scope.base = Some(pin.scope.candidate.clone());
    Operator::new(
        OperatorPin {
            uid: pin.uid,
            actor: pin.actor.clone(),
            state_preservation: None, // This owner does not qualify a promotion.
            scope: failed_scope,
            // Restore permission is not native evaluation; no gate is run or asserted.
            replay: coglet_hub::build::operator::ReplayPin {
                suite: "unused-in-restore".into(),
                corpus_sha256: String::new(),
                prediction_sha256: String::new(),
            },
            ticket: pin.ticket.clone(),
            epoch: pin.epoch,
            expires_at_ms: pin.expires_at_ms,
        },
        ed25519_dalek::SigningKey::from_bytes(&[67; 32]).verifying_key(),
        epoch,
        clock,
    )
    .unwrap()
}
#[tokio::test]
async fn retained_restore_authority_authenticates_exact_rebuild_and_only_rollback() {
    use coglet_hub::build::operator::RetainedRestorePin;
    let root = tempfile::tempdir().unwrap();
    let mut store = Store::open(root.path().join("kernel.db")).unwrap();
    let f = r3_fixture(&float_wat(), false);
    let candidate = f.builder.compile(&f.request).unwrap();
    // Stable code is rebuilt against the failed CURRENT base, not historical base.
    let rebuild = || {
        candidate
            .optimizer_build("repo:game", Some("22".repeat(32)), &"aa".repeat(16))
            .unwrap()
    };
    let q = rebuild();
    let scope = q.scope().clone();
    let files = q.files().clone();
    let epoch = Arc::new(AuthorityEpoch::open(&mut store, "optimizer").unwrap());
    let clock = Arc::new(AtomicU64::new(100));
    let pin = RetainedRestorePin {
        uid: unsafe { libc::geteuid() },
        actor: format!("hub:{}", iroh::SecretKey::from_bytes(&[8; 32]).public()),
        state_preservation: Some(coglet_hub::build::operator::PrivateStateReview {
            scope: scope.clone(),
            evidence_ref: "fixture:asserted-state-review-not-production-proof".into(),
            decision: coglet_hub::build::operator::PrivateStateDecision::PreserveSurvivingStateWithoutUndo,
        }),
        scope: scope.clone(),
        ticket: None,
        epoch: 1,
        expires_at_ms: 1000,
    };
    let (peer, _remote) = tokio::net::UnixStream::pair().unwrap();
    let owner = restore_owner(&pin, epoch.clone(), {
        let clock = clock.clone();
        Arc::new(move || Ok(clock.load(Ordering::SeqCst)))
    });
    let foreign = Store::open(root.path().join("foreign.db")).unwrap();
    assert!(
        owner
            .retained_restore_authority(&foreign, &peer, pin.clone(), rebuild(),)
            .is_err()
    );
    let authenticate =
        |pin: RetainedRestorePin| owner.retained_restore_authority(&store, &peer, pin, rebuild());
    // Genuine compiled rebuild identity is insufficient: reverse-state review
    // must be separately provisioned and affirmative, not borrowed from promotion.
    let mut wrong = pin.clone();
    wrong.state_preservation = None;
    assert!(authenticate(wrong).is_err());
    for decision in [
        coglet_hub::build::operator::PrivateStateDecision::RequiresDataUndo,
        coglet_hub::build::operator::PrivateStateDecision::Uncertain,
    ] {
        let mut wrong = pin.clone();
        wrong.state_preservation.as_mut().unwrap().decision = decision;
        assert!(authenticate(wrong).is_err());
    }
    let mut wrong = pin.clone();
    let review = wrong.state_preservation.as_mut().unwrap();
    // A positive forward decision has the inverse source/destination and is NOT
    // permission for Kernel's eventual retained restore.
    review.scope.base = Some(pin.scope.candidate.clone());
    review.scope.candidate = pin.scope.base.clone().unwrap();
    assert!(authenticate(wrong).is_err());
    let mut wrong = pin.clone();
    wrong.uid = wrong.uid.wrapping_add(1);
    assert!(authenticate(wrong).is_err());
    let mut wrong = pin.clone();
    wrong.scope.base = Some("33".repeat(32));
    assert!(authenticate(wrong).is_err());
    let mut wrong = pin.clone();
    wrong.epoch = 2;
    assert!(authenticate(wrong).is_err());
    let mut wrong = pin.clone();
    wrong.expires_at_ms = 100;
    assert!(authenticate(wrong).is_err());
    let mut wrong = pin.clone();
    wrong.expires_at_ms = 1001;
    assert!(authenticate(wrong).is_err());
    let authority = authenticate(pin.clone()).unwrap();
    let caller = PromotionCaller {
        actor: pin.actor.clone(),
        ticket: None,
    };
    assert!(
        authority
            .authorize(&caller, &scope.coglet, "rollback")
            .is_ok()
    );
    for operation in ["propose", "promote", "approve", "register", "stop"] {
        assert!(
            authority
                .authorize(&caller, &scope.coglet, operation)
                .is_err()
        );
    }
    let mut wrong_caller = caller.clone();
    wrong_caller.actor = scope.coglet.clone();
    assert!(
        authority
            .authorize(&wrong_caller, &scope.coglet, "rollback")
            .is_err()
    );
    wrong_caller = caller.clone();
    wrong_caller.ticket = Some(TicketLink {
        ticket_id: "foreign".into(),
        revision: 1,
        evidence_ref: "foreign".into(),
    });
    assert!(
        authority
            .authorize(&wrong_caller, &scope.coglet, "rollback")
            .is_err()
    );
    assert!(authority.authorize(&caller, "foreign", "rollback").is_err());
    let b = binding(&scope);
    let built = authority.built_candidate(&b).unwrap();
    authority.compatibility(&b, &built).unwrap();
    authority.executable_policy(&b, &built, &files).unwrap();
    let mut forged = built.clone();
    forged.signature_ref = "forged".into();
    assert!(authority.compatibility(&b, &forged).is_err());
    for path in files.keys() {
        let mut changed = files.clone();
        changed.remove(path);
        assert!(authority.executable_policy(&b, &built, &changed).is_err());
        changed.insert(path.clone(), "00".into());
        assert!(authority.executable_policy(&b, &built, &changed).is_err());
    }
    let mut changed_files = files.clone();
    changed_files.insert("extra".into(), "00".into());
    assert!(
        authority
            .executable_policy(&b, &built, &changed_files)
            .is_err()
    );
    for field in 0..6 {
        let mut wrong = b.clone();
        match field {
            0 => wrong.base = Some("11".repeat(32)),
            1 => wrong.candidate = "44".repeat(32),
            2 => wrong.policy_revision = "bb".repeat(16),
            3 => wrong.repo = "repo:foreign".into(),
            4 => wrong.coglet = "foreign".into(),
            _ => wrong.wasm_sha256 = "55".repeat(32),
        }
        assert!(authority.compatibility(&wrong, &built).is_err());
    }
    let mut omitted = b.clone();
    omitted.wasm_sha256.clear();
    assert_eq!(authority.built_candidate(&omitted).unwrap(), built);
    assert!(authority.compatibility(&omitted, &built).is_err());
    assert!(
        authority
            .approval(&caller, &b, "request", "approval")
            .is_err()
    );
    let report = coglet_hub::kernel::promotion::GateReport {
        kind: coglet_hub::kernel::promotion::GateKind::JournalReplay,
        suite: "not-a-gate".into(),
        candidate: scope.candidate.clone(),
        base: scope.base.clone(),
        policy_revision: scope.policy_revision.clone(),
        checked_at_ms: 100,
        status: "passed".into(),
        evidence_ref: "forged".into(),
    };
    assert!(authority.verify(&report, &b).is_err());
    // Independent Store epoch revocation is observed by all later callbacks.
    let kernel = coglet_hub::Kernel::open(
        root.path(),
        iroh::SecretKey::from_bytes(&[8; 32]).public(),
        Arc::new(|| Some(100)),
    )
    .unwrap();
    kernel.revoke_optimizer_authority(epoch).await.unwrap();
    assert!(authority.built_candidate(&b).is_err());
    assert!(
        authority
            .authorize(&caller, &scope.coglet, "rollback")
            .is_err()
    );
}

#[tokio::test]
async fn retained_restore_authority_expiry_and_clock_regression_are_fail_closed() {
    use coglet_hub::build::operator::RetainedRestorePin;
    let root = tempfile::tempdir().unwrap();
    let mut store = Store::open(root.path().join("kernel.db")).unwrap();
    let f = r3_fixture(&float_wat(), false);
    let candidate = f.builder.compile(&f.request).unwrap();
    let epoch = Arc::new(AuthorityEpoch::open(&mut store, "optimizer").unwrap());
    let (peer, _remote) = tokio::net::UnixStream::pair().unwrap();
    let rebuild = || {
        candidate
            .optimizer_build("repo:game", Some("22".repeat(32)), &"aa".repeat(16))
            .unwrap()
    };
    for failure in ["expiry", "regression", "source-error"] {
        let q = rebuild();
        let scope = q.scope().clone();
        let pin = RetainedRestorePin {
            uid: unsafe { libc::geteuid() },
            actor: format!("hub:{}", iroh::SecretKey::from_bytes(&[8; 32]).public()),
            state_preservation: Some(coglet_hub::build::operator::PrivateStateReview {
                scope: scope.clone(),
                evidence_ref: "fixture:asserted-state-review-not-production-proof".into(),
                decision: coglet_hub::build::operator::PrivateStateDecision::PreserveSurvivingStateWithoutUndo,
            }),
            scope: scope.clone(),
            ticket: None,
            epoch: 1,
            expires_at_ms: 1000,
        };
        let clock = Arc::new(AtomicU64::new(100));
        let owner = restore_owner(&pin, epoch.clone(), {
            let clock = clock.clone();
            Arc::new(move || match clock.load(Ordering::SeqCst) {
                0 => Err(coglet_hub::Error::Denied),
                value => Ok(value),
            })
        });
        let authority = owner
            .retained_restore_authority(&store, &peer, pin.clone(), q)
            .unwrap();
        assert_eq!(authority.now_ms().unwrap(), 100);
        clock.store(
            match failure {
                "expiry" => 1000,
                "regression" => 99,
                _ => 0,
            },
            Ordering::SeqCst,
        );
        assert!(authority.built_candidate(&binding(&scope)).is_err());
        clock.store(101, Ordering::SeqCst);
        assert!(authority.built_candidate(&binding(&scope)).is_err());
        assert!(
            owner
                .retained_restore_authority(&store, &peer, pin, rebuild())
                .is_err(),
            "reauthentication cannot clear {failure}"
        );
    }
}

#[tokio::test]
async fn retained_restore_now_returns_the_checked_observation_not_a_second_read() {
    use coglet_hub::build::operator::RetainedRestorePin;
    let root = tempfile::tempdir().unwrap();
    let mut store = Store::open(root.path().join("kernel.db")).unwrap();
    let f = r3_fixture(&float_wat(), false);
    let candidate = f.builder.compile(&f.request).unwrap();
    let q = candidate
        .optimizer_build("repo:game", Some("22".repeat(32)), &"aa".repeat(16))
        .unwrap();
    let pin = RetainedRestorePin {
        uid: unsafe { libc::geteuid() },
        actor: format!("hub:{}", iroh::SecretKey::from_bytes(&[8; 32]).public()),
        state_preservation: Some(coglet_hub::build::operator::PrivateStateReview {
            scope: q.scope().clone(),
            evidence_ref: "fixture:asserted-state-review-not-production-proof".into(),
            decision: coglet_hub::build::operator::PrivateStateDecision::PreserveSurvivingStateWithoutUndo,
        }),
        scope: q.scope().clone(),
        ticket: None,
        epoch: 1,
        expires_at_ms: 1000,
    };
    let epoch = Arc::new(AuthorityEpoch::open(&mut store, "optimizer").unwrap());
    let clock = Arc::new(AtomicU64::new(100));
    let owner = restore_owner(&pin, epoch, {
        let clock = clock.clone();
        Arc::new(move || Ok(clock.fetch_add(1, Ordering::SeqCst)))
    });
    let (peer, _remote) = tokio::net::UnixStream::pair().unwrap();
    let authority = owner
        .retained_restore_authority(&store, &peer, pin, q)
        .unwrap();
    clock.store(999, Ordering::SeqCst);
    assert_eq!(authority.now_ms().unwrap(), 999);
    assert_eq!(clock.load(Ordering::SeqCst), 1000);
    assert!(authority.now_ms().is_err());
}

#[tokio::test]
async fn native_operator_now_returns_the_checked_observation_not_a_second_read() {
    let root = tempfile::tempdir().unwrap();
    let mut store = Store::open(root.path().join("kernel.db")).unwrap();
    let f = r3_fixture(&float_wat(), false);
    let (candidate, episode) = setup(&f);
    let q = candidate
        .optimizer_build("repo:game", Some("11".repeat(32)), &"aa".repeat(16))
        .unwrap();
    let pin = pins(q.scope().clone(), &suite(&episode));
    let epoch = Arc::new(AuthorityEpoch::open(&mut store, "optimizer").unwrap());
    let clock = Arc::new(AtomicU64::new(100));
    let advance = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let owner = Operator::new(
        pin,
        ed25519_dalek::SigningKey::from_bytes(&[67; 32]).verifying_key(),
        epoch,
        {
            let clock = clock.clone();
            let advance = advance.clone();
            Arc::new(move || {
                Ok(if advance.load(Ordering::SeqCst) {
                    clock.fetch_add(1, Ordering::SeqCst)
                } else {
                    clock.load(Ordering::SeqCst)
                })
            })
        },
    )
    .unwrap();
    let (peer, _remote) = tokio::net::UnixStream::pair().unwrap();
    let authority = owner
        .evaluate(&mut store, &peer, q, suite(&episode), None)
        .unwrap();
    clock.store(999, Ordering::SeqCst);
    advance.store(true, Ordering::SeqCst);
    assert_eq!(authority.now_ms().unwrap(), 999);
    assert_eq!(clock.load(Ordering::SeqCst), 1000);
    assert!(authority.now_ms().is_err());
}
