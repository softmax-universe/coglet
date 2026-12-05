//! Authentic retained-LKG restore after real healthy native probation. This
//! control uses revoked native health, NOT threshold-equality qualification.
use super::*;
use coglet_hub::build::operator::RetainedRestorePin;
use coglet_hub::build::{BuildRequest, Builder};
use coglet_hub::kernel::promotion::local_emergency::{RevokedLease, StopReconciliation};

#[allow(clippy::too_many_arguments)]
pub(super) async fn proof(
    root: &Path,
    config: &Value,
    router: &Endpoint,
    kernel: &Kernel,
    stable_builder: &Builder,
    stable_request: &BuildRequest,
    revision: &str,
    stable: &Value,
    stable_files: &BTreeMap<String, String>,
    key: &SecretKey,
) {
    assert_no_wal_handles(root);
    let uid = unsafe { libc::geteuid() };
    let target = config["grants"]["coglet"].as_str().unwrap();
    let actor = format!("hub:{}", router.id());
    let db = rusqlite::Connection::open(root.join("router/kernel.db")).unwrap();
    // The reversed executable is a permanent rejected control, never rerun to
    // green. The admitted successor is a different fully qualified executable.
    reject_reverse(root, config, stable, revision).await;
    let (build, _protected) =
        native::live_build_identity_variant("gridbot", target, config["device"].as_str().unwrap());
    let candidate = build.builder.compile(&build.request).unwrap();
    let qualified = candidate
        .optimizer_build(
            "repo:game",
            Some(stable["commit"].as_str().unwrap().into()),
            revision,
        )
        .unwrap();
    let scope = qualified.scope().clone();
    assert_ne!(scope.candidate, stable["commit"].as_str().unwrap());
    assert_ne!(
        scope.wasm_sha256,
        stable["executable_sha256"].as_str().unwrap(),
        "genuinely distinct compiled executable"
    );
    let suite = native::suite(native::deployment(), "gridbot", 1);
    let mut store = Store::open(root.join("router/kernel.db")).unwrap();
    let epoch = Arc::new(AuthorityEpoch::open(&mut store, "optimizer").unwrap());
    let anchor = std::time::Instant::now();
    let operator = Operator::new(
        OperatorPin {
            uid,
            actor: actor.clone(),
            scope: scope.clone(),
            replay: suite.pin().unwrap(),
            ticket: None,
            epoch: 1,
            expires_at_ms: 60_100,
        },
        ed25519_dalek::SigningKey::from_bytes(&[67; 32]).verifying_key(),
        epoch,
        Arc::new(move || Ok(100 + u64::try_from(anchor.elapsed().as_millis()).unwrap())),
    )
    .unwrap();
    let (peer, _other) = tokio::net::UnixStream::pair().unwrap();
    let authority = Arc::new(
        operator
            .evaluate_world(&mut store, &peer, qualified, suite, None)
            .unwrap(),
    );
    assert_eq!(authority.report().status, "passed");
    // Stock receiver has been retired/reaped by the parent. Rejoin the SAME
    // custody in-process, not concurrently with a second WAL owner or via RPC.
    let mut config = config.clone();
    let future_stop = "ed".repeat(16);
    config["profile"] = emergency_native::profile_with_stop(
        &root.join("producer"),
        uid,
        &actor,
        target,
        &future_stop,
    );
    // This explicit running embedding owns a single producer and the real
    // native execution schedule, after the stock receiver has been reaped.
    let handler = DeviceHandler::new(
        DeviceConfig {
            hub: router.id(),
            device: config["device"].as_str().unwrap().parse().unwrap(),
            wal_root: root.join("wal"),
            quarantine: root.join("device-quarantine"),
            catalog: config["catalog"].clone(),
            grants: config["grants"].clone(),
            kill_switch: Some(root.join("kill.json")),
            targets: serde_json::from_value(config["targets"].clone()).unwrap(),
            adapter: None,
            profile: Some(serde_json::from_value(config["profile"].clone()).unwrap()),
        },
        Authority::open(root.join("device.db")).unwrap(),
        Path::new(config["validator_path"].as_str().unwrap()),
        Arc::new(|| Some(NOW)),
    )
    .unwrap();
    let basis = operator.installed_basis(&peer, &handler).await.unwrap();
    assert_eq!(basis.applied(), stable);
    assert_eq!(basis.files(), stable_files);
    let producers = handler
        .bind_producer_endpoint(tokio::runtime::Handle::current())
        .unwrap();
    handler.recover_running().await.unwrap();
    producers.start().unwrap();
    let endpoint = LifecyclePeer::bind(SecretKey::from_bytes(
        &std::fs::read(root.join("device.key"))
            .unwrap()
            .try_into()
            .unwrap(),
    ))
    .await
    .unwrap();
    let (endpoint, device_session, session) =
        LifecyclePeer::connect(endpoint, router, Arc::new(handler.clone()))
            .await
            .unwrap();
    let incoming = session.clone();
    let k = kernel.clone();
    let server = tokio::spawn(async move {
        let _ = incoming.serve(Arc::new(k)).await;
    });
    let enrolled = device_session
        .request(json!({"method":"hub.enroll","target":null,
        "correlation_id":"f3".repeat(16),"timeout_ms":10000,
        "params":{"invite":null,"offer":{"versions":["2.0"]}}}))
        .await
        .unwrap();
    assert_eq!(enrolled["type"], "reply", "{enrolled}");
    let old_stop = emergency(root, &config, &"eb".repeat(16));
    assert_eq!(
        old_stop.reconcile_stop().await.unwrap(),
        StopReconciliation::Stopped {
            operation_id: "eb".repeat(16)
        }
    );
    let started = session
        .request(
            json!({"method":"hub.start","target":target,"correlation_id":"f4".repeat(16),
        "timeout_ms":10000,"context":{"actor":actor},"params":{}}),
        )
        .await
        .unwrap();
    assert_eq!(started["result"]["state"], "applied", "{started}");
    let stable_client = client(root, &config, stable);
    let before = stable_client.attest().await.unwrap();
    let enabled = emergency_native::raw(&root.join("producer"), &actor, target, "enable_output_lease",
        json!({"generation":stable["generation"],"commit":stable["commit"],
            "executable_sha256":stable["executable_sha256"],"daemon_instance":before.daemon_instance()})).await;
    assert_eq!(
        enabled["ok"], true,
        "fresh in-process receiver gate: {enabled}"
    );
    let caller = PromotionCaller {
        actor: actor.clone(),
        ticket: None,
    };
    let proposed = coglet_proto::wire::decode(&kernel.promotion_request(caller.clone(),
        coglet_proto::wire::encode(&json!({"version":"0.1","op":"propose","correlation_id":"f5".repeat(16),
            "coglet":target,"candidate":scope.candidate,"base":stable["commit"],"expected_generation":stable["generation"],
            "policy_revision":revision,"gates":authority.reports().collect::<Vec<_>>()})).unwrap(), authority.clone()).await.unwrap()).unwrap();
    assert_eq!(proposed["ok"], true, "{proposed}");
    let admitted = coglet_proto::wire::decode(&kernel.promotion_request_installed(caller.clone(),
        coglet_proto::wire::encode(&json!({"version":"0.1","op":"promote","correlation_id":"f6".repeat(16),
            "coglet":target,"proposal_id":proposed["result"]["proposal_id"],"expected_generation":stable["generation"]})).unwrap(),
        basis, authority.clone()).await.unwrap()).unwrap();
    assert_eq!(admitted["ok"], true, "{admitted}");
    let (operation, generation): (String,String) = db.query_row("SELECT operation_id,generation FROM promotion_signing_reservations WHERE request_id=?1",
        ["f6".repeat(16)], |r|Ok((r.get(0)?,r.get(1)?))).unwrap();
    let generation = generation.parse::<u64>().unwrap();
    let registration: String = db
        .query_row(
            "SELECT config FROM registry WHERE target=?1",
            [target],
            |r| r.get(0),
        )
        .unwrap();
    let registration: Value = serde_json::from_str(&registration).unwrap();
    let signer = Arc::new(Signer {
        root: root.join("router"),
        candidate: Mutex::new(Some(authority.qualify_installed(candidate).unwrap())),
        sign: SignRequest {
            uid,
            operation_id: operation.clone(),
            delegation_id: "fixture".into(),
            base: Some(stable["commit"].as_str().unwrap().into()),
            generation,
        },
        delegation: Delegation {
            id: "fixture".into(),
            signed: registration["delegation"].clone(),
        },
        key: key.clone(),
        calls: AtomicUsize::new(0),
    });
    let applied = kernel
        .dispatch_promotion(
            target,
            &operation,
            session.clone(),
            authority.clone(),
            signer.clone(),
        )
        .await
        .unwrap();
    assert_eq!(applied["result"]["state"], "applied", "{applied}");
    let reader = Scope {
        actor: actor.clone(),
        ticket: None,
    };
    let failed_basis = handler
        .installed_patch_basis(target, &reader)
        .await
        .unwrap();
    assert_eq!(failed_basis.tree(), scope.candidate);
    assert_eq!(failed_basis.applied_generation(), generation);
    let failed_client = client(root, &config, failed_basis.applied());
    let stop = emergency(root, &config, &future_stop);
    let supervisor =
        ProbationSupervisor::new(&operation, session.peer(), failed_client.clone(), stop).unwrap();
    assert!(matches!(
        kernel
            .begin_promotion_probation(&supervisor, authority.clone())
            .await
            .unwrap(),
        SupervisionDecision::RollbackRequired(_)
    ));
    // Build the historical stable source again through REAL pinned R3. The
    // rollback authority is fresh permission from this failed candidate's SAME
    // original Operator/clock; it is not a gate, arbitrary commit, or fixture.
    let stable_rebuild = stable_builder.compile(stable_request).unwrap();
    let stable_qualified = stable_rebuild
        .optimizer_build("repo:game", Some(scope.candidate.clone()), revision)
        .unwrap();
    assert_eq!(stable_qualified.files(), stable_files);
    let restore_authority = Arc::new(
        operator
            .retained_restore_authority(
                &store,
                &peer,
                RetainedRestorePin {
                    uid,
                    actor: actor.clone(),
                    scope: stable_qualified.scope().clone(),
                    ticket: None,
                    epoch: 1,
                    expires_at_ms: 60_100,
                },
                stable_qualified,
            )
            .unwrap(),
    );
    let restore_signer = Arc::new(RestoreSigner {
        root: root.join("router"),
        key: key.clone(),
        calls: AtomicUsize::new(0),
    });
    let outcome = kernel
        .restore_retained_lkg(
            &supervisor,
            &handler,
            caller.clone(),
            session.clone(),
            restore_authority.clone(),
            restore_signer.clone(),
        )
        .await
        .unwrap();
    assert_eq!(outcome.revocation.lease(), RevokedLease::Revoked);
    assert!(outcome.revocation.in_flight_drained());
    assert!(matches!(
        outcome.stop,
        Ok(StopReconciliation::Stopped { .. })
    ));
    let restored = outcome.restore.unwrap();
    assert_eq!(restored["result"]["state"], "applied", "{restored}");
    let basis = handler
        .installed_patch_basis(target, &reader)
        .await
        .unwrap();
    assert!(basis.applied_generation() > generation);
    assert_eq!(basis.tree(), stable["commit"].as_str().unwrap());
    assert_eq!(basis.files(), stable_files);
    assert_eq!(basis.applied()["code"]["patch"]["base"], scope.candidate);
    assert_eq!(basis.applied()["receipt"], restored["result"]);
    let actual = session.request(json!({"method":"hub.receipt","target":target,"correlation_id":"f7".repeat(16),"timeout_ms":10000,
        "context":{"actor":actor},"params":{"operation_id":restored["result"]["operation_id"]}})).await.unwrap();
    assert_eq!(actual["result"], restored["result"]);
    let restored_client = client(root, &config, basis.applied());
    let health = HealthClient::new(&restored_client.attest().await.unwrap())
        .observe()
        .await
        .unwrap();
    assert_eq!(
        health.result().output_lease_state,
        OutputLeaseState::Revoked
    );
    assert_eq!(signer.calls.load(Ordering::SeqCst), 1);
    assert_eq!(restore_signer.calls.load(Ordering::SeqCst), 1);
    super::super::world_installed::retain_evidence(
        "gridbot-authentic-restore",
        &store,
        &db,
        &proposed,
        Some(&actual),
        &authority.report().evidence_ref,
    );
    if let Some(evidence) = std::env::var_os("COGLET_M3_EVIDENCE_DIR") {
        let evidence = std::path::PathBuf::from(evidence).join("gridbot-authentic-restore");
        write(
            &evidence.join("restore.json"),
            &json!({"failed":failed_basis.applied(),"restored":basis.applied(),"receipt":actual,
            "stable_files":stable_files,"limitation":"revoked native health, NOT threshold-equality or full six-gate qualification"}),
        );
    }
    eprintln!(
        "authentic retained stable rebuild restored generation {} from failed generation {generation}; matching actual receipt, output remains revoked; threshold equality NOT claimed",
        basis.applied_generation()
    );
    server.abort();
    let _ = server.await;
    endpoint.close().await;
}

