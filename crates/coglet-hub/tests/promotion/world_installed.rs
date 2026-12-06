//! Joined fresh-world authority -> receiver-created in-process basis -> native
//! installed R3 activation. Still not six-gate freeze / restart / restore proof.
use super::*;
use coglet_hub::{
    Store,
    build::operator::{AuthorityEpoch, Operator, OperatorPin},
    build::{Candidate, SignRequest},
    kernel::promotion::{
        BoundaryIntent, GateBinding, PromotionBoundary, PromotionCaller,
        local_applied::{AppliedBinding, AppliedClient},
    },
};
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};
#[path = "world_epoch_controls.rs"]
mod epoch_controls;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "compiled native world; original live OS session; supervisor Optimizer authority epoch revocation"]
async fn native_world_supervisor_authority_epoch_refuses_original_reports() {
    tokio::time::timeout(
        Duration::from_secs(180),
        super::exercise_mode(
            None,
            false,
            false,
            Some("gridbot-supervisor-authority-epoch"),
        ),
    )
    .await
    .expect("bounded original-authority supervisor epoch control");
}

#[path = "../support/world_native.rs"]
pub(super) mod native;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "explicit authentic CI + compiled native world/installed activation"]
async fn native_world_signed_human_approval_and_revocation() {
    tokio::time::timeout(Duration::from_secs(540), async {
        for mode in [
            "gridbot-human-approved",
            "gridbot-approval-revoked-before-promote",
            "gridbot-approval-revoked-before-dispatch",
        ] {
            super::exercise_mode(None, false, false, Some(mode)).await;
        }
    })
    .await
    .expect("bounded authentic native approval controls");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "explicit authentic CI + compiled native world/installed activation"]
async fn gridbot_candidate_promotes_after_native_evaluation() {
    tokio::time::timeout(
        Duration::from_secs(180),
        super::exercise_mode(None, false, false, Some("gridbot")),
    )
    .await
    .expect("bounded fresh world and installed activation");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "explicit authentic CI + compiled native world/installed rejection"]
async fn cartpole_candidate_rejects_failed_evaluation() {
    tokio::time::timeout(
        Duration::from_secs(180),
        super::exercise_mode(None, false, false, Some("cartpole")),
    )
    .await
    .expect("bounded fresh world and installed refusal");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "authentic unchanged native evidence at freshness equality; real installed basis with exhausted allocator"]
async fn native_world_stale_evidence_and_generation_overflow_refuse_without_activation() {
    tokio::time::timeout(Duration::from_secs(540), async {
        for mode in [
            "gridbot-stale-propose",
            "gridbot-stale-promote",
            "gridbot-generation-overflow",
        ] {
            // Independent Stores and compiled native attempts; no failed-candidate retry.
            super::exercise_mode(None, false, false, Some(mode)).await;
        }
    })
    .await
    .expect("bounded native freshness and allocator controls");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "explicit authentic CI + compiled native world; exact reviewed-code compatibility controls"]
async fn native_world_reviewed_code_substitutions_refuse_without_activation() {
    tokio::time::timeout(
        Duration::from_secs(180),
        super::exercise_mode(
            None,
            false,
            false,
            Some("gridbot-reviewed-code-compatibility"),
        ),
    )
    .await
    .expect("bounded native reviewed-code compatibility controls");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "explicit compiled native world; original OS-domain evidence session across Store reopen and actual activation"]
async fn native_world_durable_evidence_session_applies_without_clock_reconstruction() {
    tokio::time::timeout(
        Duration::from_secs(180),
        super::exercise_mode(None, false, false, Some("gridbot-durable-evidence-session")),
    )
    .await
    .expect("bounded original durable evidence-session activation");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "explicit compiled native world and signed exact post-evaluation Factory completion; admission only"]
async fn native_world_factory_completion_binds_actual_report_proposal() {
    for mode in [
        "gridbot-factory-completion",
        "gridbot-factory-wrong-key",
        "gridbot-factory-failed",
        "gridbot-factory-scope",
        "gridbot-factory-digest",
        "gridbot-factory-epoch",
        "gridbot-factory-report",
    ] {
        // Each case has its own Store, build and single native attempt. The
        // original per-attempt timeout/expiry remains unchanged; no retries.
        tokio::time::timeout(
            Duration::from_secs(180),
            super::exercise_mode(None, false, false, Some(mode)),
        )
        .await
        .expect("bounded post-evaluation native Factory completion case");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "explicit compiled native world; original OS-domain source refuses a corrupted retained guard before signing"]
async fn native_world_unverifiable_evidence_guard_refuses_dispatch_and_retirement() {
    tokio::time::timeout(
        Duration::from_secs(180),
        super::exercise_mode(None, false, false, Some("gridbot-durable-guard-refusal")),
    )
    .await
    .expect("bounded original-source retained-guard refusal");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "explicit compiled native world; signed post-evaluation Factory ticket through installed activation and original scoped receipt"]
async fn native_world_ticketed_factory_candidate_applies_with_original_scope() {
    tokio::time::timeout(
        Duration::from_secs(180),
        super::exercise_mode(None, false, false, Some("gridbot-ticketed-activation")),
    )
    .await
    .expect("bounded native ticketed installed activation");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "explicit compiled native worlds; authentic Factory gate and approval ceilings remain stricter than policy"]
async fn native_world_factory_ceilings_refuse_without_signing_or_activation() {
    for mode in [
        "gridbot-ticket-approval-ceiling",
        "gridbot-ticket-suite-ceiling",
    ] {
        // Two independent Stores, compiled builds and one native evaluation each.
        tokio::time::timeout(
            Duration::from_secs(180),
            super::exercise_mode(None, false, false, Some(mode)),
        )
        .await
        .expect("bounded native Factory ceiling refusal");
    }
}

#[path = "world_receiver_revocation.rs"]
mod receiver_revocation;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "compiled native world; real receiver delegation revoked after admission refuses before signing"]
async fn native_world_revoked_receiver_refuses_before_signing() {
    tokio::time::timeout(
        Duration::from_secs(180),
        super::exercise_mode(
            None,
            false,
            false,
            Some("gridbot-receiver-revoked-before-dispatch"),
        ),
    )
    .await
    .expect("bounded native receiver revocation");
}

