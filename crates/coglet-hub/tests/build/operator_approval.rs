// Real R3/replay authority plus independently signed local human decisions.
// Development issuer keys are explicit; this does not qualify a human UI.
use coglet_hub::build::operator::{HumanApproval, HumanApprovalPin, sign_human_approval};

#[tokio::test]
async fn native_operator_human_approval_binding_expiry_and_revocation() {
    let f = r3_fixture(&float_wat(), false);
    let human = ed25519_dalek::SigningKey::from_bytes(&[69; 32]);
    let factory = ed25519_dalek::SigningKey::from_bytes(&[67; 32]);
    assert!(HumanApprovalPin::new(human.verifying_key(), 0).is_err());
    assert!(HumanApprovalPin::new(human.verifying_key(), 300_001).is_err());
    // Every case owns a separate Store and one native attempt. Never reevaluate
    // a failed/burned candidate in the same custody domain.
    for case in 0..30 {
        let root = tempfile::tempdir().unwrap();
        let mut store = Store::open(root.path().join("kernel.db")).unwrap();
        let (candidate, episode) = setup(&f);
        let build = candidate.optimizer_build("repo:game", Some("11".repeat(32)), &"aa".repeat(16)).unwrap();
        let pin = pins(build.scope().clone(), &suite(&episode));
        let scope = pin.scope.clone();
        let epoch = Arc::new(AuthorityEpoch::open(&mut store, "optimizer").unwrap());
        let clock = Arc::new(AtomicU64::new(100));
        let mut operator = Operator::new(pin.clone(), factory.verifying_key(), epoch.clone(), {
            let clock = clock.clone();
            Arc::new(move || Ok(clock.load(Ordering::SeqCst)))
        }).unwrap();
        if case == 0 {
            let factory_as_human = Operator::new(pin.clone(), factory.verifying_key(), epoch.clone(), Arc::new(|| Ok(100))).unwrap();
            assert!(factory_as_human.with_human_approval_pin(HumanApprovalPin::new(factory.verifying_key(),400).unwrap()).is_err());
        }
        if case != 1 {
            operator = operator.with_human_approval_pin(HumanApprovalPin::new(human.verifying_key(), 400).unwrap()).unwrap();
        }
        let (peer, _remote) = tokio::net::UnixStream::pair().unwrap();
        let authority = operator.evaluate(&mut store, &peer, build, suite(&episode), None).unwrap();
        let caller = PromotionCaller { actor: pin.actor.clone(), ticket: None };
        let b = binding(&scope);
        let request = "ab".repeat(16);
        let reference = "approval:human-decision";
        assert!(authority.approval(&caller, &b, &request, reference).is_err());
        let mut decision = HumanApproval {
            actor: pin.actor, ticket: None, scope, proposal_request_id: request.clone(),
            approval_ref: reference.into(), evidence_ref: authority.report().evidence_ref.clone(),
            authority_id: "optimizer".into(), authority_instance: authority.human_approval_challenge().into(), epoch: 1, issued_at_ms: 100, expires_at_ms: 500,
        };
        match case {
            3 => decision.actor = "hub:wrong".into(),
            4 => decision.ticket = Some(TicketLink {ticket_id:"changed".into(),revision:1,evidence_ref:"other".into()}),
            5 => decision.scope.coglet = "other".into(),
            6 => decision.scope.repo = "repo:other".into(),
            7 => decision.scope.candidate = "22".repeat(32),
            8 => decision.scope.base = None,
            9 => decision.scope.policy_revision = "bb".repeat(16),
            10 => decision.scope.wasm_sha256 = "33".repeat(32),
            11 => decision.scope.manifest_sha256 = "44".repeat(32),
            12 => decision.scope.r3_evidence_sha256 = "55".repeat(32),
            13 => decision.evidence_ref = "other".into(),
            14 => decision.authority_id = "other".into(),
            15 => decision.epoch = 2,
            16 => decision.issued_at_ms = 101,
            17 => decision.issued_at_ms = 99,
            18 => decision.expires_at_ms = 100,
            19 => decision.expires_at_ms = 1001,
            20 => decision.expires_at_ms = 501,
            21 => decision.proposal_request_id = "bad".into(),
            22 => decision.approval_ref.clear(),
            29 => decision.authority_instance = "other-instance".into(),
            23 => { clock.store(99, Ordering::SeqCst); assert!(authority.now_ms().is_err()); clock.store(100, Ordering::SeqCst); },
            _ => (),
        }
        let mut signed = sign_human_approval(if case == 2 { &factory } else { &human }, decision).unwrap();
        if case == 24 { signed = vec![b'x'; 64 * 1024 + 1]; }
        if case == 25 {
            let mut value: serde_json::Value = serde_json::from_slice(&signed).unwrap();
            value["statement"]["unknown"] = json!(true);
            signed = serde_json::to_vec(&value).unwrap();
        }
        let attached = authority.with_human_approval(&signed);
        if (1..=25).contains(&case) || case == 29 {
            assert!(attached.is_err(), "case {case} accepted invalid approval");
            continue;
        }
        let authority = attached.unwrap();
        authority.approval(&caller, &b, &request, reference).unwrap();
        assert!(authority.approval(&caller, &b, &"ac".repeat(16), reference).is_err());
        assert!(authority.approval(&caller, &b, &request, "approval:wrong").is_err());
        assert!(authority.approval(&PromotionCaller {actor:caller.actor.clone(),ticket:Some(TicketLink {ticket_id:"wrong".into(),revision:1,evidence_ref:"wrong".into()})}, &b, &request, reference).is_err());
        if case == 26 {
            clock.store(500, Ordering::SeqCst);
            assert!(authority.now_ms().is_err(), "approval expiry equality narrows ALL authority observations");
            assert!(authority.qualify_installed(candidate).is_err());
        } else if case == 27 {
            let kernel = coglet_hub::Kernel::open(root.path(), iroh::SecretKey::from_bytes(&[8;32]).public(), Arc::new(||Some(100))).unwrap();
            kernel.revoke_optimizer_authority(epoch).await.unwrap();
            assert!(authority.approval(&caller, &b, &request, reference).is_err());
            let reopened = AuthorityEpoch::open(&mut store, "optimizer").unwrap();
            assert_eq!(reopened.current().unwrap(), 2);
            assert!(authority.now_ms().is_err());
        } else if case == 28 {
            assert!(authority.with_human_approval(&signed).is_err(), "immutable one-decision attachment");
        } else {
            assert!(authority.qualify_installed(candidate).is_err(), "human approval cannot replace a receiver admission");
        }
    }
}
