//! Genuine installed R3 evaluation/activation -> cold healthy LKG -> changed
//! native successor -> threshold-equality failure -> Kernel-selected restore.
//! Trusted-local host scheduler injection, not adapter/world behavior or freeze.
use super::*;
#[path = "probation_controls.rs"]
mod probation_controls;
use coglet_hub::kernel::promotion::{
    BoundaryIntent, GateBinding, PromotionBoundary, PromotionCaller, RestoreSignOnce,
    RestoreSigningKey,
    durable_probation::{ProbationSupervisor, SupervisionDecision},
    local_applied::{AppliedBinding, AppliedClient},
    local_emergency::{EmergencyClient, RevokedLease, StopReconciliation},
    local_health::HealthClient,
};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

#[allow(clippy::too_many_arguments)]
pub async fn run(
    kernel: &Kernel,
    router_root: &Path,
    root: &Path,
    uid: u32,
    cold: DeviceHandler,
    retire_workers: impl FnOnce() + Send + 'static,
    first: operator_installed::HeldOperator,
    prepared: Option<operator_installed::PreparedInstalled>,
    executor: &Executor,
    router: &Endpoint,
    device_key: SecretKey,
    validator: &Path,
    mode: u8,
) {
    let target = &executor.recipes[0].target.coglet;
    let actor = format!("hub:{}", router.id());
    let reader = Scope {
        actor: actor.clone(),
        ticket: None,
    };
    let (peer, session, server) = connect(kernel, router, &cold, device_key.clone()).await;
    let initial_client = client(root, uid, &actor, target, &first.applied, router);
    enable(root, &actor, target, &initial_client).await;
    let emergency = EmergencyClient::new(emergency_native::binding(
        &root.join("producer"),
        uid,
        &actor,
        target,
    ))
    .unwrap();
    let mut probe = if matches!(mode, 21 | 22) {
        Some(probation_controls::NativeProbe::new(&cold, target, &reader).await)
    } else {
        None
    };
    let stale_attestation = initial_client.attest().await.unwrap();
    let stable = ProbationSupervisor::new(
        &first.operation,
        session.peer(),
        initial_client,
        emergency.clone(),
    )
    .unwrap();
    let began = kernel
        .begin_promotion_probation(&stable, first.authority.clone())
        .await
        .unwrap();
    if !matches!(began, SupervisionDecision::Observing) {
        retain(
            root,
            mode,
            "initial-begin-refusal",
            &json!({"decision":format!("{began:?}")}),
        );
        panic!("original initial probation begin refused: {began:?}");
    }
    if let Some(probe) = &mut probe {
        probe.step(&cold, target, 7, false);
    }
    if matches!(mode, 22 | 23) {
        probation_controls::failures(
            kernel,
            &stable,
            &cold,
            &session,
            &actor,
            target,
            router_root,
            &first.operation,
            mode,
            &mut probe,
        )
        .await;
        retain(
            root,
            mode,
            "counter-equality",
            &json!({"snapshot":probation_controls::snapshot(router_root, &first.operation),"journals":probe.as_ref().map(|p| &p.journals)}),
        );
        server.abort();
        let _ = server.await;
        peer.close().await;
        drop(session);
        drop(cold);
        tokio::task::spawn_blocking(retire_workers).await.unwrap();
        released(root).await;
        return;
    }
    if mode == 20 {
        tokio::time::sleep(Duration::from_millis(120)).await;
        let decision = kernel.check_promotion_probation(&stable).await.unwrap();
        assert!(matches!(decision, SupervisionDecision::RollbackRequired(_)));
        let db = rusqlite::Connection::open(router_root.join("kernel.db")).unwrap();
        let raw: Vec<u8> = db.query_row("SELECT snapshot FROM promotion_probation_history WHERE operation=?1 AND decision='rollback_required'", [&first.operation], |r| r.get(0)).unwrap();
        let snapshot: Value = serde_json::from_slice(&raw).unwrap();
        let reducer = &snapshot["reducer"];
        let number = |name: &str| reducer[name].as_str().unwrap().parse::<u64>().unwrap();
        assert!(number("last_now") >= number("started_at") + 100);
        assert!(
            number("last_now") < number("expires_at"),
            "timeout before expiry, not late completion"
        );
        assert_eq!(reducer["decision"], "Rollback");
        retain(
            root,
            mode,
            "timeout",
            &json!({"decision":format!("{decision:?}")}),
        );
        server.abort();
        let _ = server.await;
        peer.close().await;
        drop(session);
        drop(cold);
        tokio::task::spawn_blocking(retire_workers).await.unwrap();
        released(root).await;
        return;
    }
    let mut cadence = tokio::time::interval(Duration::from_millis(10));
    cadence.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut timings = Vec::new();
    loop {
        assert!(
            tokio::time::Instant::now() < deadline,
            "bounded healthy probation"
        );
        cadence.tick().await;
        let checking = std::time::Instant::now();
        let decision = kernel.check_promotion_probation(&stable).await;
        timings.push(checking.elapsed().as_micros());
        match decision {
            Ok(SupervisionDecision::Observing) => {
                if mode == 24 {
                    let snap = probation_controls::snapshot(router_root, &first.operation);
                    let r = &snap["reducer"];
                    let remaining = probation_controls::number(r, "expires_at")
                        .saturating_sub(probation_controls::number(r, "last_now"));
                    // A real authenticated check took 28-40ms in the retained
                    // missed-window failure, so a 25ms trigger could be skipped.
                    // Use half the ORIGINAL health timeout as injection lead;
                    // leave the other half for stop/observation/Store I/O. This
                    // changes no deadline, sample, counter or failure outcome.
                    let lead = r["limits"]["health_timeout_ms"].as_u64().unwrap() / 2;
                    if remaining <= lead {
                        probation_controls::stop(&session, &actor, target).await;
                        tokio::time::sleep(Duration::from_millis(remaining)).await;
                        let decision = kernel.check_promotion_probation(&stable).await.unwrap();
                        assert!(
                            matches!(decision, SupervisionDecision::RollbackRequired(_)),
                            "{decision:?}"
                        );
                        let snap = probation_controls::snapshot(router_root, &first.operation);
                        let r = &snap["reducer"];
                        assert!(
                            probation_controls::number(r, "last_now")
                                >= probation_controls::number(r, "expires_at")
                        );
                        assert_eq!(r["consecutive_failures"], "1");
                        assert_eq!(r["step_failures"], "0");
                        assert_eq!(r["budget_violations"], "0");
                        assert_eq!(r["last_sample"]["healthy"], false);
                        retain(root, mode, "unhealthy-at-completion", &snap);
                        server.abort();
                        let _ = server.await;
                        peer.close().await;
                        drop(session);
                        drop(cold);
                        tokio::task::spawn_blocking(retire_workers).await.unwrap();
                        released(root).await;
                        return;
                    }
                }
            }
            Ok(SupervisionDecision::Stable) => {
                if mode == 24 {
                    retain(
                        root,
                        mode,
                        "missed-unhealthy-window",
                        &json!({"check_micros":timings}),
                    );
                    panic!(
                        "unhealthy-at-completion injection window missed; no retry or fallthrough"
                    );
                }
                break;
            }
            other => {
                retain(
                    root,
                    mode,
                    "stable-refusal",
                    &json!({"decision":format!("{other:?}"),"check_micros":timings}),
                );
                panic!("healthy probation refused: {other:?}");
            }
        }
    }
    retain(root, mode, "stable", &first.applied);
    let db = rusqlite::Connection::open(router_root.join("kernel.db")).unwrap();
    let lkg: Vec<u8> = db
        .query_row(
            "SELECT files FROM promotion_lkg_snapshots WHERE operation=?1",
            [&first.operation],
            |r| r.get(0),
        )
        .unwrap();
    let lkg: BTreeMap<String, String> = serde_json::from_slice(&lkg).unwrap();
    assert_eq!(
        coglet_proto::manage_patch::code_tree_hash(&lkg).unwrap(),
        first.applied["commit"]
    );
    assert_eq!(
        hash(&hex::decode(&lkg["bin/step.wasm"]).unwrap()),
        first.applied["executable_sha256"]
    );
    if mode == 21 {
        let raw: Vec<u8> = db.query_row("SELECT snapshot FROM promotion_probation_history WHERE operation=?1 AND decision='stable'", [&first.operation], |r| r.get(0)).unwrap();
        let snapshot: Value = serde_json::from_slice(&raw).unwrap();
        let reducer = &snapshot["reducer"];
        let now: u64 = reducer["last_now"].as_str().unwrap().parse().unwrap();
        let expiry: u64 = reducer["expires_at"].as_str().unwrap().parse().unwrap();
        assert!(now >= expiry);
        assert_eq!(reducer["last_sample"]["at"], reducer["last_now"]);
        assert_eq!(reducer["last_sample"]["healthy"], true);
        for counter in ["attempted", "committed", "failed", "budget_exceeded"] {
            assert_eq!(
                snapshot["water"][counter],
                if matches!(counter, "attempted" | "committed") {
                    "1"
                } else {
                    "0"
                }
            );
        }
        let mut stale = first.applied.clone();
        stale["generation"] = json!(stale["generation"].as_u64().unwrap() - 1);
        assert!(
            client(root, uid, &actor, target, &stale, router)
                .attest()
                .await
                .is_err()
        );
        retain(
            root,
            mode,
            "healthy-and-stale",
            &json!({"healthy_applied":first.applied,"stale_generation_refused":true,"journals":probe.as_ref().map(|p| &p.journals)}),
        );
        server.abort();
        let _ = server.await;
        peer.close().await;
        drop(session);
        drop(cold);
        tokio::task::spawn_blocking(retire_workers).await.unwrap();
        released(root).await;
        return;
    }
    // Factory mode starts a NEW optimization turn only after A is stable. No B
    // attempt/authority exists before this point to reconstruct or renew. Keep
    // A's original live source; B gets one original evaluation and fixed expiry.
    // Other controls retain their pre-cold prepared B for continuity qualification.
    let prepared = if mode == 26 {
        assert!(prepared.is_none());
        operator_installed::prepare_joined(
            kernel,
            router_root,
            root,
            uid,
            &cold,
            executor,
            &session,
            &first,
            mode,
        )
        .await
    } else {
        prepared.expect("original pre-cold successor")
    };
    let mut second = operator_installed::activate_joined(
        kernel,
        router_root,
        root,
        uid,
        &cold,
        executor,
        &session,
        prepared,
        mode,
    )
    .await;
    let ticket = (mode == 26).then(|| "f2".repeat(16));
    let reader = Scope {
        actor: actor.clone(),
        ticket: ticket.clone(),
    };
    // Observe through A's REAL original attestation after B's applied generation.
    // The receiver must reject stale health, not merely a fabricated attest input.
    assert!(
        HealthClient::new(&stale_attestation)
            .observe()
            .await
            .is_err()
    );
    let fresh = client(root, uid, &actor, target, &second.applied, router)
        .attest()
        .await
        .unwrap();
    let current = HealthClient::new(&fresh).observe().await.unwrap();
    assert_eq!(current.result().counters().attempted, 0);
    assert_ne!(
        second.applied["executable_sha256"],
        first.applied["executable_sha256"]
    );
    assert!(
        second.applied["generation"].as_u64().unwrap()
            > first.applied["generation"].as_u64().unwrap()
    );
    let mut config = cold.config().clone();
    server.abort();
    let _ = server.await;
    peer.close().await;
    drop(session);
    drop(cold);
    tokio::task::spawn_blocking(retire_workers).await.unwrap();
    released(root).await;
    // A fresh receiver gets its own collision-free stop obligation. Never rearm A.
    config.profile = Some(
        serde_json::from_value({
            let mut profile = emergency_native::profile_with_stop(
                &root.join("producer"),
                uid,
                &actor,
                target,
                &"ee".repeat(16),
            );
            if let Some(ticket) = &ticket {
                let mut entry = profile["principals"][0].clone();
                entry["principal"] = json!("m3-ticket");
                entry["ticket"] = json!(ticket);
                entry["stop"]["ticket"] = json!(ticket);
                entry["stop"]["operation_id"] = json!("ec".repeat(16));
                profile["principals"].as_array_mut().unwrap().push(entry);
            }
            profile
        })
        .unwrap(),
    );
    let cold = DeviceHandler::new(
        config,
        Authority::open(root.join("device.db")).unwrap(),
        validator,
        Arc::new(|| Some(NOW)),
    )
    .unwrap();
    let listeners = cold
        .bind_producer_endpoint(tokio::runtime::Handle::current())
        .unwrap();
    cold.recover_running().await.unwrap();
    let workers = listeners.start_owned().unwrap();
    let (peer, session, server) = connect(kernel, router, &cold, device_key).await;
    // Reconcile A's actual original obligation; this stops the current receiver.
    assert!(
        matches!(emergency.reconcile_stop().await.unwrap(), StopReconciliation::Stopped { operation_id } if operation_id == "ef".repeat(16))
    );
    let start = session.request(json!({"method":"hub.start","target":target,"correlation_id":"e1".repeat(16),"timeout_ms":10000,"context":{"actor":actor},"params":{}})).await.unwrap();
    assert_eq!(start["result"]["state"], "applied", "{start}");
    let current_client = client(root, uid, &actor, target, &second.applied, router);
    enable(root, &actor, target, &current_client).await;
    second.attach_reverse(&cold).await;
    let mut binding = emergency_native::binding(&root.join("producer"), uid, &actor, target);
    binding.stop_operation_id = if ticket.is_some() { "ec" } else { "ee" }.repeat(16);
    if ticket.is_some() {
        binding.principal = "m3-ticket".into();
        binding.ticket = ticket.clone();
    }
    let failed = ProbationSupervisor::new(
        &second.operation,
        session.peer(),
        current_client.clone(),
        EmergencyClient::new(binding).unwrap(),
    )
    .unwrap();
    let basis = cold.installed_patch_basis(target, &reader).await.unwrap();
    let manifest: Value =
        serde_json::from_slice(&hex::decode(&basis.files()["manifest.json"]).unwrap()).unwrap();
    let cases: Value =
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
    let mut input = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]["inputs"]
        .clone();
    input["budgets"] = manifest["budgets"].clone();
    input["budgets"]["compute"] = json!(1);
    input["grants"] = json!([]);
    input["trace_id"] = basis.applied()["boundary"]["trace_id"].clone();
    let mut engine = coglet_runtime::NativeEngine::new(
        hex::decode(&basis.files()["bin/step.wasm"]).unwrap(),
        &input["budgets"],
        8_388_608,
        65_536,
    )
    .unwrap();
    let shared = cold.share_service(target).unwrap();
    // Compile/prepare before the one probation begin, never inside its health window.
    let began = kernel
        .begin_promotion_probation(&failed, second.authority.clone())
        .await
        .unwrap();
    if !matches!(began, SupervisionDecision::Observing) {
        retain(
            root,
            mode,
            "successor-begin-refusal",
            &json!({"decision":format!("{began:?}")}),
        );
        panic!("original successor probation begin refused: {began:?}");
    }
    let journal = {
        let mut service = shared.lock().unwrap();
        let now = service.supervised_now().unwrap();
        input["logical_time"] = json!(now);
        input["events"][0]["logical_time"] = json!(now);
        input["events"][0]["seq"] = json!(0);
        assert_eq!(service.queued(), 0);
        service.enqueue(input["events"][0].clone()).unwrap();
        let result = service.run_next(&input, &mut engine).unwrap().unwrap();
        assert_eq!(result["journal"]["status"], "aborted", "{result}");
        assert_eq!(result["journal"]["failure"]["kind"], "compute", "{result}");
        result["journal"].clone()
    };
    drop(shared);
    // Let the Kernel's authenticated observation be the counter oracle. An
    // extra applied+health round trip here consumes the original 100ms health
    // window before the Kernel can observe the injected compute failure.
    assert_eq!(manifest["budgets"]["compute"], 10000);
    // Exactly one failure equals the ORIGINAL policy's budget limit, below its
    // step/consecutive limits. No synthetic producer frame or elapsed clock edit.
    assert!(matches!(
        kernel.check_promotion_probation(&failed).await.unwrap(),
        SupervisionDecision::RollbackRequired(_)
    ));
    let snapshot: Vec<u8> = db.query_row("SELECT snapshot FROM promotion_probation_history WHERE operation=?1 AND decision='rollback_required'", [&second.operation], |r| r.get(0)).unwrap();
    let snapshot: Value = serde_json::from_slice(&snapshot).unwrap();
    assert_eq!(snapshot["water"]["budget_exceeded"], "1");
    assert_eq!(snapshot["water"]["failed"], "1");
    assert_eq!(snapshot["reducer"]["budget_violations"], "1");
    assert_eq!(snapshot["reducer"]["limits"]["max_budget_violations"], 1);
    assert_eq!(snapshot["reducer"]["step_failures"], "1");
    assert_eq!(snapshot["reducer"]["consecutive_failures"], "0");
    let health: Vec<u8> = db.query_row("SELECT health FROM promotion_probation_history WHERE operation=?1 AND decision='rollback_required'", [&second.operation], |r| r.get(0)).unwrap();
    let health: Value = serde_json::from_slice(&health).unwrap();
    assert_eq!(health["result"]["counters"]["budget_exceeded"], 1);
    assert_eq!(health["result"]["counters"]["failed"], 1);
    retain(
        root,
        mode,
        "threshold",
        &json!({"journal":journal,"applied":basis.applied()}),
    );
    let signer = Arc::new(RestoreBoundary {
        key: RestoreSigningKey::new(executor.key.clone()),
        hub: executor.key.public(),
        root: router_root.into(),
        mode,
        entered: AtomicUsize::new(0),
        committed: AtomicBool::new(false),
        refused: AtomicBool::new(false),
    });
    if mode == 4 {
        db.execute_batch("CREATE TRIGGER lose_joined_ack BEFORE INSERT ON promotion_dispatch_receipts WHEN EXISTS(SELECT 1 FROM promotion_restore_v1 WHERE operation=NEW.operation_id) BEGIN SELECT RAISE(ABORT,'joined lost ack custody'); END;").unwrap();
    }
    let caller = PromotionCaller {
        actor: actor.clone(),
        ticket: ticket.map(|ticket_id| coglet_hub::kernel::promotion::TicketLink {
            ticket_id,
            revision: 1,
            evidence_ref: "factory:native-completion".into(),
        }),
    };
    let authority = Arc::new(second.restore);
    let outcome = kernel
        .restore_retained_lkg(
            &failed,
            &cold,
            caller.clone(),
            session.clone(),
            authority.clone(),
            signer.clone(),
        )
        .await
        .unwrap();
    assert_eq!(outcome.revocation.lease(), RevokedLease::Revoked);
    assert!(matches!(
        outcome.stop,
        Ok(StopReconciliation::Stopped { .. })
    ));
    // The restore authority is moved ONCE into an Arc, retaining original custody.
    // No reconstruction or witness refresh is available for reconciliation.
    let final_evidence = finish(
        kernel,
        router_root,
        root,
        uid,
        target,
        &reader,
        &cold,
        &session,
        router,
        &failed,
        caller,
        signer.clone(),
        authority.clone(),
        outcome.restore,
        &first.applied,
        &lkg,
        mode,
    )
    .await;
    retain(root, mode, "final", &final_evidence);
    server.abort();
    let _ = server.await;
    peer.close().await;
    drop(session);
    drop(cold);
    tokio::task::spawn_blocking(move || workers.retire())
        .await
        .unwrap()
        .unwrap();
    released(root).await;
}