async fn reject_reverse(root: &Path, config: &Value, stable: &Value, revision: &str) {
    let uid = unsafe { libc::geteuid() };
    let target = config["grants"]["coglet"].as_str().unwrap();
    let actor = format!("hub:{}", config["hub"].as_str().unwrap());
    let db = rusqlite::Connection::open(root.join("router/kernel.db")).unwrap();
    let (build, _protected) =
        native::live_build_variant("gridbot", target, config["device"].as_str().unwrap(), true);
    let candidate = build.builder.compile(&build.request).unwrap();
    let qualified = candidate
        .optimizer_build(
            "repo:game",
            Some(stable["commit"].as_str().unwrap().into()),
            revision,
        )
        .unwrap();
    let scope = qualified.scope().clone();
    assert_ne!(scope.candidate, stable["commit"].as_str().unwrap());
    assert_ne!(
        scope.wasm_sha256,
        stable["executable_sha256"].as_str().unwrap(),
        "genuinely distinct compiled executable"
    );
    let suite = native::suite(native::deployment(), "gridbot", 1);
    let mut store = Store::open(root.join("router/kernel.db")).unwrap();
    let epoch = Arc::new(AuthorityEpoch::open(&mut store, "optimizer").unwrap());
    let anchor = std::time::Instant::now();
    let operator = Operator::new(
        OperatorPin {
            uid,
            actor: actor.clone(),
            scope: scope.clone(),
            replay: suite.pin().unwrap(),
            ticket: None,
            epoch: 1,
            expires_at_ms: 60_100,
        },
        ed25519_dalek::SigningKey::from_bytes(&[67; 32]).verifying_key(),
        epoch,
        Arc::new(move || Ok(100 + u64::try_from(anchor.elapsed().as_millis()).unwrap())),
    )
    .unwrap();
    let (peer, _other) = tokio::net::UnixStream::pair().unwrap();
    let authority = Arc::new(
        operator
            .evaluate_world(&mut store, &peer, qualified, suite, None)
            .unwrap(),
    );
    assert_eq!(authority.report().status, "rejected");
    super::super::world_installed::retain_evidence(
        "gridbot-reverse-rejected",
        &store,
        &db,
        &json!({"status":"rejected","no_proposal":true}),
        None,
        &authority.report().evidence_ref,
    );
    assert!(authority.qualify_installed(candidate).is_err());
}

