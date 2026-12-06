//! Authentic retained-LKG restore after real native threshold equality.
//! Actual commits use authenticated surface/native scheduling. Deliberate step
//! and budget failure controls retain the direct installed host-seam limitation.
use super::*;
use coglet_hub::build::operator::RetainedRestorePin;
use coglet_hub::build::{BuildRequest, Builder};
use coglet_hub::kernel::promotion::local_emergency::{RevokedLease, StopReconciliation};
#[path = "world_threshold.rs"]
mod threshold;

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
    budget_failure: bool,
    evidence_clock: &coglet_hub::kernel::promotion::SupervisorEvidenceSession,
) {
    let uid = unsafe { libc::geteuid() };
    let target = config["grants"]["coglet"].as_str().unwrap();
    assert_wal_unowned(root, target);
    let actor = format!("hub:{}", router.id());
    let db = rusqlite::Connection::open(root.join("router/kernel.db")).unwrap();
    // The reversed executable is a permanent rejected control, never rerun to
    // green. The admitted successor is a different fully qualified executable.
    reject_reverse(root, config, stable, revision, evidence_clock).await;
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
    // A distinct candidate's fixed deadline, allocated BEFORE its one burn.
    // The original session/highwater/sticky faults are shared, not reset.
    let authority_expiry = evidence_clock
        .now_ms()
        .unwrap()
        .checked_add(60_000)
        .unwrap();
    let operator = Operator::new_with_supervisor_clock(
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
            expires_at_ms: authority_expiry,
        },
        ed25519_dalek::SigningKey::from_bytes(&[67; 32]).verifying_key(),
        epoch,
        evidence_clock,
    )
    .unwrap();
    let (peer, _other) = tokio::net::UnixStream::pair().unwrap();
    let mut authority = Arc::new(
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
    let temporary = stopped_handler(root, &config);
    let basis = operator.installed_basis(&peer, &temporary).await.unwrap();
    assert_eq!(basis.applied(), stable);
    assert_eq!(basis.files(), stable_files);
    let admission = Arc::new(
        temporary
            .admit_installed_patch(
                operator.installed_basis(&peer, &temporary).await.unwrap(),
                candidate.code_files().unwrap(),
            )
            .await
            .unwrap(),
    );
    Arc::get_mut(&mut authority)
        .unwrap()
        .attach_installed_manifest(admission.clone())
        .unwrap();
    // Real SAME-owner encrypted apply, before any cold receiver is launched.
    let device_key = SecretKey::from_bytes(
        &std::fs::read(root.join("device.key"))
            .unwrap()
            .try_into()
            .unwrap(),
    );
    let endpoint = LifecyclePeer::bind(device_key).await.unwrap();
    let (temporary_peer, device_session, session) =
        LifecyclePeer::connect(endpoint, router, Arc::new(temporary.clone()))
            .await
            .unwrap();
    let incoming = session.clone();
    let serving_kernel = kernel.clone();
    let temporary_server = tokio::spawn(async move {
        let _ = incoming.serve(Arc::new(serving_kernel)).await;
    });
    let enrolled = device_session
        .request(json!({"method":"hub.enroll","target":null,
        "correlation_id":"f4".repeat(16),"timeout_ms":1000,
        "params":{"offer":{"versions":["2.0"]},"invite":null}}))
        .await
        .unwrap();
    assert_eq!(enrolled["type"], "reply", "{enrolled}");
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
        store: Mutex::new(Store::open(root.join("router/kernel.db")).unwrap()),
        authority: Authority::open(root.join("router/kernel.db")).unwrap(),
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
    let mut applied = kernel
        .dispatch_promotion(
            target,
            &operation,
            session.clone(),
            authority.clone(),
            signer.clone(),
        )
        .await
        .unwrap();
    let receipt_deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while applied["result"]["state"] == "queued" {
        assert!(tokio::time::Instant::now() < receipt_deadline, "{applied}");
        tokio::task::yield_now().await;
        applied = kernel
            .dispatch_promotion(
                target,
                &operation,
                session.clone(),
                authority.clone(),
                signer.clone(),
            )
            .await
            .unwrap();
    }
    super::super::world_installed::retain_evidence(
        "gridbot-same-owner-successor",
        &store,
        &db,
        &proposed,
        Some(&applied),
        &authority.report().evidence_ref,
    );
    assert_eq!(applied["result"]["state"], "applied", "{applied}");
    assert!(admission.check_current_for_new_effect().await.is_err());
    temporary_server.abort();
    let _ = temporary_server.await;
    temporary_peer.close().await;
    drop(device_session);
    drop(session);
    drop(temporary);
    tokio::time::timeout(Duration::from_secs(2), async {
        while !admission.basis().original_receiver_retired() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_wal_unowned(root, target);
    write(&root.join("handoff-config.json"), &config);
    let mut daemon = ManagedDaemon::spawn(&mut command(root, "successor-dispatch")).unwrap();
    let (session, server) = connect(router, kernel, target, &actor).await;
    let failed_client = client(
        root,
        &config,
        &json!({"generation":generation,
        "commit":scope.candidate,"executable_sha256":scope.wasm_sha256}),
    );
    let dispatched_attestation = failed_client.attest().await.unwrap();
    assert_eq!(
        HealthClient::new(&dispatched_attestation)
            .observe()
            .await
            .unwrap()
            .result()
            .output_lease_state,
        OutputLeaseState::Closed
    );
    let old_stop = emergency(root, &config, &"eb".repeat(16));
    assert_eq!(
        old_stop.reconcile_stop().await.unwrap(),
        StopReconciliation::Stopped {
            operation_id: "eb".repeat(16)
        }
    );
    let started = session
        .request(json!({"method":"hub.start","target":target,
        "correlation_id":"e7".repeat(16),"timeout_ms":5000,"context":{"actor":actor},"params":{}}))
        .await
        .unwrap();
    assert_eq!(started["result"]["state"], "applied", "{started}");
    let first_enable = emergency_native::raw(&root.join("producer"), &actor, target, "enable_output_lease",
        json!({"generation":generation,"commit":scope.candidate,"executable_sha256":scope.wasm_sha256,
            "daemon_instance":dispatched_attestation.daemon_instance()})).await;
    assert_eq!(
        first_enable["ok"], true,
        "successor cold first enable: {first_enable}"
    );
    daemon
        .retire_for_restart(
            failed_client.clone(),
            session.peer(),
            emergency(root, &config, &future_stop),
        )
        .await
        .unwrap();
    server.abort();
    let _ = server.await;
    drop(daemon);
    assert_wal_unowned(root, target);
    let (handler, endpoint, session, server, stop) =
        threshold::cold_embedding(root, &config, router, kernel, target, &actor).await;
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
    let fresh = failed_client.attest().await.unwrap();
    assert_ne!(
        fresh.daemon_instance(),
        dispatched_attestation.daemon_instance()
    );
    assert_eq!(fresh.result(), dispatched_attestation.result());
    let supervisor =
        ProbationSupervisor::new(&operation, session.peer(), failed_client.clone(), stop).unwrap();
    let threshold_evidence = threshold::exercise(
        kernel,
        &handler,
        &supervisor,
        &failed_client,
        failed_basis.files(),
        target,
        &db,
        &operation,
        budget_failure,
        authority.clone(),
    )
    .await;
    if let Some(evidence) = std::env::var_os("COGLET_M3_EVIDENCE_DIR") {
        let destination =
            std::path::PathBuf::from(evidence).join("gridbot-threshold-before-restore");
        std::fs::create_dir_all(&destination).unwrap();
        write(&destination.join("threshold.json"), &threshold_evidence);
    }
    // Build the historical stable source again through REAL pinned R3. The
    // rollback authority is fresh permission from this failed candidate's SAME
    // original Operator/clock; it is not a gate, arbitrary commit, or fixture.
    let stable_rebuild = stable_builder.compile(stable_request).unwrap();
    let stable_qualified = stable_rebuild
        .optimizer_build("repo:game", Some(scope.candidate.clone()), revision)
        .unwrap();
    assert_eq!(stable_qualified.files(), stable_files);
    let mut restore_authority = Arc::new(
        operator
            .retained_restore_authority(
                &store,
                &peer,
                RetainedRestorePin {
                    uid,
                    actor: actor.clone(),
                    state_preservation: Some(coglet_hub::build::operator::PrivateStateReview {
                        scope: stable_qualified.scope().clone(),
                        evidence_ref: "fixture:asserted-state-review-not-production-proof".into(),
                        decision: coglet_hub::build::operator::PrivateStateDecision::PreserveSurvivingStateWithoutUndo,
                    }),
                    scope: stable_qualified.scope().clone(),
                    ticket: None,
                    epoch: 1,
                    expires_at_ms: authority_expiry,
                },
                stable_qualified,
            )
            .unwrap(),
    );
    assert!(
        operator.installed_basis(&peer, &handler).await.is_err(),
        "forward Operator remains pinned to its pre-promotion base; never repin it for restore"
    );
    let reverse_admission = Arc::new(
        handler
            .admit_installed_patch(
                restore_authority
                    .installed_basis(&peer, &handler)
                    .await
                    .unwrap(),
                stable_files.clone(),
            )
            .await
            .unwrap(),
    );
    Arc::get_mut(&mut restore_authority)
        .unwrap()
        .attach_installed_manifest(reverse_admission)
        .unwrap();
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
            "stable_files":stable_files,"threshold":threshold_evidence,
            "limitation":if budget_failure {"direct installed RuntimeService native budget control; NOT budget surface scheduling or full six-gate qualification"} else {"surface/native commits with direct-host step-failure equality; NOT surface-qualified failure injection or full six-gate qualification"}}),
        );
    }
    eprintln!(
        "authentic retained stable rebuild restored generation {} from failed generation {generation}; matching actual receipt, output remains revoked; actual native counter equality, budget_failure={budget_failure}",
        basis.applied_generation()
    );
    server.abort();
    let _ = server.await;
    endpoint.close().await;
}

async fn reject_reverse(
    root: &Path,
    config: &Value,
    stable: &Value,
    revision: &str,
    evidence_clock: &coglet_hub::kernel::promotion::SupervisorEvidenceSession,
) {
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
    // A distinct candidate's fixed deadline, allocated BEFORE its one burn.
    // The original session/highwater/sticky faults are shared, not reset.
    let authority_expiry = evidence_clock
        .now_ms()
        .unwrap()
        .checked_add(60_000)
        .unwrap();
    let operator = Operator::new_with_supervisor_clock(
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
            expires_at_ms: authority_expiry,
        },
        ed25519_dalek::SigningKey::from_bytes(&[67; 32]).verifying_key(),
        epoch,
        evidence_clock,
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
