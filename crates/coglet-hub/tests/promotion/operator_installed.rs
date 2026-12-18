//! Trusted-local in-process receiver basis -> authenticated Optimizer authority ->
//! reserved installed R3 publication -> real encrypted receiver activation.
//! Dev-only provisioning evidence; not hosted qualification or daemon restart.
use coglet_hub::{
    Kernel, Store,
    build::operator::{AuthorityEpoch, Operator, OperatorPin, OriginalClockSource},
    build::{BuildRequest, Builder, Candidate, Delegation, Profile, R3Profile, SignRequest},
    kernel::{
        promotion::{
            BoundaryIntent, GateBinding, PromotionBoundary, PromotionCaller,
            local_applied::{AppliedBinding, AppliedClient},
        },
        saga::Executor,
    },
};
use coglet_proto::{
    authority::{Authority, Scope},
    manage_patch::Patch,
    wire,
};
use coglet_runtime::DeviceHandler;
use ed25519_dalek::SigningKey;
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
#[path = "approval_controls.rs"]
pub mod approval_controls;
#[path = "audit_controls.rs"]
mod audit_controls;
#[path = "factory_loop.rs"]
mod factory_loop;
#[path = "../support/operator_native.rs"]
mod native;
#[path = "policy_controls.rs"]
mod policy_controls;
#[path = "../support/world_native.rs"]
mod world_native;

