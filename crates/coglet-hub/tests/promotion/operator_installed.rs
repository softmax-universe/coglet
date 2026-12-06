//! Trusted-local in-process receiver basis -> authenticated Optimizer authority ->
//! reserved installed R3 publication. No transport/apply/restart qualification.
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

pub async fn exercise(
    k: &Kernel,
    root: &Path,
    fixture: &Path,
    uid: u32,
    handler: &DeviceHandler,
    executor: &Executor,
    session: &coglet_proto::transport::Session,
) {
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
    let candidate = builder.compile(&request).unwrap();
    let revision = "a2".repeat(16);
    let qualified = candidate
        .optimizer_build("repo:fixture", Some(base.clone()), &revision)
        .unwrap();
    let scope = qualified.scope().clone();
    let episode = native::corpus(qualified.files());
    let suite = native::suite(&episode);
    let mut store = Store::open(root.join("kernel.db")).unwrap();
    let epoch = Arc::new(AuthorityEpoch::open(&mut store, "optimizer").unwrap());
    let operator = Operator::new(
        OperatorPin {
            uid,
            actor: actor.clone(),
            state_preservation: Some(coglet_hub::build::operator::PrivateStateReview {
                scope: scope.clone(),
                evidence_ref: "fixture:asserted-state-review-not-production-proof".into(),
                decision: coglet_hub::build::operator::PrivateStateDecision::PreserveSurvivingStateWithoutUndo,
            }),
            scope: scope.clone(),
            replay: suite.pin().unwrap(),
            ticket: None,
            epoch: 1,
            expires_at_ms: 1000,
        },
        SigningKey::from_bytes(&[67; 32]).verifying_key(),
        epoch,
        Arc::new(|| Ok(100)),
    )
    .unwrap();
    let (peer, _remote) = tokio::net::UnixStream::pair().unwrap();
    let authority = Arc::new(
        operator
            .evaluate(&mut store, &peer, qualified, suite, None)
            .unwrap(),
    );
    assert_eq!(authority.report().status, "passed");
    let candidate = authority.qualify_installed(candidate).unwrap();
    k.bind_policy_registry(target, "application", "repo:fixture")
        .await
        .unwrap();
    let policy = json!({"version":"0.1","status":"DRAFT","coglet":target,"revision":revision,"control_role":"application","human_approval":false,
        "gates":[{"kind":"journal_replay","suite":"native-replay-v1","max_age_ms":100}],
        "probation":{"window_ms":1000,"health_interval_ms":10,"health_timeout_ms":100,"max_consecutive_failures":2,"max_step_failures":3,"max_budget_violations":1}});
    k.install_policy(wire::encode(&policy).unwrap(), None)
        .await
        .unwrap();
    let caller = PromotionCaller {
        actor,
        ticket: None,
    };
    let proposal = json!({"version":"0.1","op":"propose","correlation_id":"c0".repeat(16),"coglet":target,"candidate":scope.candidate,"base":base,
        "expected_generation":live,"policy_revision":revision,"gates":[authority.report()]});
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
    assert_eq!(response["ok"], true, "{response}");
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
    let signer = Arc::new(PublicationOnly {
        candidate: Mutex::new(Some(candidate)),
        root: root.into(),
        sign: sign.clone(),
        delegation: recipe.delegation.clone(),
        key: executor.key.clone(),
        calls: AtomicUsize::new(0),
    });
    // Dispatch owns the real signing claim. The test-owned boundary deliberately
    // refuses transmission AFTER publication: successor activation belongs to B.
    assert!(
        k.dispatch_promotion(
            target,
            &sign.operation_id,
            session.clone(),
            authority,
            signer.clone()
        )
        .await
        .is_err()
    );
    assert_eq!(signer.calls.load(Ordering::SeqCst), 1);
    let artifact = store
        .build_artifact(uid, &sign.operation_id)
        .unwrap()
        .expect("qualified installed R3 signed and atomically retained");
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
    assert_eq!(
        handler
            .installed_patch_basis(target, &reader)
            .await
            .unwrap()
            .tree(),
        base,
        "no transmitted or applied outcome is fabricated"
    );
    std::fs::write(recipe.target.source_root.join("guest.wat"), original_source).unwrap();
    std::fs::write(
        recipe.target.source_root.join("manifest.json"),
        original_manifest,
    )
    .unwrap();
}
struct PublicationOnly {
    candidate: Mutex<Option<Candidate>>,
    root: PathBuf,
    sign: SignRequest,
    delegation: Delegation,
    key: iroh::SecretKey,
    calls: AtomicUsize,
}
impl PromotionBoundary for PublicationOnly {
    fn prepare(
        &self,
        binding: &GateBinding,
        generation: u64,
    ) -> coglet_hub::Result<BoundaryIntent> {
        assert_eq!(self.calls.fetch_add(1, Ordering::SeqCst), 0);
        assert_eq!(generation, self.sign.generation);
        assert_eq!(binding.base, self.sign.base);
        let mut store = Store::open(self.root.join("kernel.db"))?;
        let authority = Authority::open(self.root.join("kernel.db"))?;
        self.candidate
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
        Err(coglet_hub::Error::Denied)
    }
}