struct RestoreBoundary {
    key: RestoreSigningKey,
    hub: iroh::EndpointId,
    root: std::path::PathBuf,
    mode: u8,
    entered: AtomicUsize,
    committed: AtomicBool,
    refused: AtomicBool,
}
impl PromotionBoundary for RestoreBoundary {
    fn prepare(&self, _: &GateBinding, _: u64) -> coglet_hub::Result<BoundaryIntent> {
        Err(coglet_hub::Error::Denied)
    }
    fn prepare_restore(
        &self,
        binding: &GateBinding,
        _: u64,
        sign: RestoreSignOnce<'_>,
    ) -> coglet_hub::Result<()> {
        assert_eq!(self.entered.fetch_add(1, Ordering::SeqCst), 0);
        if self.mode == 2 || self.mode == 3 {
            let root = self.root.clone();
            let target = binding.coglet.clone();
            let hub = self.hub;
            let mode = self.mode;
            std::thread::spawn(move || {
                if mode == 2 {
                    Authority::open(root.join("kernel.db"))
                        .unwrap()
                        .revoke_delegation(hub, &target)
                        .unwrap();
                } else {
                    fault_policy(&root, &target);
                }
            })
            .join()
            .unwrap();
            self.committed.store(true, Ordering::SeqCst);
        }
        let result = sign(&self.key);
        if self.mode == 2 || self.mode == 3 {
            assert!(
                matches!(result, Err(coglet_hub::Error::Denied)),
                "{result:?}"
            );
            self.refused.store(true, Ordering::SeqCst);
        }
        result
    }
}