// Trusted Optimizer owner independent of receiver lifetime; not report recovery
// or proof that probation has established LKG. Used by lifecycle seam controls.
#[allow(dead_code)]
pub struct HeldOperator {
    clock_source: Option<Arc<OriginalClockSource>>,
    pub operator: Operator,
    pub restore: coglet_hub::build::operator::RetainedRestoreAuthority,
    pub peer: tokio::net::UnixStream,
    _remote: tokio::net::UnixStream,
    _authority: Arc<coglet_hub::build::operator::OperatorAuthority>,
    _initial_deploy: Executor,
    pub files: std::collections::BTreeMap<String, String>,
    pub authority: Arc<coglet_hub::build::operator::OperatorAuthority>,
    pub operation: String,
    pub applied: serde_json::Value,
    builder: Arc<Builder>,
    request: BuildRequest,
    source: Vec<u8>,
    manifest: Vec<u8>,
}
impl HeldOperator {
    #[allow(dead_code)]
    pub async fn attach_reverse(&mut self, handler: &DeviceHandler) {
        assert!(
            self.operator
                .installed_basis(&self.peer, handler)
                .await
                .is_err()
        );
        let basis = self
            .restore
            .installed_basis(&self.peer, handler)
            .await
            .unwrap();
        let admission = Arc::new(
            handler
                .admit_installed_patch(basis, self.files.clone())
                .await
                .unwrap(),
        );
        self.restore
            .attach_installed_manifest(admission.clone())
            .unwrap();
        assert!(self.restore.attach_installed_manifest(admission).is_err());
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn exercise(
    k: &Kernel,
    root: &Path,
    fixture: &Path,
    uid: u32,
    handler: &DeviceHandler,
    executor: &Executor,
    session: &coglet_proto::transport::Session,
    world: Option<&str>,
) -> Option<HeldOperator> {
    exercise_control(
        k, root, fixture, uid, handler, executor, session, false, world, 0, None,
    )
    .await
}

#[allow(dead_code, clippy::too_many_arguments)]
pub async fn exercise_joined(
    k: &Kernel,
    root: &Path,
    fixture: &Path,
    uid: u32,
    handler: &DeviceHandler,
    executor: &Executor,
    session: &coglet_proto::transport::Session,
    previous: Option<&HeldOperator>,
    mode: u8,
) -> HeldOperator {
    exercise_control(
        k, root, fixture, uid, handler, executor, session, false, None, mode, previous,
    )
    .await
    .unwrap()
}

// Used by the separate dual-listener integration target.
#[allow(dead_code)]
pub async fn exercise_lost_ack(
    k: &Kernel,
    root: &Path,
    fixture: &Path,
    uid: u32,
    handler: &DeviceHandler,
    executor: &Executor,
    session: &coglet_proto::transport::Session,
) {
    let _ = exercise_control(
        k, root, fixture, uid, handler, executor, session, true, None, 0, None,
    )
    .await;
}

// Key-free preparation plus the ONE live original authority and reverse decision.
// No receiver owner or forward admission is retained across cold retirement.
#[allow(dead_code)]
pub struct PreparedInstalled {
    clock_source: Option<Arc<OriginalClockSource>>,
    operator: Operator,
    authority: coglet_hub::build::operator::OperatorAuthority,
    restore: Option<coglet_hub::build::operator::RetainedRestoreAuthority>,
    candidate: Candidate,
    spare_candidate: Option<Candidate>,
    peer: tokio::net::UnixStream,
    remote: tokio::net::UnixStream,
    base: String,
    basis: coglet_runtime::InstalledPatchBasis,
    scope: coglet_hub::build::operator::BuildScope,
    reader: Scope,
    ticket: Option<coglet_hub::kernel::promotion::TicketLink>,
    files: std::collections::BTreeMap<String, String>,
    candidate_files: std::collections::BTreeMap<String, String>,
    store: Store,
    source: Vec<u8>,
    manifest: Vec<u8>,
    builder: Arc<Builder>,
    request: BuildRequest,
    corpus: serde_json::Value,
    successor: bool,
    approval_control: approval_controls::Control,
}
#[allow(dead_code, clippy::too_many_arguments)]
pub async fn prepare_joined(
    k: &Kernel,
    root: &Path,
    fixture: &Path,
    uid: u32,
    handler: &DeviceHandler,
    executor: &Executor,
    session: &coglet_proto::transport::Session,
    previous: &HeldOperator,
    mode: u8,
) -> PreparedInstalled {
    prepare_control(
        k,
        root,
        fixture,
        uid,
        handler,
        executor,
        session,
        false,
        None,
        mode,
        Some(previous),
        false,
        if mode == 26 { 26 } else { 0 },
    )
    .await
}
#[allow(dead_code, clippy::too_many_arguments)]
pub async fn activate_joined(
    k: &Kernel,
    root: &Path,
    fixture: &Path,
    uid: u32,
    handler: &DeviceHandler,
    executor: &Executor,
    session: &coglet_proto::transport::Session,
    prepared: PreparedInstalled,
    mode: u8,
) -> HeldOperator {
    activate_control(
        k, root, fixture, uid, handler, executor, session, false, None, mode, prepared,
    )
    .await
    .unwrap()
}

#[allow(clippy::too_many_arguments)]
async fn exercise_control(
    k: &Kernel,
    root: &Path,
    fixture: &Path,
    uid: u32,
    handler: &DeviceHandler,
    executor: &Executor,
    session: &coglet_proto::transport::Session,
    lost_ack: bool,
    world: Option<&str>,
    joined: u8,
    previous: Option<&HeldOperator>,
) -> Option<HeldOperator> {
    let prepared = prepare_control(
        k, root, fixture, uid, handler, executor, session, lost_ack, world, joined, previous,
        false, 0,
    )
    .await;
    activate_control(
        k, root, fixture, uid, handler, executor, session, lost_ack, world, joined, prepared,
    )
    .await
}
#[allow(clippy::too_many_arguments)]
async fn prepare_control(
    k: &Kernel,
    root: &Path,
    fixture: &Path,
    uid: u32,
    handler: &DeviceHandler,
    executor: &Executor,
    session: &coglet_proto::transport::Session,
    lost_ack: bool,
    world: Option<&str>,
    joined: u8,
    previous: Option<&HeldOperator>,
    synthetic_clock: bool,
    control_mode: u8,
) -> PreparedInstalled {
    let recipe = &executor.recipes[0];
    let target = &recipe.target.coglet;
    let hub = executor.key.public();
    let actor = format!("hub:{hub}");
    let reader = Scope {
        actor: actor.clone(),
        ticket: None,
    };
    let basis = handler
        .installed_patch_basis(target, &reader)
        .await
        .unwrap();
    if previous.is_none() {
        k.adopt_initial_promotion(
            uid,
            &"01".repeat(16),
            AppliedClient::new(AppliedBinding {
                socket: fixture.join("producer"),
                producer_uid: uid,
                principal: "m3-consumer".into(),
                actor: actor.clone(),
                target: target.clone(),
                ticket: None,
                generation: basis.applied_generation(),
                commit: basis.tree().into(),
                executable_sha256: basis.applied()["executable_sha256"]
                    .as_str()
                    .unwrap()
                    .into(),
                router: hub.to_string(),
            })
            .unwrap(),
        )
        .await
        .unwrap();
    }
    let base = basis.tree().to_owned();
    let mut factory_run = (control_mode == 26)
        .then(|| factory_loop::TicketRun::submit(target, &base, previous.is_some()));
    let audit_mode = matches!(control_mode, 10 | 11);
    let ticket = (world.is_some() || audit_mode || factory_run.is_some()).then(|| {
        coglet_hub::kernel::promotion::TicketLink {
            ticket_id: factory_run
                .as_ref()
                .map_or_else(|| "f1".repeat(16), |f| f.id.clone()),
            revision: 1,
            evidence_ref: "factory:native-completion".into(),
        }
    });
    let reader = Scope {
        actor: actor.clone(),
        ticket: ticket.as_ref().map(|t| t.ticket_id.clone()),
    };
    if world.is_some() || audit_mode || factory_run.is_some() {
        for (path, peer) in [
            (root.join("kernel.db"), session.peer()),
            (fixture.join("device.db"), handler.config().hub),
        ] {
            let a = Authority::open(path).unwrap();
            // Ticketed probation must authorize its OWN original emergency stop;
            // an unticketed start grant is not authority for that obligation.
            for method in ["manage.patch", "hub.status", "hub.receipt", "hub.stop"] {
                a.provision_scope(
                    peer,
                    &reader,
                    &coglet_proto::authority::Grant {
                        method: method.into(),
                        target: Some(target.clone()),
                        expires: super::NOW + 10000,
                        generation: 1,
                    },
                )
                .unwrap();
            }
        }
    }
    let live = basis.applied_generation();
    if let Some(previous) = previous {
        std::fs::write(
            recipe.target.source_root.join("guest.wat"),
            &previous.source,
        )
        .unwrap();
        std::fs::write(
            recipe.target.source_root.join("manifest.json"),
            &previous.manifest,
        )
        .unwrap();
    }
    let original_source = std::fs::read(recipe.target.source_root.join("guest.wat")).unwrap();
    let original_manifest = std::fs::read(recipe.target.source_root.join("manifest.json")).unwrap();
    let source = "(module (memory (export \"memory\") 1 2) (func (export \"abi_alloc\") (param i32) (result i32) i32.const 0) (func (export \"handle\") (param i32 i32 i64 i64 i64) (result i32) f32.const nan:0x12345 f32.const 1 f32.add drop i32.const 0))";
    let source = if previous.is_some() {
        source.replace("f32.const 1", "f32.const 2")
    } else {
        source.into()
    };
    // Qualification-only trap branch: seed7 is independently evaluated; seed13
    // exercises genuine installed non-budget failure, never substituted bytecode.
    let source = if joined == 22 {
        source.replace(
            "f32.const nan:0x12345",
            "local.get 4 i64.const 13 i64.eq if unreachable end f32.const nan:0x12345",
        )
    } else {
        source
    };
    let source = source.as_str();
    std::fs::write(recipe.target.source_root.join("guest.wat"), source).unwrap();
    let mut manifest: serde_json::Value = serde_json::from_slice(
        &std::fs::read(recipe.target.source_root.join("manifest.json")).unwrap(),
    )
    .unwrap();
    manifest["budgets"]["compute_mode"] = json!("wamr-2.4.3-fast-cumulative-v1");
    if control_mode == 18 {
        manifest["required_capabilities"] = json!(["expression.set_expression"]);
    }
    let manifest = serde_json::to_vec(&manifest).unwrap();
    std::fs::write(recipe.target.source_root.join("manifest.json"), &manifest).unwrap();
    let original = wat::parse_str(source).unwrap();
    let rewritten = coglet_transform::rewrite(&original, &coglet_transform::Pins::default())
        .unwrap()
        .output;
    assert_ne!(
        original, rewritten,
        "exact changed rewritten executable is evaluated"
    );
    let tool = |name: &str| {
        let exe = std::env::current_exe().unwrap();
        let p = exe
            .ancestors()
            .map(|p| p.join(name))
            .find(|p| p.is_file())
            .expect("build native transform binaries first");
        std::fs::read(p).unwrap()
    };
    // DEV-ONLY CI metadata; real authenticated transform/gate executables and native
    // evaluation. This is not a fabricated live CI qualification receipt.
    let engine = tool("coglet-transform-gate");
    let (raw, trust) = coglet_transform::qualification::test_fixtures::evidence_with_tools(
        tool("coglet-transform"),
        engine.clone(),
    );
    let issuer = SigningKey::from_bytes(&[31; 32]);
    let r3 = R3Profile::new(
        &raw,
        &trust,
        issuer.clone(),
        issuer.verifying_key().to_bytes(),
        engine.clone(),
        &super::hash(&engine),
    )
    .unwrap();
    let profile = Profile::integer_wat(
        "operator-r3",
        super::hash(source.as_bytes()),
        super::hash(&manifest),
        super::hash(&rewritten),
    );
    let builder = Arc::new(Builder::new_r3(recipe.target.clone(), profile, r3).unwrap());
    let request = BuildRequest {
        source_tree: super::source_tree(&recipe.target.source_root),
        profile_id: "operator-r3".into(),
    };
    let retained_builder = builder.clone();
    let world_build = world.map(|w| world_native::live_build(w, target, &recipe.target.device));
    let (builder, request) = world_build
        .as_ref()
        .map_or((builder.as_ref(), &request), |(f, _)| {
            (&f.builder, &f.request)
        });
    let candidate = builder.compile(request).unwrap();
    let revision = "a2".repeat(16);
    let qualified = candidate
        .optimizer_build("repo:fixture", Some(base.clone()), &revision)
        .unwrap();
    let scope = qualified.scope().clone();
    let candidate_files = qualified.files().clone();
    let episode = native::corpus(qualified.files());
    let suite = native::suite(&episode);
    let world_suite = world.map(|w| {
        world_native::suite(
            world_native::deployment(),
            w,
            if w == "gridbot" { 1 } else { 17 },
        )
    });
    let mut store = Store::open(root.join("kernel.db")).unwrap();
    let epoch = Arc::new(AuthorityEpoch::open(&mut store, "optimizer").unwrap());
    let approval_control = approval_controls::Control::new(epoch.clone());
    let clock_source = if synthetic_clock {
        None
    } else {
        Some(
            previous
                .and_then(|p| p.clock_source.clone())
                .unwrap_or_else(|| {
                    let source = if matches!(control_mode, 8 | 9) {
                        #[cfg(not(feature = "qualification-test-support"))]
                        {
                            Err(coglet_hub::Error::Denied)
                        }
                        #[cfg(feature = "qualification-test-support")]
                        {
                            let changed = approval_control.boot_changed.clone();
                            OriginalClockSource::qualification_sample(
                                &mut store,
                                epoch.clone(),
                                Arc::new(move || {
                                    let (boot, micros) = coglet_runtime::supervisor_clock_sample()
                                        .map_err(|_| coglet_hub::Error::Denied)?;
                                    Ok((
                                        if changed.load(Ordering::SeqCst) {
                                            "changed-supervisor-boot".into()
                                        } else {
                                            boot
                                        },
                                        micros / 1000,
                                    ))
                                }),
                            )
                        }
                    } else {
                        OriginalClockSource::open(&mut store, epoch.clone())
                    };
                    Arc::new(source.unwrap())
                }),
        )
    };
    let deadline = clock_source
        .as_ref()
        .map_or(1000, |s| s.now_ms().unwrap() + 60_000);
    // Compile while the exact candidate source is still present; preparation
    // restores the base source before the cold receiver is activated.
    let spare_candidate =
        (world.is_none() && joined == 0).then(|| builder.compile(request).unwrap());
    let approval_clock = approval_control.clock.clone();
    let pin = OperatorPin {
        uid,
        actor: actor.clone(),
        scope: scope.clone(),
        state_preservation: (control_mode != 17).then(|| coglet_hub::build::operator::PrivateStateReview {
            scope: scope.clone(),
            evidence_ref: "review:fixture-stateless".into(),
            decision:
                coglet_hub::build::operator::PrivateStateDecision::PreserveSurvivingStateWithoutUndo,
        }),
        replay: world_suite
            .as_ref()
            .map_or_else(|| suite.pin().unwrap(), |s| s.pin().unwrap()),
        ticket: ticket.clone(),
        epoch: 1,
        expires_at_ms: deadline,
    };
    let factory = SigningKey::from_bytes(&[67; 32]).verifying_key();
    let operator = if let Some(source) = &clock_source {
        Operator::with_supervisor_clock(pin, factory, epoch, source)
    } else {
        // Explicit synthetic approval-expiry controls only; production joins
        // retain the original boot-aware source across cold receivers.
        Operator::new(
            pin,
            factory,
            epoch,
            Arc::new(move || Ok(approval_clock.load(Ordering::SeqCst))),
        )
    }
    .unwrap()
    .with_approval_issuer(coglet_hub::build::operator::ApprovalPin {
        issuer: SigningKey::from_bytes(&[68; 32]).verifying_key(),
    })
    .unwrap();
    let (peer, _remote) = tokio::net::UnixStream::pair().unwrap();
    let authority = if world_suite.is_some() || audit_mode || factory_run.is_some() {
        if let Some(f) = &mut factory_run {
            f.trial();
        }
        let pending = if let Some(suite) = world_suite {
            operator.evaluate_world_pending_factory(&mut store, &peer, qualified, suite)
        } else {
            operator.evaluate_pending_factory(&mut store, &peer, qualified, suite)
        }
        .unwrap();
        let mut proposal = json!({"version":"0.1","op":"propose","correlation_id":if previous.is_some() { "c3" } else { "c0" }.repeat(16),"coglet":target,"candidate":scope.candidate,"base":base,
            "expected_generation":live,"policy_revision":revision,"gates":pending.reports().collect::<Vec<_>>()});
        if factory_run.is_some() {
            proposal["approval_ref"] = json!("human:installed-native");
        }
        let (authority, certificate) = if let Some(f) = &mut factory_run {
            f.finish(&proposal, pending)
        } else {
            let certificate = coglet_hub::build::operator::sign_factory_result(
                &SigningKey::from_bytes(&[67; 32]),
                coglet_hub::build::operator::FactoryResult {
                    ticket: ticket.clone().unwrap(),
                    scope: scope.clone(),
                    proposal_sha256: super::hash(&wire::encode(&proposal).unwrap()),
                    epoch: 1,
                    status: "done".into(),
                    required: serde_json::from_value(if world.is_some() {
                        json!([
                {"kind":"journal_replay","suite":"native-world-v1","max_age_ms":10000},
                {"kind":"headless_game","suite":"native-world-v1","max_age_ms":10000}])
                    } else {
                        json!([
                {"kind":"journal_replay","suite":"native-replay-v1","max_age_ms":10000}])
                    })
                    .unwrap(),
                    human_approval: factory_run.is_some(),
                },
            )
            .unwrap();
            (
                pending
                    .with_factory_result(&proposal, &certificate)
                    .unwrap(),
                certificate,
            )
        };
        let dir = evidence_directory(
            &world
                .map(str::to_owned)
                .unwrap_or_else(|| format!("audit/mode-{control_mode}")),
        );
        std::fs::write(dir.join("factory.json"), &certificate).unwrap();
        std::fs::write(
            dir.join("proposal.json"),
            serde_json::to_vec(&proposal).unwrap(),
        )
        .unwrap();
        authority
    } else {
        operator
            .evaluate(&mut store, &peer, qualified, suite, None)
            .unwrap()
    };
    if control_mode != 0 && std::env::var_os("COGLET_M3_EVIDENCE_DIR").is_some() {
        retain_world(
            &format!("controls/mode-{control_mode}"),
            root,
            &store,
            &authority,
            "evaluated",
            &json!({"control_mode":control_mode,"corpus":episode.archive}),
        );
    }
    std::fs::write(
        recipe.target.source_root.join("guest.wat"),
        &original_source,
    )
    .unwrap();
    std::fs::write(
        recipe.target.source_root.join("manifest.json"),
        &original_manifest,
    )
    .unwrap();
    let (restore, files) = if lost_ack || world == Some("cartpole") {
        (None, std::collections::BTreeMap::new())
    } else {
        let fallback = Builder::new(recipe.target.clone(), recipe.profile.clone()).unwrap();
        let base_builder = previous.map_or(&fallback, |p| p.builder.as_ref());
        let base_request = previous.map_or(
            BuildRequest {
                source_tree: super::source_tree(&recipe.target.source_root),
                profile_id: "fixture".into(),
            },
            |p| p.request.clone(),
        );
        let rebuilt = base_builder
            .compile(&base_request)
            .unwrap()
            .optimizer_build("repo:fixture", Some(scope.candidate.clone()), &revision)
            .unwrap();
        assert_eq!(
            rebuilt.files(),
            basis.files(),
            "entire authenticated original code tree"
        );
        assert_eq!(rebuilt.scope().candidate, base);
        let reverse_scope = rebuilt.scope().clone();
        let files = rebuilt.files().clone();
        let restore = operator.retained_restore_authority(&store, &peer,
        coglet_hub::build::operator::RetainedRestorePin {
            uid, actor: reader.actor.clone(), ticket: ticket.clone(), scope: reverse_scope.clone(),
            state_preservation: Some(coglet_hub::build::operator::PrivateStateReview {
                scope: reverse_scope, evidence_ref: "review:reverse-fixture-stateless".into(),
                decision: coglet_hub::build::operator::PrivateStateDecision::PreserveSurvivingStateWithoutUndo,
            }), epoch: 1, expires_at_ms: deadline,
        }, rebuilt).unwrap();
        (Some(restore), files)
    };
    if joined != 0 {
        retain_joined(
            root,
            joined,
            previous.is_some(),
            &store,
            &authority,
            &episode.archive,
            None,
        );
    }
    PreparedInstalled {
        clock_source,
        operator,
        authority,
        candidate,
        spare_candidate,
        restore,
        peer,
        remote: _remote,
        base,
        basis,
        scope,
        reader,
        ticket,
        files,
        candidate_files,
        store,
        source: source.as_bytes().to_vec(),
        manifest,
        builder: retained_builder,
        request: request.clone(),
        corpus: episode.archive,
        successor: previous.is_some(),
        approval_control,
    }
}
#[allow(clippy::too_many_arguments)]
async fn activate_control(
    k: &Kernel,
    root: &Path,
    fixture: &Path,
    uid: u32,
    handler: &DeviceHandler,
    executor: &Executor,
    session: &coglet_proto::transport::Session,
    lost_ack: bool,
    world: Option<&str>,
    joined: u8,
    prepared: PreparedInstalled,
) -> Option<HeldOperator> {
    let PreparedInstalled {
        clock_source,
        operator,
        mut authority,
        candidate,
        spare_candidate,
        restore,
        peer,
        remote: _remote,
        base,
        basis,
        scope,
        reader,
        ticket,
        files,
        candidate_files,
        mut store,
        source,
        manifest,
        builder: retained_builder,
        request,
        corpus,
        successor,
        approval_control,
    } = prepared;
    let recipe = &executor.recipes[0];
    let target = &recipe.target.coglet;
    let hub = executor.key.public();
    let actor = format!("hub:{hub}");
    let live = basis.applied_generation();
    let revision = scope.policy_revision.clone();
    // Original Operator chooses its exact unchanged base on the actually live
    // receiver. Attach the first forward witness only now; never replace one.
    if approval_control.mode == 18 {
        let result = handler
            .admit_installed_patch(
                operator.installed_basis(&peer, handler).await.unwrap(),
                candidate_files,
            )
            .await;
        assert!(result.is_err(), "ungranted evaluated manifest must refuse");
        policy_controls::retain(
            18,
            &json!({"receiver_refusal":format!("{result:?}"),"report":authority.report()}),
        );
        return None;
    }
    let admission = Arc::new(
        handler
            .admit_installed_patch(
                operator.installed_basis(&peer, handler).await.unwrap(),
                candidate_files,
            )
            .await
            .unwrap(),
    );
    authority
        .attach_installed_manifest(admission.clone())
        .unwrap();
    assert!(
        authority.attach_installed_manifest(admission).is_err(),
        "no witness refresh"
    );
    let authority = Arc::new(authority);
    if let Some(world) = world {
        retain_world(
            world,
            root,
            &store,
            &authority,
            "evaluated",
            &json!({"before":basis.applied()}),
        );
    }

    k.bind_policy_registry(target, "application", "repo:fixture")
        .await
        .unwrap();
    let mut policy = json!({"version":"0.1","status":"FROZEN","coglet":target,"revision":revision,"control_role":"application","human_approval":world.is_none() && (joined == 0 || joined == 26) && (approval_control.mode < 10 || approval_control.mode == 26),
        "gates":[{"kind":"journal_replay","suite":"native-replay-v1","max_age_ms":100}],
        "probation":{"window_ms":1000,"health_interval_ms":10,"health_timeout_ms":100,"max_consecutive_failures":2,"max_step_failures":3,"max_budget_violations":1}});
    if joined != 0 || clock_source.is_some() {
        // Pin the native proof's gate freshness before proposal; never amend it
        // during cold recovery. Health's original 100ms timeout stays unchanged.
        policy["gates"][0]["max_age_ms"] = json!(10000);
    }
    if world.is_some() {
        policy["gates"] = json!([
            {"kind":"journal_replay","suite":"native-world-v1","max_age_ms":10000},
            {"kind":"headless_game","suite":"native-world-v1","max_age_ms":10000}]);
    }
    if approval_control.mode == 19 {
        policy["control_role"] = json!("factory");
        assert!(
            k.install_policy(wire::encode(&policy).unwrap(), None)
                .await
                .is_err()
        );
        policy_controls::retain(19, &policy);
        return None;
    }
    if !successor {
        k.install_policy(wire::encode(&policy).unwrap(), None)
            .await
            .unwrap();
    }
    let propose_id = if successor { "c3" } else { "c0" }.repeat(16);
    let promote_id = if successor { "c4" } else { "c1" }.repeat(16);
    let caller = PromotionCaller {
        actor,
        ticket: ticket.clone(),
    };
    let mut proposal = json!({"version":"0.1","op":"propose","correlation_id":propose_id,"coglet":target,"candidate":scope.candidate,"base":base,
        "expected_generation":live,"policy_revision":revision,"gates":authority.reports().collect::<Vec<_>>()});
    // Existing qualifications must observe later consent narrowing; do not issue
    // a fresh qualification after attachment to conceal stale deadline copies.
    if approval_control.mode == 17 {
        assert!(authority.qualify_installed(candidate).is_err());
        policy_controls::refuse_proposal(
            k, root, handler, &reader, &basis, &authority, &caller, &proposal, 17,
        )
        .await;
        return None;
    }
    let candidate = if world != Some("cartpole") {
        authority.qualify_installed(candidate).unwrap()
    } else {
        candidate
    };
    let spare = spare_candidate.map(|candidate| authority.qualify_installed(candidate).unwrap());
    if world.is_none()
        && (joined == 0 || joined == 26)
        && approval_control.mode != 1
        && (approval_control.mode < 10 || approval_control.mode == 26)
    {
        proposal["approval_ref"] = json!("human:installed-native");
        let expiry = clock_source
            .as_ref()
            .map_or(900, |s| s.now_ms().unwrap() + 30_000);
        let decision = authority.approval_challenge(&proposal, expiry).unwrap();
        let certificate = coglet_hub::build::operator::sign_approval(
            &SigningKey::from_bytes(&[68; 32]),
            decision,
        )
        .unwrap();
        authority
            .attach_approval(&mut store, &proposal, &certificate)
            .unwrap();
    }
    if approval_control
        .before_propose(
            k, root, handler, &reader, &basis, &authority, &caller, &proposal,
        )
        .await
    {
        return None;
    }
    if (12..=15).contains(&approval_control.mode) {
        policy_controls::before_propose(
            k,
            root,
            handler,
            &reader,
            &basis,
            &authority,
            &caller,
            &proposal,
            clock_source.as_ref().unwrap(),
            approval_control.mode,
        )
        .await;
        return None;
    }
    if matches!(approval_control.mode, 10 | 11) {
        audit_controls::before_propose(
            k,
            root,
            handler,
            &reader,
            &basis,
            &authority,
            &caller,
            &proposal,
            approval_control.mode,
        )
        .await;
    }
    let response = wire::decode(
        &k.promotion_request(
            caller.clone(),
            wire::encode(&proposal).unwrap(),
            authority.clone(),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    if world == Some("cartpole") {
        retain_world("cartpole", root, &store, &authority, "rejected", &response);
        assert_eq!(authority.report().status, "rejected");
        assert_eq!(response["ok"], false, "{response}");
        assert!(authority.qualify_installed(candidate).is_err());
        let unchanged = handler
            .installed_patch_basis(target, &reader)
            .await
            .unwrap();
        assert_eq!(unchanged.applied(), basis.applied());
        assert_eq!(unchanged.files(), basis.files());
        let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
        let audit: String = db.query_row("SELECT record FROM audit WHERE json_extract(record,'$.correlation_id')=?1 AND json_extract(record,'$.operation')='propose'", ["c0".repeat(16)], |r| r.get(0)).unwrap();
        let audit: serde_json::Value = serde_json::from_str(&audit).unwrap();
        assert_eq!(audit["phase"], "rejected");
        assert_eq!(audit["before_commit"], base);
        assert_eq!(audit["after_commit"], base);
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM promotion_signing_reservations",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
        return None;
    }
    assert_eq!(authority.report().status, "passed");
    if approval_control.mode == 26 && response["ok"] != true {
        let dir = evidence_directory("factory-propose-refusal");
        std::fs::copy(root.join("kernel.db"), dir.join("kernel.db")).unwrap();
        std::fs::write(
            dir.join("failure.json"),
            serde_json::to_vec(
                &json!({"response":response,"report":authority.report(),"proposal":proposal}),
            )
            .unwrap(),
        )
        .unwrap();
    }
    assert_eq!(response["ok"], true, "{response}");
    if matches!(approval_control.mode, 10 | 11)
        && audit_controls::after_propose(
            k,
            root,
            hub,
            handler,
            &reader,
            &basis,
            &authority,
            &caller,
            &proposal,
            &response,
            &policy,
            approval_control.mode,
        )
        .await
    {
        return None;
    }
    assert_eq!(
        handler
            .installed_patch_basis(target, &reader)
            .await
            .unwrap()
            .applied(),
        basis.applied(),
        "proposal is not receiver activation"
    );
    let promote = json!({"version":"0.1","op":"promote","correlation_id":promote_id,"coglet":target,"proposal_id":response["result"]["proposal_id"],"expected_generation":live});
    if approval_control.mode == 16 {
        policy_controls::overflow(
            k, root, handler, &reader, &basis, &operator, &peer, &authority, &caller, &promote,
        )
        .await;
        return None;
    }
    if approval_control
        .before_promote(
            k, root, handler, &reader, &basis, &operator, &peer, &authority, &caller, &promote,
        )
        .await
    {
        return None;
    }
    let response = wire::decode(
        &k.promotion_request_installed(
            caller,
            wire::encode(&promote).unwrap(),
            operator.installed_basis(&peer, handler).await.unwrap(),
            authority.clone(),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(response["ok"], true, "{response}");
    let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    let(operation,generation):(String,String)=db.query_row("SELECT operation_id,generation FROM promotion_signing_reservations WHERE request_id=?1",[&promote_id],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
    let generation: u64 = generation.parse().unwrap();
    assert!(generation > live);
    let sign = SignRequest {
        uid,
        operation_id: operation,
        delegation_id: recipe.delegation.id.clone(),
        base: Some(base.clone()),
        generation,
    };
    let snapshot = store
        .installed_promotion_snapshot(&sign.operation_id)
        .unwrap();
    let key_calls = candidate.signing_invocations();
    let signer = Arc::new(InstalledBoundary {
        root: root.to_path_buf(),
        key_calls,
        spare: Mutex::new(spare),
        candidate: Mutex::new(Some(candidate)),
        store: Mutex::new(Store::open(root.join("kernel.db")).unwrap()),
        authority: Authority::open(root.join("kernel.db")).unwrap(),
        sign: sign.clone(),
        delegation: recipe.delegation.clone(),
        key: executor.key.clone(),
        calls: AtomicUsize::new(0),
        approval_control: approval_control.clone(),
    });
    if approval_control
        .before_dispatch(
            k,
            root,
            handler,
            &reader,
            &basis,
            &authority,
            &sign,
            session,
            signer.clone(),
        )
        .await
    {
        return None;
    }
    // Dispatch owns the one-shot signing claim and sends the retained bytes to
    // the actual DeviceHandler. Queued is not an activation observation.
    let first = k
        .dispatch_promotion(
            target,
            &sign.operation_id,
            session.clone(),
            authority.clone(),
            signer.clone(),
        )
        .await;
    let mut result = if lost_ack {
        assert!(
            matches!(first, Err(coglet_hub::Error::Unavailable)),
            "lost receiver reply must remain uncertain: {first:?}"
        );
        // Same operation and exact retained bytes: dispatch queries the
        // receiver receipt instead of signing or transmitting another patch.
        k.dispatch_promotion(
            target,
            &sign.operation_id,
            session.clone(),
            authority.clone(),
            signer.clone(),
        )
        .await
        .unwrap()
    } else {
        if approval_control.mode == 26 && first.is_err() {
            let dir = evidence_directory("factory-dispatch-refusal");
            std::fs::copy(root.join("kernel.db"), dir.join("kernel.db")).unwrap();
            std::fs::write(dir.join("failure.json"), serde_json::to_vec(&json!({"error":format!("{first:?}"),"report":authority.report(),"proposal":proposal})).unwrap()).unwrap();
        }
        first.unwrap()
    };
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    while result["result"]["state"] == "queued" {
        assert!(tokio::time::Instant::now() < deadline, "{result}");
        tokio::task::yield_now().await;
        result = k
            .dispatch_promotion(
                target,
                &sign.operation_id,
                session.clone(),
                authority.clone(),
                signer.clone(),
            )
            .await
            .unwrap();
    }
    assert_eq!(result["type"], "reply", "{result}");
    assert_eq!(result["result"]["state"], "applied", "{result}");
    assert_eq!(signer.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        signer.key_calls.count(),
        2,
        "R3 issuer and router actual key calls"
    );
    let artifact = store
        .build_artifact(uid, &sign.operation_id)
        .unwrap()
        .expect("qualified installed R3 signed and atomically retained");
    if let Some(world) = world {
        std::fs::write(
            evidence_directory(world).join("patch.json"),
            &artifact.patch,
        )
        .unwrap();
    }
    if joined != 0 {
        retain_joined(
            root,
            joined,
            successor,
            &store,
            &authority,
            &corpus,
            Some(&artifact.patch),
        );
    }
    assert_eq!(artifact.signed["base"], base);
    assert_eq!(artifact.signed["generation"], generation);
    assert!(
        artifact.reproduction["native_evaluation"]
            .as_str()
            .unwrap()
            .starts_with("optimizer-native:")
    );
    let prepared = Patch::decode(&artifact.patch)
        .unwrap()
        .prepare(
            &hub.to_string(),
            target,
            &snapshot.snapshot().files,
            Some(&base),
            live,
            |files| coglet_proto::manage_code::validate_code(files, 64 * 1024 * 1024),
        )
        .unwrap();
    assert_eq!(
        super::hash(&hex::decode(&prepared.files()["bin/step.wasm"]).unwrap()),
        scope.wasm_sha256
    );
    let reopened = Store::open(root.join("kernel.db"))
        .unwrap()
        .build_artifact(uid, &sign.operation_id)
        .unwrap()
        .unwrap();
    assert_eq!(artifact, reopened);
    let installed = handler
        .installed_patch_basis(target, &reader)
        .await
        .unwrap();
    assert_ne!(installed.tree(), base);
    assert_eq!(
        installed.tree(),
        artifact.signed["revision"].as_str().unwrap()
    );
    assert_eq!(installed.applied_generation(), generation);
    assert_eq!(installed.files(), prepared.files());
    let applied = AppliedClient::new(AppliedBinding {
        socket: fixture.join("producer"),
        producer_uid: uid,
        principal: if ticket.is_some() {
            "m3-ticket"
        } else {
            "m3-consumer"
        }
        .into(),
        actor: reader.actor.clone(),
        target: target.clone(),
        ticket: reader.ticket.clone(),
        generation,
        commit: installed.tree().into(),
        executable_sha256: scope.wasm_sha256.clone(),
        router: hub.to_string(),
    })
    .unwrap()
    .attest()
    .await
    .unwrap();
    assert_eq!(applied.result(), installed.applied());
    assert_eq!(applied.result()["code"]["operation_id"], sign.operation_id);
    assert_eq!(
        applied.result()["code"]["scope"],
        if let Some(ticket) = &reader.ticket {
            json!({"actor":reader.actor,"ticket":ticket,"method":"manage.patch"})
        } else {
            json!({"actor":reader.actor,"method":"manage.patch"})
        }
    );
    // Unlike the coordinator's cached terminal retry below, this MUST traverse
    // encrypted transport and query the receiver under the original actor/ID.
    let receipt = session
        .request(json!({"method":"hub.receipt","target":target,
        "timeout_ms":2000,"correlation_id":"c2".repeat(16),
        "context":if let Some(ticket) = &reader.ticket { json!({"actor":reader.actor,"ticket":ticket}) } else { json!({"actor":reader.actor}) },"params":{"operation_id":sign.operation_id}}))
        .await
        .unwrap();
    assert_eq!(receipt["type"], "reply", "{receipt}");
    assert_eq!(receipt["result"], applied.result()["receipt"]);
    if let Some(world) = world {
        retain_world(
            world,
            root,
            &store,
            &authority,
            "applied",
            &json!({"applied":applied.result(),"receipt":receipt,"signed":artifact.signed,"reproduction":artifact.reproduction}),
        );
    }
    if approval_control.mode == 10 {
        retain_world(
            "audit/mode-10",
            root,
            &store,
            &authority,
            "applied",
            &json!({"applied":applied.result(),"receipt":receipt,"signed":artifact.signed,"reproduction":artifact.reproduction,"patch":hex::encode(&artifact.patch)}),
        );
    }
    // A freshly opened coordinator reconciles the same operation without a
    // second signing callback, and exact publication bytes remain unchanged.
    let recovered = Kernel::open(root, hub, Arc::new(|| Some(super::NOW))).unwrap();
    let retried = recovered
        .dispatch_promotion(
            target,
            &sign.operation_id,
            session.clone(),
            authority.clone(),
            signer.clone(),
        )
        .await
        .unwrap();
    assert_eq!(retried, result);
    assert_eq!(signer.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        signer.key_calls.count(),
        2,
        "R3 issuer and router actual key calls"
    );
    assert_eq!(
        store
            .build_artifact(uid, &sign.operation_id)
            .unwrap()
            .unwrap(),
        artifact
    );
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
    while Arc::strong_count(&signer) != 1 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "dispatch owner not quiescent"
        );
        tokio::task::yield_now().await;
    }
    // Reuse INITIAL protected profile/source, including its exact R3 tool
    // evidence. The later operator-r3 profile has different provenance bytes.
    // The separate lost-ack fixture deliberately starts from integer-WAT, not
    // an R3 LKG; it must not fabricate a reverse QualifiedBuild.
    if lost_ack || matches!(approval_control.mode, 10 | 11) {
        return None;
    }
    Some(HeldOperator {
        clock_source,
        operator,
        restore: restore.unwrap(),
        peer,
        _remote,
        _authority: authority.clone(),
        authority,
        operation: sign.operation_id,
        applied: installed.applied().clone(),
        builder: retained_builder,
        request,
        source,
        manifest,
        _initial_deploy: executor.clone(),
        files,
    })
}
#[allow(clippy::too_many_arguments)]
fn retain_joined(
    store_root: &Path,
    mode: u8,
    successor: bool,
    store: &Store,
    authority: &coglet_hub::build::operator::OperatorAuthority,
    corpus: &serde_json::Value,
    patch: Option<&[u8]>,
) {
    let root = PathBuf::from(
        std::env::var_os("COGLET_M3_EVIDENCE_DIR").expect("explicit native evidence directory"),
    );
    let dir = root.join(format!("rollback-{mode}"));
    std::fs::create_dir_all(&dir).unwrap();
    let raw = authority.report();

    // The exact authenticated evaluation ID selects this attempt, never first row.
    let id = raw.evidence_ref.strip_prefix("optimizer-native:").unwrap();
    // Store exposes evidence bytes, while its connection remains private.
    let db = rusqlite::Connection::open(store_root.join("kernel.db")).unwrap();
    let evaluation: Vec<u8> = db
        .query_row(
            "SELECT report FROM optimizer_native_evaluations_v1 WHERE id=?1",
            [id],
            |r| r.get(0),
        )
        .unwrap();
    let record = wire::decode(&evaluation).unwrap();
    assert!(
        record.get("scorecard").is_some(),
        "real native replay scorecard"
    );
    let _ = store;
    std::fs::write(dir.join(if successor { "native-B.json" } else { "native-A.json" }), serde_json::to_vec(&json!({"evaluation":record,"raw":hex::encode(evaluation),"corpus":corpus,"patch":patch.map(hex::encode)})).unwrap()).unwrap();
}
fn evidence_directory(world: &str) -> PathBuf {
    let dir = PathBuf::from(
        std::env::var_os("COGLET_M3_EVIDENCE_DIR")
            .expect("explicit native evidence retention directory"),
    )
    .join(world);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn retain_world(
    world: &str,
    root: &Path,
    store: &Store,
    authority: &coglet_hub::build::operator::OperatorAuthority,
    stage: &str,
    observed: &serde_json::Value,
) {
    let dir = evidence_directory(world);
    let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    let id = authority
        .report()
        .evidence_ref
        .strip_prefix("optimizer-native:")
        .unwrap();
    let raw: Vec<u8> = db
        .query_row(
            "SELECT report FROM optimizer_native_evaluations_v1 WHERE id=?1",
            [id],
            |r| r.get(0),
        )
        .unwrap();
    let record = wire::decode(&raw).unwrap();
    std::fs::write(dir.join("evaluation.cbor"), raw).unwrap();
    if record.get("acquisition").is_some() {
        for field in ["request_sha256", "report_sha256", "archive_sha256"] {
            let digest = record["acquisition"][field].as_str().unwrap();
            let bytes = store.build_evidence(digest).unwrap().unwrap();
            assert_eq!(super::hash(&bytes), digest);
            std::fs::write(dir.join(digest), bytes).unwrap();
        }
    }
    let audit: Vec<String> = db
        .prepare("SELECT record FROM audit ORDER BY rowid")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    std::fs::write(dir.join(format!("{stage}.json")), serde_json::to_vec(&json!({"observation":observed,"evaluation":record,"audit":audit,
        "limitation":"trusted-local in-process native world/receiver join; not native cold probation, restore, Mac or six-gate freeze"})).unwrap()).unwrap();
}

struct InstalledBoundary {
    root: PathBuf,
    key_calls: coglet_hub::build::SigningInvocations,
    spare: Mutex<Option<Candidate>>,
    candidate: Mutex<Option<Candidate>>,
    store: Mutex<Store>,
    authority: Authority,
    sign: SignRequest,
    delegation: Delegation,
    key: iroh::SecretKey,
    calls: AtomicUsize,
    approval_control: approval_controls::Control,
}
impl PromotionBoundary for InstalledBoundary {
    fn prepare(
        &self,
        binding: &GateBinding,
        generation: u64,
    ) -> coglet_hub::Result<BoundaryIntent> {
        assert_eq!(self.calls.fetch_add(1, Ordering::SeqCst), 0);
        assert_eq!(generation, self.sign.generation);
        assert_eq!(binding.base, self.sign.base);
        let mut store = self
            .store
            .lock()
            .map_err(|_| coglet_hub::Error::Unavailable)?;
        let retained = store.installed_promotion_snapshot(&self.sign.operation_id)?;

        if self.approval_control.mode == 6 {
            // Callback runs outside the Store writer. Independent revocation
            // commits here; the preissued candidate must refuse at key use.
            let db = rusqlite::Connection::open(self.root.join("kernel.db")).unwrap();
            coglet_hub::sqlite::busy_timeout(&db, std::time::Duration::ZERO).unwrap();
            assert_eq!(db.execute("UPDATE optimizer_authority_epochs_v1 SET generation='2' WHERE id='optimizer' AND generation='1'", []).unwrap(), 1);
        }
        let ticks = AtomicUsize::new(0);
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
                || {
                    if self.approval_control.mode == 7 && ticks.fetch_add(1, Ordering::SeqCst) == 6
                    {
                        let db = rusqlite::Connection::open(self.root.join("kernel.db")).unwrap();
                        coglet_hub::sqlite::busy_timeout(&db, std::time::Duration::ZERO).unwrap();
                        let error = db.execute_batch("BEGIN IMMEDIATE").unwrap_err();
                        assert!(matches!(error, rusqlite::Error::SqliteFailure(ref e, _) if e.code == rusqlite::ErrorCode::DatabaseBusy), "actual-key check must own the sole Store writer: {error}");
                        self.approval_control.clock.store(900, Ordering::SeqCst);
                    }
                    if self.approval_control.mode == 9 && ticks.fetch_add(1, Ordering::SeqCst) == 6 {
                        let db = rusqlite::Connection::open(self.root.join("kernel.db")).unwrap();
                        coglet_hub::sqlite::busy_timeout(&db, std::time::Duration::ZERO).unwrap();
                        assert!(db.execute_batch("BEGIN IMMEDIATE").is_err(), "actual-key sole writer");
                        self.approval_control.boot_changed.store(true, Ordering::SeqCst);
                    }
                    Some(super::NOW)
                },
            )?;
        Ok(BoundaryIntent {
            sha256: super::hash(&artifact.patch),
            patch: artifact.patch,
            base_files: retained.snapshot().files.clone(),
        })
    }
}
