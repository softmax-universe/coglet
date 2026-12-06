//! Real commits use the authenticated surface and normal native scheduler.
//! Deliberate malformed-input/compute aborts use the direct installed host seam;
//! these failure controls do NOT establish surface-qualified failure injection.
use super::*;
use coglet_runtime::{NativeEngine, RuntimeService};
#[path = "world_surface.rs"]
mod surface;

async fn native_attempt(
    pilot: &mut Option<surface::Pilot>,
    service: &Arc<Mutex<RuntimeService>>,
    engine: &mut NativeEngine,
    context: &Value,
    target: &str,
    sequence: usize,
    payload: Value,
) -> Value {
    if payload["done"] == true
        && let Some(pilot) = pilot
    {
        return pilot.attempt(service, sequence, payload).await;
    }
    let mut service = service.lock().unwrap();
    let now = service.supervised_now().unwrap();
    let mut context = context.clone();
    context["logical_time"] = json!(now);
    service
        .enqueue(json!({"source":target,"seq":sequence,"logical_time":now,
        "kind":"sim.gridbot_state","payload":payload,
        "correlation_id":format!("{sequence:032x}")}))
        .unwrap();
    service
        .run_next(&context, engine)
        .unwrap()
        .expect("actual installed native guest entry")
}

fn require_decision(
    decision: SupervisionDecision,
    rollback: bool,
    db: &rusqlite::Connection,
    operation: &str,
) {
    let expected = if rollback {
        matches!(decision, SupervisionDecision::RollbackRequired(_))
    } else {
        matches!(decision, SupervisionDecision::Observing)
    };
    if !expected {
        // Terminal diagnostics only: never I/O in the measured healthy path.
        let row: (Option<Vec<u8>>,Option<Vec<u8>>) = db.query_row(
            "SELECT snapshot,health FROM promotion_probation_history WHERE operation=?1 ORDER BY sequence DESC LIMIT 1",
            [operation], |r|Ok((r.get(0)?,r.get(1)?))).unwrap();
        let decode =
            |raw: Option<Vec<u8>>| raw.map(|v| serde_json::from_slice::<Value>(&v).unwrap());
        let audit: String = db.query_row("SELECT record FROM audit WHERE json_extract(record,'$.operation_id')=?1 ORDER BY id DESC LIMIT 1",
            [operation], |r|r.get(0)).unwrap();
        panic!(
            "unexpected native decision {decision:?}; snapshot={:?}; health={:?}; audit={audit}",
            decode(row.0),
            decode(row.1)
        );
    }
}

type Embedding = (
    DeviceHandler,
    LifecyclePeer,
    coglet_proto::transport::Session,
    tokio::task::JoinHandle<()>,
    EmergencyClient,
);