#[allow(clippy::too_many_arguments)]
async fn finish(
    kernel: &Kernel,
    router_root: &Path,
    _root: &Path,
    _uid: u32,
    target: &str,
    reader: &Scope,
    cold: &DeviceHandler,
    session: &coglet_proto::transport::Session,
    router: &Endpoint,
    failed: &ProbationSupervisor,
    caller: PromotionCaller,
    signer: Arc<RestoreBoundary>,
    authority: Arc<coglet_hub::build::operator::RetainedRestoreAuthority>,
    mut result: coglet_hub::Result<Value>,
    original: &Value,
    lkg: &BTreeMap<String, String>,
    mode: u8,
) -> Value {
    assert_eq!(signer.entered.load(Ordering::SeqCst), 1);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while Arc::strong_count(&signer) != 2 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "restore dispatch owner not quiescent"
        );
        tokio::task::yield_now().await;
    }
    let db = rusqlite::Connection::open(router_root.join("kernel.db")).unwrap();
    if mode == 2 || mode == 3 {
        assert!(result.is_err());
        assert!(signer.committed.load(Ordering::SeqCst));
        assert!(signer.refused.load(Ordering::SeqCst));
        assert_eq!(signer.key.invocations(), 0);
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM promotion_restore_signed_v1",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
        let reopened = Kernel::open(router_root, router.id(), Arc::new(|| Some(NOW))).unwrap();
        let retry = reopened
            .restore_retained_lkg(
                failed,
                cold,
                caller,
                session.clone(),
                authority,
                signer.clone(),
            )
            .await
            .unwrap();
        assert!(
            retry.restore.is_err(),
            "consumed claim must not sign on reopen"
        );
        assert_eq!(signer.key.invocations(), 0);
        assert_eq!(signer.entered.load(Ordering::SeqCst), 1);
        return json!({"key_invocations":0,"independent_mutation_committed":true,"checked_callback_refused":true,"reopen_refused":true});
    }
    if mode != 4 {
        while result.as_ref().unwrap()["result"]["state"] == "queued" {
            assert!(tokio::time::Instant::now() < deadline);
            result = kernel
                .restore_retained_lkg(
                    failed,
                    cold,
                    caller.clone(),
                    session.clone(),
                    authority.clone(),
                    signer.clone(),
                )
                .await
                .unwrap()
                .restore;
        }
    }
    assert_eq!(signer.key.invocations(), 1);
    if mode == 4 {
        assert!(result.is_err());
    } else {
        assert_eq!(result.unwrap()["result"]["state"], "applied");
    }
    let restored = loop {
        let b = cold.installed_patch_basis(target, reader).await.unwrap();
        if b.tree() == original["commit"] {
            break b;
        }
        assert!(tokio::time::Instant::now() < deadline);
        tokio::task::yield_now().await;
    };
    assert_eq!(restored.files(), lkg);
    assert_eq!(restored.tree(), original["commit"]);
    assert_eq!(
        restored.applied()["executable_sha256"],
        original["executable_sha256"]
    );
    assert!(restored.applied_generation() > original["generation"].as_u64().unwrap() + 1);
    let operation = restored.applied()["code"]["operation_id"].as_str().unwrap();
    let mut context = json!({"actor":reader.actor});
    if let Some(ticket) = &reader.ticket {
        context["ticket"] = json!(ticket);
    }
    let receipt = session.request(json!({"method":"hub.receipt","target":target,"correlation_id":"e2".repeat(16),"timeout_ms":2000,"context":context,"params":{"operation_id":operation}})).await.unwrap();
    assert_eq!(receipt["result"], restored.applied()["receipt"]);
    assert_eq!(restored.applied()["code"]["scope"], {
        let mut scope = json!({"actor":reader.actor,"method":"manage.patch"});
        if let Some(ticket) = &reader.ticket {
            scope["ticket"] = json!(ticket);
        }
        scope
    });
    let reopened = Kernel::open(router_root, router.id(), Arc::new(|| Some(NOW))).unwrap();
    if mode == 4 {
        db.execute_batch("DROP TRIGGER lose_joined_ack;").unwrap();
        let superseding = (restored.applied_generation() + 1).to_string();
        db.execute(
            "UPDATE promotion_state SET generation=?2,state='stable' WHERE target=?1",
            rusqlite::params![target, superseding],
        )
        .unwrap();
        db.execute(
            "DELETE FROM promotion_lkg_current WHERE target=?1",
            [target],
        )
        .unwrap();
        let retry = reopened
            .restore_retained_lkg(
                failed,
                cold,
                caller,
                session.clone(),
                authority,
                signer.clone(),
            )
            .await
            .unwrap();
        assert_eq!(retry.restore.unwrap()["result"]["state"], "applied");
        assert_eq!(
            db.query_row(
                "SELECT generation FROM promotion_state WHERE target=?1",
                [target],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            superseding
        );
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM promotion_restore_completed_v1",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
    } else {
        let retry = reopened
            .restore_retained_lkg(
                failed,
                cold,
                caller,
                session.clone(),
                authority,
                signer.clone(),
            )
            .await
            .unwrap();
        assert_eq!(retry.restore.unwrap()["result"]["state"], "applied");
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM promotion_restore_completed_v1",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            1
        );
    }
    assert_eq!(signer.key.invocations(), 1);
    assert_eq!(signer.entered.load(Ordering::SeqCst), 1);
    json!({"key_invocations":1,"applied":restored.applied(),"files":restored.files(),"receipt":receipt,"late_ack_supersession":mode == 4})
}