#[path = "world_evidence_session.rs"]
mod evidence_session;
#[path = "world_factory_controls.rs"]
mod factory_controls;

#[path = "world_compatibility_controls.rs"]
mod compatibility_controls;
#[path = "world_guest_grants.rs"]
mod guest_grants;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "compiled native world passes; original receiver lacks the exact guest action grant"]
async fn native_world_ungranted_action_refuses_evaluated_candidate() {
    tokio::time::timeout(
        Duration::from_secs(180),
        super::exercise_mode(None, false, false, Some("gridbot-ungranted-action")),
    )
    .await
    .expect("bounded native receiver action-grant refusal");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "compiled native world passes; original receiver lacks the exact guest subscription grant"]
async fn native_world_ungranted_subscription_refuses_evaluated_candidate() {
    tokio::time::timeout(
        Duration::from_secs(180),
        super::exercise_mode(None, false, false, Some("gridbot-ungranted-subscription")),
    )
    .await
    .expect("bounded native receiver subscription-grant refusal");
}

#[path = "world_admission_atomic.rs"]
mod admission_atomic;
#[path = "world_approval_controls.rs"]
mod approval_controls;
#[path = "world_late_ack.rs"]
mod late_ack;
#[path = "world_policy_controls.rs"]
mod policy_controls;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "explicit authentic CI + compiled native world; kill and stock native receipt recovery"]
async fn native_world_applied_receipt_and_audit_survive_process_death() {
    tokio::time::timeout(Duration::from_secs(180), super::world_restart::proof())
        .await
        .expect("bounded real native world receipt recovery");
}