pub(super) async fn cold_embedding(
    root: &Path,
    config: &Value,
    router: &Endpoint,
    kernel: &Kernel,
    target: &str,
    actor: &str,
) -> Embedding {
    assert_wal_unowned(root, target);
    let mut config = config.clone();
    let stop_id = "ee".repeat(16);
    config["profile"] = emergency_native::profile_with_stop(
        &root.join("producer"),
        unsafe { libc::geteuid() },
        actor,
        target,
        &stop_id,
    );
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
            adapter: Some(surface::adapter(root, target)),
            profile: Some(serde_json::from_value(config["profile"].clone()).unwrap()),
        },
        Authority::open(root.join("device.db")).unwrap(),
        Path::new(config["validator_path"].as_str().unwrap()),
        Arc::new(|| Some(NOW)),
    )
    .unwrap();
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
    assert_eq!(
        emergency(root, &config, &"ed".repeat(16))
            .reconcile_stop()
            .await
            .unwrap(),
        StopReconciliation::Stopped {
            operation_id: "ed".repeat(16)
        }
    );
    let started = session
        .request(json!({"method":"hub.start","target":target,
        "correlation_id":"f8".repeat(16),"timeout_ms":10000,
        "context":{"actor":actor},"params":{}}))
        .await
        .unwrap();
    assert_eq!(started["result"]["state"], "applied", "{started}");
    let basis = handler
        .installed_patch_basis(
            target,
            &Scope {
                actor: actor.into(),
                ticket: None,
            },
        )
        .await
        .unwrap();
    let attested = client(root, &config, basis.applied())
        .attest()
        .await
        .unwrap();
    let enabled = emergency_native::raw(
        &root.join("producer"),
        actor,
        target,
        "enable_output_lease",
        json!({"generation":basis.applied_generation(),"commit":basis.tree(),
        "executable_sha256":basis.applied()["executable_sha256"],
        "daemon_instance":attested.daemon_instance()}),
    )
    .await;
    assert_eq!(
        enabled["ok"], true,
        "fresh exclusive embedding, never gate rearm: {enabled}"
    );
    let stop = emergency(root, &config, &stop_id);
    (handler, endpoint, session, server, stop)
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn exercise(
    kernel: &Kernel,
    handler: &DeviceHandler,
    supervisor: &ProbationSupervisor,
    applied: &AppliedClient,
    files: &BTreeMap<String, String>,
    target: &str,
    db: &rusqlite::Connection,
    operation: &str,
    budget_failure: bool,
    authority: Arc<dyn coglet_hub::kernel::promotion::PromotionAuthority>,
) -> Value {
    let manifest: Value =
        serde_json::from_slice(&hex::decode(&files["manifest.json"]).unwrap()).unwrap();
    let schedule = &handler.config().targets[target]
        .native_schedule
        .as_ref()
        .unwrap();
    let attested = applied.attest().await.unwrap();
    // Code cuts choose their own successor trace, attested with the applied
    // boundary; the startup schedule's trace belongs to the old generation.
    let trace = attested.result()["boundary"]["trace_id"].as_str().unwrap();
    let context = json!({"trace_id":trace,"logical_time":0,
        "seed":1,"budgets":manifest["budgets"],"grants":[],"boundary":[]});
    let mut engine = NativeEngine::new(
        hex::decode(&files["bin/step.wasm"]).unwrap(),
        &manifest["budgets"],
        u32::try_from(schedule["runtime_bytes"].as_u64().unwrap()).unwrap(),
        u32::try_from(schedule["stack_bytes"].as_u64().unwrap()).unwrap(),
    )
    .unwrap();
    let service = handler
        .share_service(target)
        .expect("the actual installed coordinator");
    let first = HealthClient::new(&applied.attest().await.unwrap())
        .observe()
        .await
        .unwrap();
    assert_eq!(first.result().counters().failed, 0);
    assert_eq!(first.result().counters().budget_exceeded, 0);
    let mut pilot = if budget_failure {
        None
    } else {
        Some(surface::Pilot::connect(handler, target).await)
    };
    // Prepare the exact installed engine and surface before the single unchanged
    // probation deadline. This is not a fresh authority or a restarted window.
    let begun = kernel
        .begin_promotion_probation(supervisor, authority)
        .await;
    match begun {
        Ok(decision) => require_decision(decision, false, db, operation),
        Err(error) => {
            // Keep the original refusal; diagnostics never call begin a second
            // time, sample a replacement clock, or extend the original deadline.
            panic!("original native probation begin refused: {error:?}; operation={operation}");
        }
    }
    let mut journals = Vec::new();
    // First produce an actual committed no-op in this same installed generation.
    // No output grant is needed; this is a terminal event for the existing pilot.
    let result = native_attempt(
        &mut pilot,
        &service,
        &mut engine,
        &context,
        target,
        1,
        json!({"done":true}),
    )
    .await;
    assert_eq!(result["journal"]["status"], "committed", "{result}");
    journals.push(result);
    tokio::time::sleep(Duration::from_millis(10)).await;
    require_decision(
        kernel.check_promotion_probation(supervisor).await.unwrap(),
        false,
        db,
        operation,
    );
    let mut context = context;
    let failures = if budget_failure { 1 } else { 3 };
    if budget_failure {
        // The runtime explicitly permits tighter effective per-attempt budgets,
        // never larger than the installed declaration (execution.rs). This is a
        // real native metering abort, not altered policy or counter injection.
        context["budgets"]["compute"] = json!(1);
    }
    for failed in 1..=failures {
        let result = native_attempt(
            &mut pilot,
            &service,
            &mut engine,
            &context,
            target,
            journals.len() + 1,
            json!({}),
        )
        .await;
        assert_eq!(result["journal"]["status"], "aborted", "{result}");
        assert_eq!(
            result["journal"]["failure"]["kind"],
            if budget_failure {
                "compute"
            } else {
                "guest_return"
            },
            "{result}"
        );
        journals.push(result);
        tokio::time::sleep(Duration::from_millis(10)).await;
        let decision = kernel.check_promotion_probation(supervisor).await.unwrap();
        require_decision(decision, failed == failures, db, operation);
        if failed == 1 && !budget_failure {
            // A later real commit must not reset prior native failures. Keep
            // the original single window and cumulative threshold unchanged.
            let result = native_attempt(
                &mut pilot,
                &service,
                &mut engine,
                &context,
                target,
                journals.len() + 1,
                json!({"done":true}),
            )
            .await;
            assert_eq!(result["journal"]["status"], "committed", "{result}");
            journals.push(result);
            tokio::time::sleep(Duration::from_millis(10)).await;
            require_decision(
                kernel.check_promotion_probation(supervisor).await.unwrap(),
                false,
                db,
                operation,
            );
        }
    }
    let committed = if budget_failure { 1 } else { 2 };
    let (reason, snapshot, health): (String, Vec<u8>, Vec<u8>) = db.query_row(
        "SELECT json_extract(a.record,'$.reason'),h.snapshot,h.health FROM promotion_probation_history h JOIN audit a ON json_extract(a.record,'$.operation_id')=h.operation AND json_extract(a.record,'$.method')='operator.promotion_probation' WHERE h.operation=?1 ORDER BY h.sequence DESC,a.id DESC LIMIT 1",
        [operation], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(reason, "probation_limit");
    let snapshot: Value = serde_json::from_slice(&snapshot).unwrap();
    let health: Value = serde_json::from_slice(&health).unwrap();
    assert_eq!(snapshot["reducer"]["step_failures"], failures.to_string());
    assert_eq!(
        snapshot["reducer"]["budget_violations"],
        if budget_failure { "1" } else { "0" }
    );
    assert_eq!(health["result"]["counters"]["failed"], failures);
    assert_eq!(
        health["result"]["counters"]["attempted"],
        failures + committed
    );
    assert_eq!(health["result"]["counters"]["committed"], committed);
    assert_eq!(
        health["result"]["counters"]["budget_exceeded"],
        u64::from(budget_failure)
    );
    assert_eq!(health["result"]["output_lease_state"], "enabled");
    assert_eq!(health["result"]["lifecycle"], "running");
    assert_eq!(health["result"]["attempt_fence"], "clear");
    let mut query = db.prepare("SELECT snapshot,health FROM promotion_probation_history WHERE operation=?1 ORDER BY sequence").unwrap();
    let history: Vec<Value> = query
        .query_map([operation], |r| {
            let snapshot: Vec<u8> = r.get(0)?;
            let health: Vec<u8> = r.get(1)?;
            Ok(
                json!({"snapshot":serde_json::from_slice::<Value>(&snapshot).unwrap(),
            "health":serde_json::from_slice::<Value>(&health).unwrap()}),
            )
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let expected: &[[u64; 4]] = if budget_failure {
        &[[0, 0, 0, 0], [1, 1, 0, 0], [2, 1, 1, 1]]
    } else {
        &[
            [0, 0, 0, 0],
            [1, 1, 0, 0],
            [2, 1, 1, 0],
            [3, 2, 1, 0],
            [4, 2, 2, 0],
            [5, 2, 3, 0],
        ]
    };
    assert_eq!(history.len(), expected.len());
    for (row, expected) in history.iter().zip(expected) {
        for (field, expected) in ["attempted", "committed", "failed", "budget_exceeded"]
            .into_iter()
            .zip(expected)
        {
            assert_eq!(row["health"]["result"]["counters"][field], *expected);
            assert_eq!(row["snapshot"]["water"][field], expected.to_string());
        }
        assert_eq!(
            row["snapshot"]["reducer"]["consecutive_failures"], "0",
            "running enabled health is distinct from cumulative native step failures"
        );
    }
    eprintln!(
        "actual native failures reached exactly {failures}, budget_failure={budget_failure}; durable probation_limit, not revoked health"
    );
    json!({"reason":reason,"snapshot":snapshot,"health":health,"journals":journals,"history":history,
        "effective_budgets":context["budgets"],"declared_budgets":manifest["budgets"],
        "entry":if budget_failure {"direct shared installed RuntimeService; budget surface/scheduler gap retained"} else {"commits via UID-authenticated surface/native scheduler; guest-return failures via direct installed host seam"}})
}