fn fault_policy(root: &Path, target: &str) {
    let mut db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    let (revision, bytes): (String, Vec<u8>) = tx.query_row("SELECT c.revision,p.document FROM policy_current c JOIN policy_revisions p ON p.target=c.target AND p.revision=c.revision WHERE c.target=?1", [target], |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
    let mut policy = coglet_proto::wire::decode(&bytes).unwrap();
    let next = "ee".repeat(16);
    policy["revision"] = json!(next);
    tx.execute(
        "INSERT INTO policy_revisions VALUES(?1,?2,?3,?4)",
        rusqlite::params![
            target,
            next,
            coglet_proto::wire::encode(&policy).unwrap(),
            revision
        ],
    )
    .unwrap();
    assert_eq!(
        tx.execute(
            "UPDATE policy_current SET revision=?2 WHERE target=?1",
            rusqlite::params![target, next]
        )
        .unwrap(),
        1
    );
    tx.commit().unwrap();
}

fn client(
    root: &Path,
    uid: u32,
    actor: &str,
    target: &str,
    applied: &Value,
    router: &Endpoint,
) -> AppliedClient {
    let ticket = applied["code"]["scope"]["ticket"]
        .as_str()
        .map(str::to_owned);
    AppliedClient::new(AppliedBinding {
        socket: root.join("producer"),
        producer_uid: uid,
        principal: if ticket.is_some() {
            "m3-ticket"
        } else {
            "m3-consumer"
        }
        .into(),
        actor: actor.into(),
        target: target.into(),
        ticket,
        generation: applied["generation"].as_u64().unwrap(),
        commit: applied["commit"].as_str().unwrap().into(),
        executable_sha256: applied["executable_sha256"].as_str().unwrap().into(),
        router: router.id().to_string(),
    })
    .unwrap()
}
async fn enable(root: &Path, actor: &str, target: &str, client: &AppliedClient) {
    let attested = client.attest().await.unwrap();
    let a = attested.result();
    let ticket = a["code"]["scope"]["ticket"].as_str();
    let reply = emergency_native::raw_scoped(&root.join("producer"), actor, target, if ticket.is_some() { "m3-ticket" } else { "m3-consumer" }, ticket, "enable_output_lease", json!({"generation":a["generation"],"commit":a["commit"],"executable_sha256":a["executable_sha256"],"daemon_instance":attested.daemon_instance()})).await;
    assert_eq!(reply["ok"], true, "{reply}");
}
async fn connect(
    kernel: &Kernel,
    router: &Endpoint,
    handler: &DeviceHandler,
    key: SecretKey,
) -> (
    LifecyclePeer,
    coglet_proto::transport::Session,
    tokio::task::JoinHandle<()>,
) {
    let endpoint = LifecyclePeer::bind(key).await.unwrap();
    let (peer, device_session, session) =
        LifecyclePeer::connect(endpoint, router, Arc::new(handler.clone()))
            .await
            .unwrap();
    let incoming = session.clone();
    let k = kernel.clone();
    let server = tokio::spawn(async move {
        let _ = incoming.serve(Arc::new(k)).await;
    });
    let reply = device_session.request(json!({"method":"hub.enroll","target":null,"correlation_id":"e0".repeat(16),"timeout_ms":10000,"params":{"invite":null,"offer":{"versions":["2.0"]}}})).await.unwrap();
    assert_eq!(reply["type"], "reply", "{reply}");
    (peer, session, server)
}
async fn released(root: &Path) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        if !std::fs::read_dir("/proc/self/fd")
            .unwrap()
            .filter_map(|e| std::fs::read_link(e.unwrap().path()).ok())
            .any(|p| p.starts_with(root.join("wal")))
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "receiver still owns WAL"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
fn retain(root: &Path, mode: u8, stage: &str, value: &Value) {
    let base = std::path::PathBuf::from(
        std::env::var_os("COGLET_M3_EVIDENCE_DIR").expect("explicit evidence directory"),
    );
    let dir = base.join(format!("rollback-{mode}"));
    std::fs::create_dir_all(&dir).unwrap();
    let db = rusqlite::Connection::open(root.join("router/kernel.db")).unwrap();
    let mut rows = Vec::new();
    for table in ["promotion_probation_history", "audit"] {
        let sql = if table == "audit" {
            "SELECT record FROM audit ORDER BY rowid"
        } else {
            "SELECT json_object('operation',operation,'decision',decision,'snapshot',CAST(snapshot AS TEXT),'health',CAST(health AS TEXT)) FROM promotion_probation_history ORDER BY sequence"
        };
        rows.push((
            table,
            db.prepare(sql)
                .unwrap()
                .query_map([], |r| r.get::<_, String>(0))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap(),
        ));
    }
    std::fs::write(dir.join(format!("{stage}.json")), serde_json::to_vec(&json!({"observation":value,"retained":rows,"limitation":"trusted-local native host scheduling; not adapter/world effects or six-gate freeze"})).unwrap()).unwrap();
}
