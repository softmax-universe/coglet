//! Trusted-local in-process receiver basis -> authenticated Optimizer authority ->
//! reserved installed R3 publication -> real encrypted receiver activation.
//! Dev-only provisioning evidence; not hosted qualification or daemon restart.
use coglet_hub::{
    Kernel, Store,
    build::operator::{AuthorityEpoch, Operator, OperatorPin},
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
#[path = "../support/operator_native.rs"]
mod native;
#[path = "../support/world_native.rs"]
mod world_native;

// Trusted Optimizer owner independent of receiver lifetime; not report recovery
// or proof that probation has established LKG. Used by lifecycle seam controls.
#[allow(dead_code)]
pub struct HeldOperator {
    pub operator: Operator,
    pub restore: coglet_hub::build::operator::RetainedRestoreAuthority,
    pub peer: tokio::net::UnixStream,
    _remote: tokio::net::UnixStream,
    _authority: Arc<coglet_hub::build::operator::OperatorAuthority>,
    _initial_deploy: Executor,
    files: std::collections::BTreeMap<String, String>,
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
        k, root, fixture, uid, handler, executor, session, false, world,
    )
    .await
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
        k, root, fixture, uid, handler, executor, session, true, None,
    )
    .await;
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
) -> Option<HeldOperator> {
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
    let base = basis.tree().to_owned();
    let ticket = world.map(|_| coglet_hub::kernel::promotion::TicketLink {
        ticket_id: "f1".repeat(16),
        revision: 1,
        evidence_ref: "factory:native-completion".into(),
    });
    let reader = Scope {
        actor: actor.clone(),
        ticket: ticket.as_ref().map(|t| t.ticket_id.clone()),
    };
    if world.is_some() {
        for (path, peer) in [
            (root.join("kernel.db"), session.peer()),
            (fixture.join("device.db"), handler.config().hub),
        ] {
            let a = Authority::open(path).unwrap();
            for method in ["manage.patch", "hub.status", "hub.receipt"] {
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
    let original_source = std::fs::read(recipe.target.source_root.join("guest.wat")).unwrap();
    let original_manifest = std::fs::read(recipe.target.source_root.join("manifest.json")).unwrap();
    let source = "(module (memory (export \"memory\") 1 2) (func (export \"abi_alloc\") (param i32) (result i32) i32.const 0) (func (export \"handle\") (param i32 i32 i64 i64 i64) (result i32) f32.const nan:0x12345 f32.const 1 f32.add drop i32.const 0))";
    std::fs::write(recipe.target.source_root.join("guest.wat"), source).unwrap();
    let mut manifest: serde_json::Value = serde_json::from_slice(
        &std::fs::read(recipe.target.source_root.join("manifest.json")).unwrap(),
    )
    .unwrap();
    manifest["budgets"]["compute_mode"] = json!("wamr-2.4.3-fast-cumulative-v1");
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
    let builder = Builder::new_r3(recipe.target.clone(), profile, r3).unwrap();
    let request = BuildRequest {
        source_tree: super::source_tree(&recipe.target.source_root),
        profile_id: "operator-r3".into(),
    };
    let world_build = world.map(|w| world_native::live_build(w, target, &recipe.target.device));
    let (builder, request) = world_build
        .as_ref()
        .map_or((&builder, &request), |(f, _)| (&f.builder, &f.request));
    let candidate = builder.compile(request).unwrap();
    let revision = "a2".repeat(16);
    let qualified = candidate
        .optimizer_build("repo:fixture", Some(base.clone()), &revision)
        .unwrap();
    let scope = qualified.scope().clone();
    let admission = Arc::new(
        handler
            .admit_installed_patch(
                handler
                    .installed_patch_basis(target, &reader)
                    .await
                    .unwrap(),
                qualified.files().clone(),
            )
            .await
            .unwrap(),
    );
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
    let start = std::time::Instant::now();
    let world_clock = world.is_some();
    let operator = Operator::new(
        OperatorPin {
            uid,
            actor: actor.clone(),
            scope: scope.clone(),
            state_preservation: Some(coglet_hub::build::operator::PrivateStateReview {
                scope: scope.clone(), evidence_ref: "review:fixture-stateless".into(),
                decision: coglet_hub::build::operator::PrivateStateDecision::PreserveSurvivingStateWithoutUndo,
            }),
            replay: world_suite.as_ref().map_or_else(|| suite.pin().unwrap(), |s| s.pin().unwrap()),
            ticket: ticket.clone(),
            epoch: 1,
            expires_at_ms: if world_clock { 60_100 } else { 1000 },
        },
        SigningKey::from_bytes(&[67; 32]).verifying_key(),
        epoch,
        Arc::new(move || Ok(100 + if world_clock { u64::try_from(start.elapsed().as_millis()).map_err(|_| coglet_hub::Error::Denied)? } else { 0 })),
    )
    .unwrap();
    let (peer, _remote) = tokio::net::UnixStream::pair().unwrap();
    let mut authority = if let Some(suite) = world_suite {
        let pending = operator
            .evaluate_world_pending_factory(&mut store, &peer, qualified, suite)
            .unwrap();
        let proposal = json!({"version":"0.1","op":"propose","correlation_id":"c0".repeat(16),"coglet":target,"candidate":scope.candidate,"base":base,
            "expected_generation":live,"policy_revision":revision,"gates":pending.reports().collect::<Vec<_>>()});
        let certificate = coglet_hub::build::operator::sign_factory_result(
            &SigningKey::from_bytes(&[67; 32]),
            coglet_hub::build::operator::FactoryResult {
                ticket: ticket.clone().unwrap(),
                scope: scope.clone(),
                proposal_sha256: super::hash(&wire::encode(&proposal).unwrap()),
                epoch: 1,
                status: "done".into(),
                required: serde_json::from_value(json!([
                {"kind":"journal_replay","suite":"native-world-v1","max_age_ms":10000},
                {"kind":"headless_game","suite":"native-world-v1","max_age_ms":10000}]))
                .unwrap(),
                human_approval: false,
            },
        )
        .unwrap();
        let dir = evidence_directory(world.unwrap());
        std::fs::write(dir.join("factory.json"), &certificate).unwrap();
        std::fs::write(
            dir.join("proposal.json"),
            serde_json::to_vec(&proposal).unwrap(),
        )
        .unwrap();
        pending
            .with_factory_result(&proposal, &certificate)
            .unwrap()
    } else {
        operator
            .evaluate(&mut store, &peer, qualified, suite, None)
            .unwrap()
    };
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
    let mut policy = json!({"version":"0.1","status":"DRAFT","coglet":target,"revision":revision,"control_role":"application","human_approval":false,
        "gates":[{"kind":"journal_replay","suite":"native-replay-v1","max_age_ms":100}],
        "probation":{"window_ms":1000,"health_interval_ms":10,"health_timeout_ms":100,"max_consecutive_failures":2,"max_step_failures":3,"max_budget_violations":1}});
    if world.is_some() {
        policy["gates"] = json!([
            {"kind":"journal_replay","suite":"native-world-v1","max_age_ms":10000},
            {"kind":"headless_game","suite":"native-world-v1","max_age_ms":10000}]);
    }
    k.install_policy(wire::encode(&policy).unwrap(), None)
        .await
        .unwrap();
    let caller = PromotionCaller {
        actor,
        ticket: ticket.clone(),
    };
    let proposal = json!({"version":"0.1","op":"propose","correlation_id":"c0".repeat(16),"coglet":target,"candidate":scope.candidate,"base":base,
        "expected_generation":live,"policy_revision":revision,"gates":authority.reports().collect::<Vec<_>>()});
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
        std::fs::write(recipe.target.source_root.join("guest.wat"), original_source).unwrap();
        std::fs::write(
            recipe.target.source_root.join("manifest.json"),
            original_manifest,
        )
        .unwrap();
        return None;
    }
    assert_eq!(authority.report().status, "passed");
    let candidate = authority.qualify_installed(candidate).unwrap();
    assert_eq!(response["ok"], true, "{response}");
    assert_eq!(
        handler
            .installed_patch_basis(target, &reader)
            .await
            .unwrap()
            .applied(),
        basis.applied(),
        "proposal is not receiver activation"
    );
    let promote = json!({"version":"0.1","op":"promote","correlation_id":"c1".repeat(16),"coglet":target,"proposal_id":response["result"]["proposal_id"],"expected_generation":live});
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
    let(operation,generation):(String,String)=db.query_row("SELECT operation_id,generation FROM promotion_signing_reservations WHERE request_id=?1",["c1".repeat(16)],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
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
    let signer = Arc::new(InstalledBoundary {
        candidate: Mutex::new(Some(candidate)),
        root: root.into(),
        sign: sign.clone(),
        delegation: recipe.delegation.clone(),
        key: executor.key.clone(),
        calls: AtomicUsize::new(0),
    });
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
        principal: if world.is_some() {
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
        store
            .build_artifact(uid, &sign.operation_id)
            .unwrap()
            .unwrap(),
        artifact
    );
    std::fs::write(recipe.target.source_root.join("guest.wat"), original_source).unwrap();
    std::fs::write(
        recipe.target.source_root.join("manifest.json"),
        original_manifest,
    )
    .unwrap();
    // Reuse INITIAL protected profile/source, including its exact R3 tool
    // evidence. The later operator-r3 profile has different provenance bytes.
    // The separate lost-ack fixture deliberately starts from integer-WAT, not
    // an R3 LKG; it must not fabricate a reverse QualifiedBuild.
    if lost_ack {
        return None;
    }
    let rebuilt = Builder::new(recipe.target.clone(), recipe.profile.clone())
        .unwrap()
        .compile(&BuildRequest {
            source_tree: super::source_tree(&recipe.target.source_root),
            profile_id: "fixture".into(),
        })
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
            uid, actor: reader.actor, ticket, scope: reverse_scope.clone(),
            state_preservation: Some(coglet_hub::build::operator::PrivateStateReview {
                scope: reverse_scope, evidence_ref: "review:reverse-fixture-stateless".into(),
                decision: coglet_hub::build::operator::PrivateStateDecision::PreserveSurvivingStateWithoutUndo,
            }), epoch: 1, expires_at_ms: if world_clock { 60_100 } else { 1000 },
        }, rebuilt).unwrap();
    Some(HeldOperator {
        operator,
        restore,
        peer,
        _remote,
        _authority: authority,
        _initial_deploy: executor.clone(),
        files,
    })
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
    for field in ["request_sha256", "report_sha256", "archive_sha256"] {
        let digest = record["acquisition"][field].as_str().unwrap();
        let bytes = store.build_evidence(digest).unwrap().unwrap();
        assert_eq!(super::hash(&bytes), digest);
        std::fs::write(dir.join(digest), bytes).unwrap();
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
    candidate: Mutex<Option<Candidate>>,
    root: PathBuf,
    sign: SignRequest,
    delegation: Delegation,
    key: iroh::SecretKey,
    calls: AtomicUsize,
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
        let mut store = Store::open(self.root.join("kernel.db"))?;
        let retained = store.installed_promotion_snapshot(&self.sign.operation_id)?;
        let authority = Authority::open(self.root.join("kernel.db"))?;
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
                &authority,
                || Some(super::NOW),
            )?;
        Ok(BoundaryIntent {
            sha256: super::hash(&artifact.patch),
            patch: artifact.patch,
            base_files: retained.snapshot().files.clone(),
        })
    }
}
