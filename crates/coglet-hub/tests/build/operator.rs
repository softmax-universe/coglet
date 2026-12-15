//! Real native evaluation with DEV-ONLY CI metadata. These tests do not claim
//! production cross-architecture CI provenance or complete M3 world acceptance.
use super::*;
use coglet_hub::build::operator::{
    AuthorityEpoch, BuildScope, FactoryResult, NativeReplaySuite, Operator, OperatorPin,
    sign_factory_result,
};
use coglet_hub::gate::rehearsal::Episode;
use coglet_hub::kernel::promotion::{
    GateAuthority, GateBinding, PromotionAuthority, PromotionCaller, TicketLink,
};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

#[path = "../support/operator_native.rs"]
mod native;
use native::{corpus, suite};
include!("operator_negative.rs");
include!("operator_factory.rs");
#[path = "operator_factory_guest.rs"]
mod local_factory;
include!("operator_factory_issuer.rs");
include!("operator_approval.rs");
include!("operator_restore.rs");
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
fn pins(scope: BuildScope, suite: &NativeReplaySuite) -> OperatorPin {
    OperatorPin {
        uid: unsafe { libc::geteuid() },
        actor: format!("hub:{}", iroh::SecretKey::from_bytes(&[8; 32]).public()),
        state_preservation: Some(coglet_hub::build::operator::PrivateStateReview {
            scope: scope.clone(),
            evidence_ref: "review:fixture-stateless".into(),
            decision:
                coglet_hub::build::operator::PrivateStateDecision::PreserveSurvivingStateWithoutUndo,
        }),
        scope,
        replay: suite.pin().unwrap(),
        ticket: None,
        epoch: 1,
        expires_at_ms: 1000,
    }
}
fn setup(f: &Fixture) -> (coglet_hub::build::Candidate, Episode) {
    let candidate = f.builder.compile(&f.request).unwrap();
    let q = candidate
        .optimizer_build("repo:game", Some("11".repeat(32)), &"aa".repeat(16))
        .unwrap();
    let episode = corpus(q.files());
    (candidate, episode)
}
#[tokio::test]
async fn native_operator_authentication_build_and_gate_bindings_fail_closed() {
    let root = tempfile::tempdir().unwrap();
    let mut store = Store::open(root.path().join("kernel.db")).unwrap();

    let f = r3_fixture(&float_wat(), false);
    let (candidate, episode) = setup(&f);
    assert_ne!(candidate.wasm(), wat::parse_str(float_wat()).unwrap());
    let q = candidate
        .optimizer_build("repo:game", Some("11".repeat(32)), &"aa".repeat(16))
        .unwrap();
    let scope = q.scope().clone();
    let epoch = Arc::new(AuthorityEpoch::open(&mut store, "optimizer").unwrap());
    let clock = Arc::new(AtomicU64::new(100));
    let factory = ed25519_dalek::SigningKey::from_bytes(&[67; 32]);
    let pin = pins(scope.clone(), &suite(&episode));
    let operator = Operator::new(pin.clone(), factory.verifying_key(), epoch.clone(), {
        let clock = clock.clone();
        Arc::new(move || Ok(clock.load(Ordering::SeqCst)))
    })
    .unwrap();
    let (peer, _remote) = tokio::net::UnixStream::pair().unwrap();
    // The OS UID, not matching actor labels, authenticates this local session.
    let mut wrong = pin.clone();
    wrong.uid = wrong.uid.wrapping_add(1);
    let wrong = Operator::new(
        wrong,
        factory.verifying_key(),
        epoch.clone(),
        Arc::new(|| Ok(100)),
    )
    .unwrap();
    assert!(
        wrong
            .evaluate(
                &mut store,
                &peer,
                candidate
                    .optimizer_build("repo:game", scope.base.clone(), &scope.policy_revision)
                    .unwrap(),
                suite(&episode),
                None
            )
            .is_err()
    );
    let authority = operator
        .evaluate(&mut store, &peer, q, suite(&episode), None)
        .unwrap();
    // No replay/rearm, including independently reopened authority and renamed suite.
    let replay = candidate
        .optimizer_build("repo:game", scope.base.clone(), &scope.policy_revision)
        .unwrap();
    assert!(
        operator
            .evaluate(&mut store, &peer, replay, suite(&episode), None)
            .is_err()
    );
    let renamed = NativeReplaySuite::new(
        "renamed".into(),
        vec![episode.clone()],
        native::prediction(),
    )
    .unwrap();
    let mut renamed_pin = pin.clone();
    renamed_pin.replay = renamed.pin().unwrap();
    let reopened_epoch = Arc::new(AuthorityEpoch::open(&mut store, "optimizer").unwrap());
    let renamed_operator = Operator::new(
        renamed_pin,
        factory.verifying_key(),
        reopened_epoch,
        Arc::new(|| Ok(100)),
    )
    .unwrap();
    assert!(
        renamed_operator
            .evaluate(
                &mut store,
                &peer,
                candidate
                    .optimizer_build("repo:game", scope.base.clone(), &scope.policy_revision)
                    .unwrap(),
                renamed,
                None
            )
            .is_err()
    );
    assert_eq!(authority.report().status, "passed");
    let caller = PromotionCaller {
        actor: pin.actor.clone(),
        ticket: None,
    };
    assert!(
        authority
            .authorize(&caller, &scope.coglet, "promote")
            .is_ok()
    );
    assert!(
        authority
            .authorize(
                &PromotionCaller {
                    actor: scope.coglet.clone(),
                    ticket: None
                },
                &scope.coglet,
                "promote"
            )
            .is_err()
    );
    assert!(
        authority
            .authorize(&caller, &format!("coglet:{}", "ff".repeat(32)), "promote")
            .is_err()
    );
    assert!(
        authority
            .authorize(&caller, &scope.coglet, "rollback")
            .is_err()
    );
    assert!(
        authority
            .authorize(
                &PromotionCaller {
                    actor: pin.actor,
                    ticket: Some(TicketLink {
                        ticket_id: "fake".into(),
                        revision: 1,
                        evidence_ref: "fake".into()
                    })
                },
                &scope.coglet,
                "promote"
            )
            .is_err()
    );
    let b = binding(&scope);
    let built = authority.built_candidate(&b).unwrap();
    authority.verify(authority.report(), &b).unwrap();
    authority.verify(authority.report(), &b).unwrap(); // repeatable verification, no rerun
    for field in 0..6 {
        let mut bad = binding(&scope);
        match field {
            0 => bad.repo = "repo:other".into(),
            1 => bad.candidate = "cc".repeat(32),
            2 => bad.base = None,
            3 => bad.policy_revision = "bb".repeat(16),
            4 => bad.wasm_sha256 = "dd".repeat(32),
            _ => bad.coglet = "other".into(),
        }
        assert!(authority.verify(authority.report(), &bad).is_err());
    }
    let mut fake = authority.report().clone();
    fake.evidence_ref = "fixture:replay".into();
    assert!(authority.verify(&fake, &b).is_err());
    fake = authority.report().clone();
    fake.kind = coglet_hub::kernel::promotion::GateKind::HeadlessGame;
    assert!(authority.verify(&fake, &b).is_err());
    assert!(
        authority
            .approval(&caller, &b, "request", "approval")
            .is_err()
    );
    assert!(
        authority
            .qualify_installed(f.builder.compile(&f.request).unwrap())
            .is_err(),
        "native evidence and state review do not replace receiver admission"
    );
    let mut signing = Signing::new();
    signing.request.base = scope.base.clone();
    signing.request.generation = 8;
    // Neither an evaluated build nor an opaque snapshot replaces the one-shot reservation.
    assert!(
        candidate
            .sign_reserved_installed_and_retain(
                &mut signing.store,
                &signing.request,
                &signing.provision,
                &signing.hub,
                &signing.authority,
                || Some(100)
            )
            .is_err()
    );
    assert!(authority.compatibility(&b, &built).is_ok());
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
    kernel
        .revoke_optimizer_authority(epoch.clone())
        .await
        .unwrap(); // A -> revoked -> A, new witness
    assert!(
        authority
            .authorize(&caller, &scope.coglet, "promote")
            .is_err()
    );
    assert!(authority.verify(authority.report(), &b).is_err());
    // Integer allowlists are never promoted into qualified build authority.
    let plain = fixture();
    assert!(
        plain
            .builder
            .compile(&plain.request)
            .unwrap()
            .optimizer_build("repo:game", None, &scope.policy_revision)
            .is_err()
    );
}
#[tokio::test]
async fn native_operator_clock_regression_latches_and_deadline_is_not_extended() {
    let root = tempfile::tempdir().unwrap();
    let mut store = Store::open(root.path().join("kernel.db")).unwrap();

    let f = r3_fixture(&float_wat(), false);
    let (candidate, episode) = setup(&f);
    let q = candidate
        .optimizer_build("repo:game", Some("11".repeat(32)), &"aa".repeat(16))
        .unwrap();
    let pin = pins(q.scope().clone(), &suite(&episode));
    let target = pin.scope.coglet.clone();
    let clock = Arc::new(AtomicU64::new(100));
    let c = clock.clone();
    let operator = Operator::new(
        pin.clone(),
        ed25519_dalek::SigningKey::from_bytes(&[67; 32]).verifying_key(),
        Arc::new(AuthorityEpoch::open(&mut store, "optimizer").unwrap()),
        Arc::new(move || Ok(c.load(Ordering::SeqCst))),
    )
    .unwrap();
    let (peer, _remote) = tokio::net::UnixStream::pair().unwrap();
    let authority = operator
        .evaluate(&mut store, &peer, q, suite(&episode), None)
        .unwrap();
    let caller = PromotionCaller {
        actor: pin.actor,
        ticket: None,
    };
    clock.store(99, Ordering::SeqCst);
    assert!(authority.authorize(&caller, &target, "promote").is_err());
    clock.store(101, Ordering::SeqCst);
    assert!(authority.authorize(&caller, &target, "promote").is_err());
    clock.store(1000, Ordering::SeqCst);
    assert!(authority.qualify_installed(candidate).is_err());
}
#[tokio::test]
async fn native_operator_now_returns_only_the_checked_observation() {
    let root = tempfile::tempdir().unwrap();
    let mut store = Store::open(root.path().join("kernel.db")).unwrap();
    let f = r3_fixture(&float_wat(), false);
    let (candidate, episode) = setup(&f);
    let build = candidate
        .optimizer_build("repo:game", Some("11".repeat(32)), &"aa".repeat(16))
        .unwrap();
    let pin = pins(build.scope().clone(), &suite(&episode));
    let clock = Arc::new(AtomicU64::new(100));
    let advance = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let operator = Operator::new(
        pin,
        ed25519_dalek::SigningKey::from_bytes(&[67; 32]).verifying_key(),
        Arc::new(AuthorityEpoch::open(&mut store, "optimizer").unwrap()),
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
    let authority = operator
        .evaluate(&mut store, &peer, build, suite(&episode), None)
        .unwrap();
    clock.store(999, Ordering::SeqCst);
    advance.store(true, Ordering::SeqCst);
    assert_eq!(authority.now_ms().unwrap(), 999);
    assert_eq!(
        clock.load(Ordering::SeqCst),
        1000,
        "one source sample, never unchecked second observation"
    );
    assert!(authority.now_ms().is_err(), "expiry equality refuses");
}

#[tokio::test]
async fn native_operator_factory_signature_and_exact_done_result_are_required() {
    let root = tempfile::tempdir().unwrap();
    let mut store = Store::open(root.path().join("kernel.db")).unwrap();

    let f = r3_fixture(&float_wat(), false);
    let (candidate, episode) = setup(&f);
    let build = || {
        candidate
            .optimizer_build("repo:game", Some("11".repeat(32)), &"aa".repeat(16))
            .unwrap()
    };
    let mut pin = pins(build().scope().clone(), &suite(&episode));
    let link = TicketLink {
        ticket_id: "factory:1".into(),
        revision: 2,
        evidence_ref: "factory:result".into(),
    };
    pin.ticket = Some(link.clone());
    let key = ed25519_dalek::SigningKey::from_bytes(&[67; 32]);
    let operator = Operator::new(
        pin.clone(),
        key.verifying_key(),
        Arc::new(AuthorityEpoch::open(&mut store, "optimizer").unwrap()),
        Arc::new(|| Ok(100)),
    )
    .unwrap();
    let proposal = json!({"immutable":"factory-request"});
    let result = FactoryResult {
        ticket: link.clone(),
        scope: pin.scope.clone(),
        proposal_sha256: hash(&coglet_proto::wire::encode(&proposal).unwrap()),
        epoch: 1,
        status: "done".into(),
        required: vec![],
        human_approval: false,
    };
    let (peer, _remote) = tokio::net::UnixStream::pair().unwrap();
    assert!(
        operator
            .evaluate(&mut store, &peer, build(), suite(&episode), None)
            .is_err()
    );
    let wrong = sign_factory_result(
        &ed25519_dalek::SigningKey::from_bytes(&[68; 32]),
        result.clone(),
    )
    .unwrap();
    assert!(
        operator
            .evaluate(&mut store, &peer, build(), suite(&episode), Some(&wrong))
            .is_err()
    );
    for status in ["failed", "cancelled"] {
        let mut bad = result.clone();
        bad.status = status.into();
        let signed = sign_factory_result(&key, bad).unwrap();
        assert!(
            operator
                .evaluate(&mut store, &peer, build(), suite(&episode), Some(&signed))
                .is_err()
        );
    }
    let raw = sign_factory_result(&key, result).unwrap();
    let authority = operator
        .evaluate(&mut store, &peer, build(), suite(&episode), Some(&raw))
        .unwrap();
    let caller = PromotionCaller {
        actor: pin.actor,
        ticket: Some(link.clone()),
    };
    let b = binding(&pin.scope);
    let built = authority.built_candidate(&b).unwrap();
    authority
        .ticket(&caller, &b, &link, &proposal, &built)
        .unwrap();
    assert!(
        authority
            .ticket(&caller, &b, &link, &json!({"immutable":"changed"}), &built)
            .is_err()
    );
}