/// Test-owned supervisor source: controls are enabled only AFTER real execution,
/// signing, activation and successful original receipt reconciliation.
pub(super) struct NativeClock {
    anchor: std::time::Instant,
    fault: std::sync::atomic::AtomicU8,
    stale_at: std::sync::atomic::AtomicU64,
}
impl NativeClock {
    fn new() -> Self {
        Self {
            anchor: std::time::Instant::now(),
            fault: std::sync::atomic::AtomicU8::new(0),
            stale_at: std::sync::atomic::AtomicU64::new(0),
        }
    }
    fn sample(&self) -> coglet_hub::Result<u64> {
        match self.fault.load(Ordering::SeqCst) {
            1 => Err(coglet_hub::Error::Denied),
            2 => Ok(0),
            3 => Ok(60_100),
            4 => Ok(self.stale_at.load(Ordering::SeqCst)),
            _ => Ok(100 + u64::try_from(self.anchor.elapsed().as_millis()).unwrap()),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "explicit authentic CI + compiled native world; original clock cannot revive a receipt"]
async fn native_world_clock_failures_cannot_revive_cached_receipt() {
    tokio::time::timeout(Duration::from_secs(240), async {
        for mode in [
            "gridbot-clock-error",
            "gridbot-clock-regressed",
            "gridbot-clock-expired",
        ] {
            // Independent Stores/compiled candidates, never reattempt a burned run.
            super::exercise_mode(None, false, false, Some(mode)).await;
        }
    })
    .await
    .expect("bounded native authority clock controls");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "explicit authentic CI + compiled native world; applied patch with lost acknowledgement"]
async fn native_world_late_ack_reconciles_without_resigning_or_reexecution() {
    tokio::time::timeout(
        Duration::from_secs(180),
        super::exercise_mode(None, false, false, Some("gridbot-late-ack")),
    )
    .await
    .expect("bounded authentic late-ack reconciliation");
}

#[path = "world_cartpole_rejection.rs"]
mod cartpole_rejection;
#[path = "world_gridbot_promotion.rs"]
mod gridbot_promotion;

#[allow(clippy::too_many_arguments)]
pub async fn exercise(
    kernel: &Kernel,
    root: &Path,
    fixture: &Path,
    uid: u32,
    handler: &DeviceHandler,
    executor: &Executor,
    session: &coglet_proto::transport::Session,
    world: &str,
    boundary: &Arc<CrashBoundary>,
    late_ack: bool,
    clock_fault: u8,
) {
    let evidence_label = match clock_fault {
        1 => "gridbot-clock-error",
        2 => "gridbot-clock-regressed",
        3 => "gridbot-clock-expired",
        4 => "gridbot-stale-propose",
        5 => "gridbot-stale-promote",
        6 => "gridbot-generation-overflow",
        7 => "gridbot-human-approved",
        8 => "gridbot-approval-revoked-before-promote",
        9 => "gridbot-approval-revoked-before-dispatch",
        10 => "gridbot-reviewed-code-compatibility",
        11 => "gridbot-durable-evidence-session",
        12 => "gridbot-factory-completion",
        13 => "gridbot-factory-wrong-key",
        14 => "gridbot-factory-failed",
        15 => "gridbot-factory-scope",
        16 => "gridbot-factory-digest",
        17 => "gridbot-factory-epoch",
        18 => "gridbot-factory-report",
        19 => "gridbot-durable-guard-refusal",
        20 => "gridbot-ticketed-activation",
        21 => "gridbot-ticket-approval-ceiling",
        22 => "gridbot-ticket-suite-ceiling",
        23 => "gridbot-receiver-revoked-before-dispatch",
        24 => "gridbot-supervisor-authority-epoch",
        25 => "gridbot-ungranted-action",
        26 => "gridbot-ungranted-subscription",
        _ if std::env::var_os(managed_restart::CHILD_ENV).is_some() => "gridbot-restart",
        _ if late_ack => "gridbot-late-ack",
        _ => world,
    };
    let recipe = &executor.recipes[0];
    let target = &recipe.target.coglet;
    let actor = format!("hub:{}", executor.key.public());
    let reader = Scope {
        actor: actor.clone(),
        ticket: matches!(clock_fault, 12 | 20..=22).then(|| "f1".repeat(16)),
    };
    if matches!(clock_fault, 12 | 20..=22) {
        factory_controls::provision_ticket_scope(
            root, fixture, handler, executor, session, &reader,
        );
    }
    let basis = handler
        .installed_patch_basis(target, &reader)
        .await
        .unwrap();
    let original = basis.applied().clone();
    let base = basis.tree().to_owned();
    let generation = basis.applied_generation();
    kernel
        .adopt_initial_promotion(
            uid,
            &"01".repeat(16),
            AppliedClient::new(AppliedBinding {
                socket: fixture.join("producer"),
                producer_uid: uid,
                principal: "m3-consumer".into(),
                actor: actor.clone(),
                target: target.clone(),
                ticket: None,
                generation,
                commit: base.clone(),
                executable_sha256: original["executable_sha256"].as_str().unwrap().into(),
                router: executor.key.public().to_string(),
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let (build, _protected) = native::live_build(world, target, &recipe.target.device);
    let candidate = build.builder.compile(&build.request).unwrap();
    let revision = "a3".repeat(16);
    let qualified = candidate
        .optimizer_build("repo:game", Some(base.clone()), &revision)
        .unwrap();
    let scope = qualified.scope().clone();
    let reviewed_files = qualified.files().clone();
    assert_ne!(scope.candidate, base);
    assert_ne!(json!(scope.wasm_sha256), original["executable_sha256"]);
    let passed = world == "gridbot";
    // A separate Cartpole build fails a protected assertion; no candidate retry.
    let suite = native::suite(native::deployment(), world, if passed { 1 } else { 17 });
    let mut store = Store::open(root.join("kernel.db")).unwrap();
    let epoch = Arc::new(AuthorityEpoch::open(&mut store, "optimizer").unwrap());
    // Protected monotonic embedding clock; never frozen wall time during the
    // world execution. Bounds are fixed before the candidate's one attempt.
    let clock = Arc::new(NativeClock::new());
    let durable_clock = matches!(clock_fault, 11 | 19..=22 | 24).then(|| {
        coglet_hub::kernel::promotion::SupervisorEvidenceSession::begin(&mut store).unwrap()
    });
    let expires_at_ms = durable_clock.as_ref().map_or(60_100, |session| {
        session.now_ms().unwrap().checked_add(60_000).unwrap()
    });
    let ticket = matches!(clock_fault, 12..=18 | 20..=22).then(|| {
        coglet_hub::kernel::promotion::TicketLink {
            ticket_id: "f1".repeat(16),
            revision: 1,
            evidence_ref: "factory:native-completion".into(),
        }
    });
    let pin = OperatorPin {
        uid,
        actor: actor.clone(),
        state_preservation: Some(coglet_hub::build::operator::PrivateStateReview {
            scope: scope.clone(),
            evidence_ref: "fixture:asserted-state-review-not-production-proof".into(),
            decision:
                coglet_hub::build::operator::PrivateStateDecision::PreserveSurvivingStateWithoutUndo,
        }),
        scope: scope.clone(),
        replay: suite.pin().unwrap(),
        ticket: ticket.clone(),
        epoch: 1,
        expires_at_ms,
    };
    let factory = ed25519_dalek::SigningKey::from_bytes(&[67; 32]).verifying_key();
    let operator = if let Some(session) = &durable_clock {
        Operator::new_with_supervisor_clock(pin, factory, epoch.clone(), session)
    } else {
        Operator::new(pin, factory, epoch.clone(), {
            let clock = clock.clone();
            Arc::new(move || clock.sample())
        })
    }
    .unwrap();
    let human = ed25519_dalek::SigningKey::from_bytes(&[69; 32]);
    let operator = if matches!(clock_fault, 7..=9) {
        operator
            .with_human_approval_pin(
                coglet_hub::build::operator::HumanApprovalPin::new(human.verifying_key(), 60_000)
                    .unwrap(),
            )
            .unwrap()
    } else {
        operator
    };
    let (peer, _other) = tokio::net::UnixStream::pair().unwrap();
    let (authority, factory_proposal) = if matches!(clock_fault, 12..=18 | 20..=22) {
        let pending = operator
            .evaluate_world_pending_factory(&mut store, &peer, qualified, suite)
            .unwrap();
        let proposal = json!({"version":"0.1","op":"propose","correlation_id":"c2".repeat(16),
            "coglet":target,"candidate":scope.candidate,"base":base,"expected_generation":generation,
            "policy_revision":revision,"gates":pending.reports().collect::<Vec<_>>()});
        // Retain the actual native acquisition/replay/Store evidence BEFORE any
        // attachment/admission assertion can unwind the temporary Store owner.
        let evidence_ref = pending.reports().next().unwrap().evidence_ref.clone();
        let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
        retain_evidence(evidence_label, &store, &db, &proposal, None, &evidence_ref);
        if !matches!(clock_fault, 12 | 20..=22) {
            let evidence_ref = pending.reports().next().unwrap().evidence_ref.clone();
            factory_controls::refused(
                pending,
                root,
                handler,
                &reader,
                &original,
                &scope,
                ticket.as_ref().unwrap(),
                &proposal,
                clock_fault,
                evidence_label,
            )
            .await;
            let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
            retain_evidence(evidence_label, &store, &db, &proposal, None, &evidence_ref);
            return;
        }
        (
            factory_controls::complete(
                pending,
                &scope,
                ticket.as_ref().unwrap(),
                &proposal,
                evidence_label,
                clock_fault,
            ),
            Some(proposal),
        )
    } else {
        (
            operator
                .evaluate_world(&mut store, &peer, qualified, suite, None)
                .unwrap(),
            None,
        )
    };
    let mut authority = Arc::new(if matches!(clock_fault, 7..=9) {
        approval_controls::approve(authority, &human, &actor, &scope, evidence_label)
    } else {
        authority
    });
    if let Some(session) = &durable_clock {
        let mut reopened = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
        let tx = reopened
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .unwrap();
        use coglet_hub::kernel::promotion::PromotionAuthority;
        assert!(authority.now_ms().unwrap() >= authority.report().checked_at_ms);
        tx.commit().unwrap();
        assert!(session.now_ms().unwrap() >= authority.report().checked_at_ms);
        let (boot, micros) = coglet_runtime::supervisor_clock_sample().unwrap();
        let retained: (String, bool, bool) = reopened.query_row(
            "SELECT s.boot,c.pending,s.faulted FROM promotion_supervisor_clock s JOIN promotion_clock_check c ON c.singleton=s.singleton", [],
            |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)),
        ).unwrap();
        assert_eq!(retained, (boot, true, false));
        assert!(micros / 1000 >= authority.report().checked_at_ms);
        if let Some(evidence) = std::env::var_os("COGLET_M3_EVIDENCE_DIR") {
            let directory = std::path::PathBuf::from(evidence).join(evidence_label);
            std::fs::create_dir_all(&directory).unwrap();
            std::fs::write(directory.join("durable-evidence-session.json"), serde_json::to_vec(&json!({
                "boot":retained.0,"pending":retained.1,"faulted":retained.2,"expires_at_ms":expires_at_ms,
                "report":authority.report(),"limitation":"same live Operator/source retained across Store reopen; no authority recovery after host death; owner drop leaves pending"})).unwrap()).unwrap();
        }
    }
    assert_eq!(
        authority.report().status,
        if passed { "passed" } else { "rejected" }
    );
    kernel
        .bind_policy_registry(target, "application", "repo:game")
        .await
        .unwrap();
    let policy = json!({"version":"0.1","status":"DRAFT","coglet":target,"revision":revision,
        "control_role":"application","human_approval":matches!(clock_fault, 7..=9),
        "gates":[{"kind":"journal_replay","suite":"native-world-v1","max_age_ms":10000},
                 {"kind":"headless_game","suite":"native-world-v1","max_age_ms":10000}],
        "probation":{"window_ms":1000,"health_interval_ms":10,"health_timeout_ms":100,
            "max_consecutive_failures":2,"max_step_failures":3,"max_budget_violations":1}});
    kernel
        .install_policy(coglet_proto::wire::encode(&policy).unwrap(), None)
        .await
        .unwrap();
    let caller = PromotionCaller {
        actor: actor.clone(),
        ticket,
    };
    let mut proposal = factory_proposal.unwrap_or_else(|| {
        json!({"version":"0.1","op":"propose","correlation_id":"c2".repeat(16),
        "coglet":target,"candidate":scope.candidate,"base":base,"expected_generation":generation,
        "policy_revision":revision,"gates":authority.reports().collect::<Vec<_>>() })
    });
    if matches!(clock_fault, 7..=9) {
        proposal["approval_ref"] = json!("approval:native-human-decision");
    }
    // Preserve the actual evaluation before receiver admission can refuse. The
    // ORIGINAL Operator authenticates this exact actor/ticket and receiver base;
    // attach the one original witness before any NEW-effect admission/signing.
    let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    retain_evidence(
        evidence_label,
        &store,
        &db,
        &proposal,
        None,
        &authority.report().evidence_ref,
    );
    if matches!(clock_fault, 25 | 26) {
        guest_grants::prove(
            kernel,
            root,
            fixture,
            handler,
            &operator,
            &peer,
            &reader,
            &original,
            &caller,
            &proposal,
            &scope,
            &reviewed_files,
            authority.clone(),
            boundary,
            evidence_label,
            clock_fault,
        )
        .await;
        return;
    }
    if passed {
        let admission = Arc::new(
            handler
                .admit_installed_patch(
                    operator.installed_basis(&peer, handler).await.unwrap(),
                    reviewed_files.clone(),
                )
                .await
                .unwrap(),
        );
        assert_eq!(admission.basis().applied(), &original);
        Arc::get_mut(&mut authority)
            .unwrap()
            .attach_installed_manifest(admission)
            .unwrap();
    }
    if clock_fault == 24 {
        epoch_controls::prove(
            kernel,
            root,
            fixture,
            handler,
            &reader,
            &original,
            &caller,
            &proposal,
            &scope,
            authority.clone(),
            epoch.clone(),
            evidence_label,
        )
        .await;
        retain_evidence(
            evidence_label,
            &store,
            &db,
            &proposal,
            None,
            &authority.report().evidence_ref,
        );
        return;
    }
    if matches!(clock_fault, 21 | 22) {
        factory_controls::ceiling_refused(
            kernel,
            root,
            handler,
            &reader,
            &original,
            &caller,
            &proposal,
            authority.clone(),
            evidence_label,
            clock_fault,
            &scope,
            &policy,
        )
        .await;
        return;
    }
    if clock_fault == 10 {
        compatibility_controls::prove(
            kernel,
            root,
            handler,
            &reader,
            &original,
            authority.clone(),
            &caller,
            &proposal,
            &scope,
            &reviewed_files,
            evidence_label,
        )
        .await;
        let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
        retain_evidence(
            evidence_label,
            &store,
            &db,
            &proposal,
            None,
            &authority.report().evidence_ref,
        );
        return;
    }
    if clock_fault == 12 {
        factory_controls::changed_request_refuses(
            kernel,
            root,
            handler,
            &reader,
            &original,
            &caller,
            &proposal,
            authority.clone(),
        )
        .await;
    }
    policy_controls::role_and_tamper(
        kernel,
        root,
        handler,
        &reader,
        &original,
        &caller,
        &policy,
        &proposal,
        authority.clone(),
        evidence_label,
    )
    .await;
    admission_atomic::prove(
        kernel,
        root,
        handler,
        target,
        &reader,
        &original,
        &caller,
        &proposal,
        authority.clone(),
        evidence_label,
    )
    .await;
    if clock_fault == 4 {
        policy_controls::stale_at_equality(&clock, &authority);
        policy_controls::terminal(
            kernel,
            root,
            handler,
            &reader,
            &original,
            &caller,
            &proposal,
            authority.clone(),
            &operator,
            &peer,
            clock_fault,
            evidence_label,
        )
        .await;
        let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
        retain_evidence(
            evidence_label,
            &store,
            &db,
            &proposal,
            None,
            &authority.report().evidence_ref,
        );
        return;
    }
    if !passed {
        cartpole_rejection::prove(
            kernel,
            root,
            fixture,
            executor.key.public(),
            handler,
            &reader,
            &original,
            &caller,
            &proposal,
            &scope,
            &store,
            authority,
            candidate,
            boundary,
        )
        .await;
        return;
    }
    let mut gridbot_proof = if clock_fault == 0
        && !late_ack
        && std::env::var_os(managed_restart::CHILD_ENV).is_none()
    {
        Some(
            gridbot_promotion::Proof::begin(
                &store, &db, fixture, handler, &reader, &scope, &proposal, &authority, boundary,
            )
            .await,
        )
    } else {
        None
    };
    let proposed = coglet_proto::wire::decode(
        &kernel
            .promotion_request(
                caller.clone(),
                coglet_proto::wire::encode(&proposal).unwrap(),
                authority.clone(),
            )
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(proposed["ok"], passed, "{proposed}");
    if let Some(proof) = &mut gridbot_proof {
        proof
            .admission_cut(
                &db, fixture, handler, &reader, &scope, &proposal, &proposed, boundary,
            )
            .await;
    }
    if clock_fault == 12 {
        factory_controls::accepted(
            kernel,
            root,
            handler,
            &reader,
            &original,
            &caller,
            &proposal,
            &proposed,
            authority.clone(),
            evidence_label,
        )
        .await;
        let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
        retain_evidence(
            evidence_label,
            &store,
            &db,
            &proposal,
            None,
            &authority.report().evidence_ref,
        );
        return;
    }
    let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    let records: Vec<Value> = db
        .prepare("SELECT record FROM audit ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .map(|r| serde_json::from_str(&r.unwrap()).unwrap())
        .collect();
    let decision = records
        .iter()
        .find(|r| r["correlation_id"] == proposal["correlation_id"])
        .expect("the policy decision is audited atomically");
    assert_eq!(
        decision["phase"],
        if passed { "admitted" } else { "rejected" }
    );
    assert_eq!(
        decision["before_commit"], decision["after_commit"],
        "admission is not activation"
    );
    assert_eq!(
        handler
            .installed_patch_basis(target, &reader)
            .await
            .unwrap()
            .applied(),
        &original
    );
    let reopened = Kernel::open(root, executor.key.public(), Arc::new(|| Some(NOW))).unwrap();
    let replay = coglet_proto::wire::decode(
        &reopened
            .promotion_request(
                caller.clone(),
                coglet_proto::wire::encode(&proposal).unwrap(),
                authority.clone(),
            )
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        replay, proposed,
        "sole-Store replay retains the exact admitted/rejected receipt"
    );
    let candidate = authority.qualify_installed(candidate).unwrap();
    let promote = json!({"version":"0.1","op":"promote","correlation_id":"c3".repeat(16),
        "coglet":target,"proposal_id":proposed["result"]["proposal_id"],"expected_generation":generation});
    if matches!(clock_fault, 5 | 6) {
        if clock_fault == 5 {
            policy_controls::stale_at_equality(&clock, &authority);
        }
        policy_controls::terminal(
            kernel,
            root,
            handler,
            &reader,
            &original,
            &caller,
            &promote,
            authority.clone(),
            &operator,
            &peer,
            clock_fault,
            evidence_label,
        )
        .await;
        retain_evidence(
            evidence_label,
            &store,
            &db,
            &proposed,
            None,
            &authority.report().evidence_ref,
        );
        return;
    }
    if clock_fault == 8 {
        approval_controls::revoke_before_promote(
            kernel,
            root,
            handler,
            &reader,
            &original,
            &caller,
            &promote,
            authority.clone(),
            &operator,
            &peer,
            epoch.clone(),
            evidence_label,
        )
        .await;
        retain_evidence(
            evidence_label,
            &store,
            &db,
            &proposed,
            None,
            &authority.report().evidence_ref,
        );
        return;
    }
    let mut competing = promote.clone();
    competing["correlation_id"] = json!("c5".repeat(16));
    let a = coglet_proto::wire::encode(&promote).unwrap();
    let b = coglet_proto::wire::encode(&competing).unwrap();
    let basis_a = operator.installed_basis(&peer, handler).await.unwrap();
    let basis_b = operator.installed_basis(&peer, handler).await.unwrap();
    let (a, b) = tokio::join!(
        kernel.promotion_request_installed(caller.clone(), a, basis_a, authority.clone()),
        kernel.promotion_request_installed(caller.clone(), b, basis_b, authority.clone()),
    );
    // A stale installed basis can be denied by the reservation's provenance
    // check before allocating an admission receipt. Do not invent such a reply.
    let accepted = |result: coglet_hub::Result<Vec<u8>>| match result {
        Ok(bytes) => coglet_proto::wire::decode(&bytes).unwrap()["ok"] == true,
        Err(coglet_hub::Error::Denied) => false,
        other => panic!("unexpected concurrent installed admission result: {other:?}"),
    };
    let (a, b) = (accepted(a), accepted(b));
    assert_ne!(a, b, "concurrent exact receiver CAS has exactly one winner");
    let winner = if a { "c3" } else { "c5" }.repeat(16);
    let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    let (operation, next): (String, String) = db.query_row(
        "SELECT operation_id,generation FROM promotion_signing_reservations WHERE request_id=?1",
        [winner], |r|Ok((r.get(0)?,r.get(1)?))).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM promotion_signing_reservations",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    let next = next.parse::<u64>().unwrap();
    assert!(next > generation);
    if let Some(proof) = &gridbot_proof {
        assert!(
            store.build_artifact(uid, &operation).unwrap().is_none(),
            "reservation is not signing or activation"
        );
        proof
            .receiver_unchanged(fixture, handler, &reader, target, boundary)
            .await;
    }
    let signer = Arc::new(InstalledSigner {
        store: Mutex::new(Store::open(root.join("kernel.db")).unwrap()),
        authority: Authority::open(root.join("kernel.db")).unwrap(),
        candidate: Mutex::new(Some(candidate)),
        sign: SignRequest {
            uid,
            operation_id: operation.clone(),
            delegation_id: recipe.delegation.id.clone(),
            base: Some(base.clone()),
            generation: next,
        },
        delegation: recipe.delegation.clone(),
        key: executor.key.clone(),
        calls: AtomicUsize::new(0),
    });
    if clock_fault == 23 {
        receiver_revocation::prove(
            kernel,
            root,
            fixture,
            executor.key.public(),
            target,
            &operation,
            session,
            authority.clone(),
            signer.clone(),
            boundary,
            evidence_label,
        )
        .await;
        retain_evidence(
            evidence_label,
            &store,
            &db,
            &proposed,
            None,
            &authority.report().evidence_ref,
        );
        return;
    }
    if clock_fault == 9 {
        let before_requests = boundary.requests.lock().unwrap().clone();
        approval_controls::revoke_before_dispatch(
            kernel,
            root,
            handler,
            &reader,
            &original,
            target,
            &operation,
            session,
            authority.clone(),
            signer.clone(),
            epoch.clone(),
            evidence_label,
        )
        .await;
        assert_eq!(signer.calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            *boundary.requests.lock().unwrap(),
            before_requests,
            "revoked authority cannot poll any transport"
        );
        retain_evidence(
            evidence_label,
            &store,
            &db,
            &proposed,
            None,
            &authority.report().evidence_ref,
        );
        return;
    }
    if clock_fault == 19 {
        // Preserve actual acquisition/replay bytes before injecting the first fault.
        retain_evidence(
            evidence_label,
            &store,
            &db,
            &proposed,
            None,
            &authority.report().evidence_ref,
        );
        evidence_session::refuse_dispatch(
            kernel,
            root,
            handler,
            &reader,
            &original,
            target,
            &operation,
            session,
            authority.clone(),
            signer.clone(),
            boundary,
            durable_clock.as_ref().unwrap(),
            evidence_label,
        )
        .await;
        drop(signer);
        drop(authority);
        drop(operator);
        evidence_session::finish_refused(durable_clock.unwrap(), &mut store, &db, evidence_label);
        return;
    }
    if late_ack {
        late_ack::exercise(
            kernel,
            root,
            target,
            &operation,
            session,
            authority.clone(),
            signer.clone(),
            boundary,
            &clock,
            clock_fault,
        )
        .await;
    } else {
        let dispatched = kernel
            .dispatch_promotion(
                target,
                &operation,
                session.clone(),
                authority.clone(),
                signer.clone(),
            )
            .await;
        if dispatched.is_err() {
            // The observer may time out before its detached signer finishes.
            // Never read SQL until that original driver has relinquished custody.
            let quiesced = tokio::time::timeout(Duration::from_secs(2), async {
                while Arc::strong_count(&signer) != 1 {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .is_ok();
            if let Some(out) = std::env::var_os("COGLET_M3_EVIDENCE_DIR") {
                let diagnostic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let out = std::path::PathBuf::from(out).join(evidence_label);
                    std::fs::create_dir_all(&out).unwrap();
                    let audit = if quiesced {
                        Some(
                            db.prepare("SELECT record FROM audit ORDER BY id")
                                .unwrap()
                                .query_map([], |r| r.get::<_, String>(0))
                                .unwrap()
                                .collect::<Result<Vec<_>, _>>()
                                .unwrap(),
                        )
                    } else {
                        None
                    };
                    std::fs::write(out.join("original-dispatch-refusal.json"), serde_json::to_vec(
                    &json!({"result":format!("{dispatched:?}"), "quiesced":quiesced,
                        "signer_calls":signer.calls.load(Ordering::SeqCst),
                        "requests":*boundary.requests.lock().unwrap(),
                        "receipts":*boundary.receipts.lock().unwrap(), "audit":audit,
                        "limitation":"terminal diagnostics only; no retry or retrospective cause assigned to older failures"})).unwrap()).unwrap();
                }));
                if diagnostic.is_err() {
                    eprintln!(
                        "terminal diagnostics failed; original dispatch outcome remains {dispatched:?}"
                    );
                }
            }
        }
        dispatched.unwrap();
    }
    assert_eq!(signer.calls.load(Ordering::SeqCst), 1);
    let artifact = store.build_artifact(uid, &operation).unwrap().unwrap();
    assert_eq!(artifact.signed["generation"], next);
    assert_eq!(artifact.signed["base"], base);
    assert!(
        artifact.reproduction["native_evaluation"]
            .as_str()
            .unwrap()
            .starts_with("optimizer-native:")
    );
    let current = handler
        .installed_patch_basis(target, &reader)
        .await
        .unwrap();
    assert_eq!(current.applied_generation(), next);
    assert_eq!(current.tree(), scope.candidate);
    assert_eq!(current.applied()["executable_sha256"], scope.wasm_sha256);
    let mut receipt_request = json!({"method":"hub.receipt","target":target,"correlation_id":"c4".repeat(16),
        "timeout_ms":10000,"context":{"actor":actor},"params":{"operation_id":operation}});
    if let Some(ticket) = &reader.ticket {
        receipt_request["context"]["ticket"] = json!(ticket);
    }
    let receipt = session.request(receipt_request).await.unwrap();
    assert_eq!(
        receipt["result"]["state"], "applied",
        "actual receiver receipt: {receipt}"
    );
    assert_eq!(receipt["result"]["operation_id"], operation);
    assert_eq!(
        current.applied()["receipt"],
        receipt["result"],
        "attestation binds the exact receiver mutation receipt"
    );
    assert_eq!(current.applied()["code"]["operation_id"], operation);
    assert_eq!(
        Store::open(root.join("kernel.db"))
            .unwrap()
            .build_artifact(uid, &operation)
            .unwrap()
            .unwrap(),
        artifact
    );
    assert_eq!(current.applied()["code"]["patch"], artifact.signed);
    if let Some(proof) = gridbot_proof {
        proof
            .applied(
                fixture,
                &scope,
                &reviewed_files,
                &current,
                &receipt,
                &operation,
                &artifact,
                uid,
            )
            .await;
    }
    if clock_fault == 20 {
        factory_controls::applied(
            root,
            evidence_label,
            &caller,
            &proposal,
            &operation,
            current.applied(),
            &receipt,
            session,
        )
        .await;
    }
    if let Some(clock_session) = &durable_clock {
        let final_now = clock_session.now_ms().unwrap();
        let guard: (bool, bool, bool) = db.query_row(
            "SELECT c.pending,c.reported,s.faulted FROM promotion_clock_check c JOIN promotion_supervisor_clock s ON s.singleton=c.singleton", [],
            |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)),
        ).unwrap();
        assert_eq!(
            guard,
            (true, false, false),
            "actual activation never clears the evidence-session guard"
        );
        assert!(final_now >= authority.report().checked_at_ms && final_now < expires_at_ms);
        if let Some(evidence) = std::env::var_os("COGLET_M3_EVIDENCE_DIR") {
            let directory = std::path::PathBuf::from(evidence).join(evidence_label);
            std::fs::write(directory.join("post-activation-clock.json"), serde_json::to_vec(&json!({
                "pending":guard.0,"reported":guard.1,"faulted":guard.2,"now_ms":final_now,"operation":operation,
                "generation":next,"receipt":receipt["result"],"limitation":"original session remains live; deliberate owner drop does not retire pending"})).unwrap()).unwrap();
        }
    }
    retain_evidence(
        evidence_label,
        &store,
        &db,
        &proposed,
        Some(&receipt),
        &authority.report().evidence_ref,
    );

    eprintln!("joined native world {world}: applied generation {next}; actual receipt {receipt}");
    if let Some(clock_session) = durable_clock {
        // Terminal teardown only: every callback owner must be gone. Never use
        // historical reports to create replacement authority after finish.
        drop(signer);
        drop(authority);
        drop(operator);
        evidence_session::finish_applied(clock_session, &mut store, &db, kernel, evidence_label)
            .await;
    }
    if std::env::var_os(managed_restart::CHILD_ENV).is_some() {
        let attested = AppliedClient::new(AppliedBinding {
            socket: fixture.join("producer"),
            producer_uid: uid,
            principal: "m3-consumer".into(),
            actor: actor.clone(),
            target: target.clone(),
            // The protected local observation principal is provisioned without
            // a ticket. This is separate from the mutation's retained ticket.
            ticket: None,
            generation: next,
            commit: scope.candidate.clone(),
            executable_sha256: scope.wasm_sha256.clone(),
            router: executor.key.public().to_string(),
        })
        .unwrap()
        .attest()
        .await
        .unwrap();
        assert_eq!(attested.result(), current.applied());
        std::fs::write(fixture.join("handoff-applied.json"), serde_json::to_vec(&json!({
            "applied":current.applied(), "operation":operation, "patch":hex::encode(&artifact.patch),
            "daemon":attested.daemon_instance(), "world":world, "caller":caller,
            "custody":super::world_restart::retained_custody(&db),
            "audit":super::world_restart::audit(&db),
        })).unwrap()).unwrap();
    }
}

pub(super) fn retain_evidence(
    world: &str,
    store: &Store,
    db: &rusqlite::Connection,
    proposal: &Value,
    receipt: Option<&Value>,
    evaluation_ref: &str,
) {
    let Some(root) = std::env::var_os("COGLET_M3_EVIDENCE_DIR") else {
        return;
    };
    let root = std::path::PathBuf::from(root).join(world);
    std::fs::create_dir_all(&root).unwrap();
    let raw: Vec<u8> = db
        .query_row(
            "SELECT report FROM optimizer_native_evaluations_v1 WHERE id=?1 AND report IS NOT NULL",
            [evaluation_ref.strip_prefix("optimizer-native:").unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    let report = coglet_proto::wire::decode(&raw).unwrap();
    std::fs::write(root.join("evaluation.cbor"), raw).unwrap();
    for key in ["request_sha256", "report_sha256", "archive_sha256"] {
        let digest = report["acquisition"][key].as_str().unwrap();
        let bytes = store.build_evidence(digest).unwrap().unwrap();
        assert_eq!(hash(&bytes), digest);
        std::fs::write(root.join(format!("{key}-{digest}.json")), bytes).unwrap();
    }
    std::fs::write(
        root.join("proposal.json"),
        serde_json::to_vec(proposal).unwrap(),
    )
    .unwrap();
    if let Some(receipt) = receipt {
        std::fs::write(
            root.join("applied-receipt.json"),
            serde_json::to_vec(receipt).unwrap(),
        )
        .unwrap();
    }
}

struct InstalledSigner {
    store: Mutex<Store>,
    authority: Authority,
    candidate: Mutex<Option<Candidate>>,
    sign: SignRequest,
    delegation: Delegation,
    key: SecretKey,
    calls: AtomicUsize,
}
impl PromotionBoundary for InstalledSigner {
    fn prepare(
        &self,
        binding: &GateBinding,
        generation: u64,
    ) -> coglet_hub::Result<BoundaryIntent> {
        assert_eq!(self.calls.fetch_add(1, Ordering::SeqCst), 0);
        assert_eq!(generation, self.sign.generation);
        assert_eq!(binding.base, self.sign.base);
        let mut store = self.store.lock().map_err(|_| coglet_hub::Error::Denied)?;
        let snapshot = store.installed_promotion_snapshot(&self.sign.operation_id)?;
        let artifact = self
            .candidate
            .lock()
            .unwrap()
            .take()
            .unwrap()
            .sign_reserved_installed_and_retain(
                &mut store,
                &self.sign,
                &self.delegation,
                &self.key,
                &self.authority,
                || Some(NOW),
            )?;
        Ok(BoundaryIntent {
            sha256: hash(&artifact.patch),
            patch: artifact.patch,
            base_files: snapshot.snapshot().files.clone(),
        })
    }
}