struct RestoreSigner {
    root: std::path::PathBuf,
    key: SecretKey,
    calls: AtomicUsize,
}
impl PromotionBoundary for RestoreSigner {
    fn prepare(
        &self,
        binding: &GateBinding,
        generation: u64,
    ) -> coglet_hub::Result<BoundaryIntent> {
        assert_eq!(self.calls.fetch_add(1, Ordering::SeqCst), 0);
        let mut store = Store::open(self.root.join("kernel.db"))?;
        let retained = store.restore_signing_snapshot(&binding.coglet, generation)?;
        assert_eq!(
            binding.base.as_deref(),
            Some(
                coglet_proto::manage_patch::code_tree_hash(&retained.base_files)
                    .unwrap()
                    .as_str()
            )
        );
        let mut edits: Vec<Value> = retained
            .files
            .iter()
            .filter(|(p, b)| retained.base_files.get(*p) != Some(*b))
            .map(|(p, b)| json!({"path":p,"bytes":b}))
            .collect();
        edits.extend(
            retained
                .base_files
                .keys()
                .filter(|p| !retained.files.contains_key(*p))
                .map(|p| json!({"path":p})),
        );
        let mut value = json!({"revision":binding.candidate,"generation":generation,"base":binding.base,"files":edits,"signature":"0".repeat(128)});
        let patch = coglet_proto::manage_patch::Patch::from_value(value.clone()).unwrap();
        value["signature"] = json!(hex::encode(
            self.key
                .sign(
                    &patch
                        .preimage(&self.key.public().to_string(), &binding.coglet)
                        .unwrap()
                )
                .to_bytes()
        ));
        let patch = coglet_proto::wire::encode(&value).unwrap();
        Ok(BoundaryIntent {
            sha256: hash(&patch),
            patch,
            base_files: retained.base_files,
        })
    }
}
