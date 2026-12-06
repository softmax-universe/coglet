// Real R3 rebuild identity, fixture provisioning; NOT native restore acceptance.
#[tokio::test]
async fn retained_restore_permission_is_reverse_exact_rollback_only_and_clock_bound() {
    use coglet_hub::build::operator::{PrivateStateDecision, RetainedRestorePin};
    let root = tempfile::tempdir().unwrap();
    let mut store = Store::open(root.path().join("kernel.db")).unwrap();
    let f = r3_fixture(&float_wat(), false);
    let (candidate, episode) = setup(&f);
    let rebuild = || candidate.optimizer_build("repo:game", Some("22".repeat(32)), &"aa".repeat(16)).unwrap();
    let scope = rebuild().scope().clone();
    let mut forward = pins(scope.clone(), &suite(&episode));
    forward.scope.base = Some(scope.candidate.clone());
    forward.scope.candidate = scope.base.clone().unwrap();
    let pin = RetainedRestorePin {
        uid: forward.uid, actor: forward.actor.clone(), scope: scope.clone(),
        state_preservation: Some(coglet_hub::build::operator::PrivateStateReview {
            scope: scope.clone(), evidence_ref: "review:reverse-stateless-fixture".into(),
            decision: PrivateStateDecision::PreserveSurvivingStateWithoutUndo,
        }), ticket: None, epoch: 1, expires_at_ms: 1000,
    };
    let epoch = Arc::new(AuthorityEpoch::open(&mut store, "optimizer").unwrap());
    let (peer, _remote) = tokio::net::UnixStream::pair().unwrap();
    for failure in ["expiry", "regression", "source-error", "epoch"] {
        let clock = Arc::new(AtomicU64::new(100));
        let owner = Operator::new(forward.clone(), ed25519_dalek::SigningKey::from_bytes(&[67;32]).verifying_key(), epoch.clone(), {
            let clock = clock.clone();
            Arc::new(move || match clock.load(Ordering::SeqCst) { 0 => Err(coglet_hub::Error::Denied), now => Ok(now) })
        }).unwrap();
        let authenticate = |p| owner.retained_restore_authority(&store, &peer, p, rebuild());
        // Same exact-scope/ref controls as forward state review, through the real
        // reverse permission rather than a second synthetic BuildScope fixture.
        for field in 0..8 {
            let mut wrong = pin.clone();
            let s = &mut wrong.state_preservation.as_mut().unwrap().scope;
            match field {
                0 => s.coglet.push('x'), 1 => s.repo.push('x'), 2 => s.base = None,
                3 => s.candidate.push('x'), 4 => s.policy_revision.push('x'),
                5 => s.wasm_sha256.push('x'), 6 => s.manifest_sha256.push('x'),
                _ => s.r3_evidence_sha256.push('x'),
            }
            assert!(authenticate(wrong).is_err(), "review scope {field}");
        }
        for reference in [String::new(), "space invalid".into(), "x".repeat(1025)] {
            let mut wrong = pin.clone();
            wrong.state_preservation.as_mut().unwrap().evidence_ref = reference;
            assert!(authenticate(wrong).is_err());
        }
        let mut not_inverse = forward.clone();
        not_inverse.scope.base = Some("33".repeat(32));
        let other = Operator::new(not_inverse, ed25519_dalek::SigningKey::from_bytes(&[67;32]).verifying_key(), epoch.clone(), Arc::new(||Ok(100))).unwrap();
        assert!(other.retained_restore_authority(&store, &peer, pin.clone(), rebuild()).is_err());
        let foreign = Store::open(root.path().join("foreign.db")).unwrap();
        assert!(owner.retained_restore_authority(&foreign, &peer, pin.clone(), rebuild()).is_err());
        for field in 0..12 {
            let mut wrong = pin.clone();
            match field {
                0 => wrong.state_preservation = None,
                1 => wrong.state_preservation.as_mut().unwrap().decision = PrivateStateDecision::Uncertain,
                2 => wrong.state_preservation.as_mut().unwrap().decision = PrivateStateDecision::RequiresDataUndo,
                3 => wrong.state_preservation.as_mut().unwrap().scope = forward.scope.clone(),
                4 => wrong.uid = wrong.uid.wrapping_add(1),
                5 => wrong.scope.base = Some("33".repeat(32)),
                6 => wrong.actor = scope.coglet.clone(),
                7 => wrong.scope.repo.push('x'),
                8 => wrong.scope.policy_revision = "bb".repeat(16),
                9 => wrong.epoch = 2,
                10 => wrong.expires_at_ms = 100,
                _ => wrong.expires_at_ms = 1001,
            }
            assert!(authenticate(wrong).is_err(), "field {field}");
        }
        let authority = authenticate(pin.clone()).unwrap();
        let caller = PromotionCaller { actor: pin.actor.clone(), ticket: None };
        authority.authorize(&caller, &scope.coglet, "rollback").unwrap();
        for op in ["propose", "promote", "approve", "register", "stop"] {
            assert!(authority.authorize(&caller, &scope.coglet, op).is_err());
        }
        let b = binding(&scope);
        let built = authority.built_candidate(&b).unwrap();
        authority.compatibility(&b, &built).unwrap();
        authority.executable_policy(&b, &built, rebuild().files()).unwrap();
        assert!(authority.installed_manifest(&b).is_err(), "no receiver witness, no new effect");
        let mut wrong = b.clone();
        wrong.base = Some("33".repeat(32));
        assert!(authority.compatibility(&wrong, &built).is_err());
        assert!(authority.approval(&caller, &b, "request", "approval").is_err());
        if failure == "epoch" {
            coglet_hub::Kernel::open(root.path(), iroh::SecretKey::from_bytes(&[8;32]).public(), Arc::new(||Some(100)))
                .unwrap().revoke_optimizer_authority(epoch.clone()).await.unwrap();
        } else {
            clock.store(match failure { "expiry" => 1000, "regression" => 99, _ => 0 }, Ordering::SeqCst);
        }
        assert!(authority.now_ms().is_err(), "{failure}");
        clock.store(101, Ordering::SeqCst);
        assert!(authority.authorize(&caller, &scope.coglet, "rollback").is_err());
        assert!(authenticate(pin.clone()).is_err(), "fresh permission cannot clear {failure}");
    }
}
