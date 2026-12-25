use super::inbox_admission::cbor_files_size;
use super::*;

fn setup() -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
    cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone()
}

fn event(n: u64) -> Value {
    json!({"source":format!("hub:{}", "1".repeat(64)),"kind":"test.message","seq":n,
        "logical_time":10,"payload":{"text":"x".repeat(60 * 1024)},"correlation_id":format!("{n:032x}")})
}

fn stage(state: &mut ServiceState, n: u64) -> Result<()> {
    RuntimeService::stage_inbox(
        state,
        event(n),
        10,
        "hub.inbox",
        &format!("hub:{}", "1".repeat(64)),
        &json!(format!("{n:032x}")),
    )
}

struct RejectedCalls;
impl Engine for RejectedCalls {
    fn execute(&mut self, _: &Value, host: &mut StepHost) -> Result<EngineReport> {
        while host.import("log", &[]).is_ok() {}
        Ok(EngineReport {
            usage: json!({"compute":1,"memory_pages":1,"host_bytes":0,"wall_time_us":1}),
            failure: Some(
                json!({"kind":"host_bytes","error":{"code":"resource_exhausted",
                "message":"host call diagnostics","retryable":false}}),
            ),
        })
    }
}

struct OversizedWrite;
impl Engine for OversizedWrite {
    fn execute(&mut self, _: &Value, host: &mut StepHost) -> Result<EngineReport> {
        host.guest_write("/data/oversized", &vec![0xa5; 9 * 1024 * 1024])?;
        Ok(EngineReport {
            usage: json!({"compute":1,"memory_pages":1,"host_bytes":0,"wall_time_us":1}),
            failure: None,
        })
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Commit,
    Rejected,
    Oversized,
}

fn burst(receiver: bool, rejected: bool) {
    let mode = if rejected {
        Mode::Rejected
    } else {
        Mode::Commit
    };
    burst_with(receiver, mode, 65_536, 0);
}

fn burst_with(receiver: bool, mode: Mode, host_bytes: u64, wasm_hex_len: usize) {
    let rejected = mode == Mode::Rejected;
    let mut setup = setup();
    setup["manifest"]["budgets"]["max_events"] = json!(512);
    setup["manifest"]["budgets"]["host_bytes"] = json!(host_bytes);
    if wasm_hex_len > 0 {
        let wasm_hex = "ab".repeat(wasm_hex_len / 2);
        let raw = hex::decode(
            setup["initial_files"]["/code/build/provenance.cbor"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        let mut provenance = crate::profile_codec::decode_build_record(&raw).unwrap();
        provenance["rewritten_sha256"] = json!(digest(&hex::decode(&wasm_hex).unwrap()));
        setup["initial_files"]["/code/build/provenance.cbor"] =
            json!(hex::encode(cbor(&provenance).unwrap()));
        setup["initial_files"]["/code/bin/step.wasm"] = json!(wasm_hex);
    }
    let dir = tempfile::tempdir().unwrap();
    let mut service = RuntimeService::open(&dir.path().join("state.wal"), &setup, 512).unwrap();
    let mut accepted = 0;
    for n in 0..100 {
        let before = serde_json::to_value(&service.state).unwrap();
        let result = if receiver {
            RuntimeService::receiver_stage(
                &mut service.state,
                &json!({
                "method":"hub.inbox","target":setup["manifest"]["id"],"correlation_id":format!("{n:032x}"),
                "params":{"actor":event(n)["source"],"message":{"id":format!("{n:032x}"),"sender":event(n)["source"],"event":event(n)}}}),
            )
        } else {
            stage(&mut service.state, n)
        };
        if let Err(error) = result {
            assert!(error.contains("resource_exhausted"), "{error}");
            assert_eq!(serde_json::to_value(&service.state).unwrap(), before);
            break;
        }
        accepted += 1;
    }
    assert!((1..100).contains(&accepted), "accepted {accepted}");
    service
        .store
        .commit(&serde_json::to_value(&service.state).unwrap(), None)
        .unwrap();
    let mut context = setup["inputs"].clone();
    context["budgets"]["max_events"] = json!(512);
    context["budgets"]["host_bytes"] = json!(host_bytes);
    let result = if rejected {
        service.run_next(&context, &mut RejectedCalls)
    } else if mode == Mode::Oversized {
        service.run_next(&context, &mut OversizedWrite)
    } else {
        service.run_next(
            &context,
            &mut MockEngine::new(setup["guest_script"].clone()),
        )
    }
    .unwrap()
    .unwrap();
    assert_eq!(
        result["journal"]["status"],
        if mode == Mode::Commit {
            "committed"
        } else {
            "aborted"
        }
    );
    if rejected {
        let calls = &result["journal"]["calls"];
        assert!(!calls.as_array().unwrap().is_empty());
        assert!(crate::cbor_size(calls).unwrap() <= 4 * 1024 * 1024);
    }
    if mode == Mode::Oversized {
        assert_eq!(result["journal"]["failure"]["kind"], "host_bytes");
        assert!(result["journal"]["output_files"] == result["journal"]["input_files"]);
    }
    assert_eq!(
        result["journal"]["events"].as_array().unwrap().len(),
        accepted
    );
    assert!(service.state.runtime.unresolved_attempt.is_none());
    assert!(service.state.staged_boundary.is_none());
    assert!(
        service
            .run_next(
                &context,
                &mut MockEngine::new(setup["guest_script"].clone())
            )
            .unwrap()
            .is_none()
    );
}

#[test]
fn staged_inbox_capacity_leaves_next_step_committable() {
    burst(false, false);
}

#[cfg(feature = "device")]
#[test]
fn receiver_inbox_capacity_leaves_next_step_committable() {
    burst(true, false);
}
#[test]
fn rejected_zero_byte_calls_at_capacity_leave_no_unresolved_attempt() {
    burst(false, true);
}

#[test]
fn pending_surface_outcome_consumes_reserved_capacity() {
    let mut setup = setup();
    setup["manifest"]["budgets"]["max_events"] = json!(512);
    let dir = tempfile::tempdir().unwrap();
    let mut service = RuntimeService::open(&dir.path().join("state.wal"), &setup, 512).unwrap();
    let owner = setup["manifest"]["id"].as_str().unwrap();
    let surface = format!("surface:{}", "b".repeat(64));
    let id = "4".repeat(32);
    let action = json!({"coglet":owner,"id":id,"capability":"expression.set",
        "args":{"channel":"face","value":{}},"deadline":5000,"correlation_id":id});
    let mut session = crate::SurfaceSession::new(
        crate::SurfaceBinding::new(surface.clone(), vec![owner.to_owned()]).unwrap(),
    );
    for (kind, body) in [
        (
            "hello",
            json!({"surface":surface,"offer":{"versions":["0.1"]},"clock":1000,"correlation_id":"1".repeat(32)}),
        ),
        (
            "capabilities",
            json!({"revision":1,"clock":1000,"entries":[],"correlation_id":"2".repeat(32)}),
        ),
        (
            "grants",
            json!({"epoch":1,"entries":[],"correlation_id":"3".repeat(32)}),
        ),
    ] {
        assert_eq!(
            session.send(&cbor(&json!({"type":kind,"body":body})).unwrap(), 0),
            0
        );
    }
    service
        .state
        .runtime
        .pending_actions
        .insert(id.clone(), action.clone());
    service
        .state
        .runtime
        .ledger
        .entry("actions".into())
        .or_default()
        .insert(id.clone());
    service.state.dispatches.insert(
        id.clone(),
        dispatch::Dispatch {
            intent: action.clone(),
            surface: surface.clone(),
            browser_work: None,
            browser_origin: None,
            envelope_hex: hex::encode(
                cbor(&json!({"type":"act","body":{"grant_epoch":1,"action":action}})).unwrap(),
            ),
            prepared_at: 0,
            terminal_at: None,
            accept: Some(json!({"id":id,"correlation_id":id,"accepted":true})),
            outcome: None,
            stopped: false,
            retention_retired_at: None,
        },
    );
    let mut accepted = 0;
    for n in 0..100 {
        match stage(&mut service.state, n) {
            Ok(()) => accepted += 1,
            Err(e) => {
                assert!(e.contains("resource_exhausted"), "{e}");
                break;
            }
        }
    }
    assert!(accepted < 100);
    // Even when the conservative reserve leaves no room for another external
    // row, the already-authorized terminal receipt must remain admissible.
    let outcome = json!({"source":surface,"kind":"action.outcome","seq":1,"logical_time":1000,"correlation_id":id,
        "payload":{"id":id,"correlation_id":id,"status":"failed","error":{"code":"unavailable","message":"offline","retryable":false}}});
    assert!(
        service
            .record_surface_outcome(&session, &outcome, 1000)
            .unwrap()
    );
    let mut context = setup["inputs"].clone();
    context["logical_time"] = json!(1000);
    context["budgets"]["max_events"] = json!(512);
    let result = service
        .run_next(
            &context,
            &mut MockEngine::new(setup["guest_script"].clone()),
        )
        .unwrap()
        .unwrap();
    assert_eq!(result["journal"]["status"], "committed");
    assert_eq!(
        result["journal"]["events"].as_array().unwrap().len(),
        accepted + 1
    );
    assert!(service.state.runtime.pending_actions.is_empty());
    assert!(service.state.runtime.unresolved_attempt.is_none());
}

#[test]
fn cbor_files_size_matches_cbor_encoding_at_header_thresholds() {
    for len in [0usize, 23, 24, 255, 256, 65_535, 65_536] {
        let files = BTreeMap::from([("k".repeat(len.max(1)), "0".repeat(len))]);
        assert_eq!(
            cbor_files_size(&files),
            crate::cbor_size(&json!(files)).unwrap(),
            "{len}"
        );
    }
    let many: BTreeMap<String, String> = (0..24).map(|n| (format!("/{n}"), "00".into())).collect();
    assert_eq!(
        cbor_files_size(&many),
        crate::cbor_size(&json!(many)).unwrap()
    );
    assert_eq!(
        cbor_files_size(&BTreeMap::new()),
        crate::cbor_size(&json!({})).unwrap()
    );
}

const WASM_3_MIB: usize = 3 * 1024 * 1024;

#[test]
fn large_host_bytes_guest_admits_staged_inbox_and_commits() {
    burst_with(false, Mode::Commit, 16_000_000, WASM_3_MIB);
}

#[cfg(feature = "device")]
#[test]
fn large_host_bytes_guest_admits_receiver_inbox_and_commits() {
    burst_with(true, Mode::Commit, 16_000_000, WASM_3_MIB);
}

#[test]
fn large_host_bytes_rejected_calls_are_bounded_and_abort_cleanly() {
    burst_with(false, Mode::Rejected, 16_000_000, WASM_3_MIB);
}

#[test]
fn oversized_step_output_aborts_deterministically_at_capacity() {
    burst_with(false, Mode::Oversized, 64_000_000, WASM_3_MIB);
}

/// Stage hub rows until not even a tiny one is admitted.
pub(super) fn fill(state: &mut ServiceState, now: u64) {
    let mut n = 0;
    for size in [60 * 1024, 1] {
        loop {
            let mut row = event(n);
            row["payload"]["text"] = json!("x".repeat(size));
            n += 1;
            assert!(n < 400, "inbox never filled");
            match RuntimeService::stage_inbox(
                state,
                row,
                now,
                "hub.inbox",
                &format!("hub:{}", "1".repeat(64)),
                &json!(format!("{n:032x}")),
            ) {
                Ok(()) => {}
                Err(error) => {
                    assert!(error.contains("resource_exhausted"), "{error}");
                    break;
                }
            }
        }
    }
}

/// A surface receipt refused by a full inbox is held, then admitted after a step.
fn receipt_waits_for_drain(accepted: bool, over_socket: bool) {
    let mut setup = setup();
    setup["manifest"]["budgets"]["max_events"] = json!(512);
    let dir = tempfile::tempdir().unwrap();
    let mut service = RuntimeService::open(&dir.path().join("state.wal"), &setup, 512).unwrap();
    let owner = setup["manifest"]["id"].as_str().unwrap().to_owned();
    let surface = format!("surface:{}", "b".repeat(64));
    let id = "4".repeat(32);
    fill(&mut service.state, 10);
    // The transport reads the supervised clock, which needs an anchor before
    // any dispatch exists.
    #[cfg(all(unix, feature = "native-engine"))]
    if over_socket {
        service.test_clock_sample = Some(std::sync::Arc::new(|| Ok(("capacity".into(), 0))));
        service.supervised_now().unwrap();
    }
    // Added after the fill, so no capacity was reserved for this receipt: the
    // room is gone, as after earlier large receipts.
    let action = json!({"coglet":owner,"id":id,"capability":"expression.set",
        "args":{"channel":"face","value":{}},"deadline":5000,"correlation_id":id});
    service
        .state
        .runtime
        .pending_actions
        .insert(id.clone(), action.clone());
    service
        .state
        .runtime
        .ledger
        .entry("actions".into())
        .or_default()
        .insert(id.clone());
    let staged = service.state.staged_boundary.as_mut().unwrap();
    staged.runtime.pending_actions = service.state.runtime.pending_actions.clone();
    staged.runtime.ledger = service.state.runtime.ledger.clone();
    service.state.dispatches.insert(
        id.clone(),
        dispatch::Dispatch {
            intent: action.clone(),
            surface: surface.clone(),
            browser_work: None,
            browser_origin: None,
            envelope_hex: hex::encode(
                cbor(&json!({"type":"act","body":{"grant_epoch":1,"action":action}})).unwrap(),
            ),
            prepared_at: 0,
            terminal_at: None,
            accept: accepted.then(|| json!({"id":id,"correlation_id":id,"accepted":true})),
            outcome: None,
            stopped: false,
            retention_retired_at: None,
        },
    );
    let service = std::sync::Arc::new(std::sync::Mutex::new(service));
    let mut session = crate::SurfaceSession::with_service(
        crate::SurfaceBinding::new(surface.clone(), vec![owner]).unwrap(),
        service.clone(),
    )
    .unwrap();
    let frame = |kind: &str, body: Value| cbor(&json!({"type":kind,"body":body})).unwrap();
    for (kind, body) in [
        (
            "hello",
            json!({"surface":surface,"offer":{"versions":["0.1"]},"clock":1000,"correlation_id":"1".repeat(32)}),
        ),
        (
            "capabilities",
            json!({"revision":1,"clock":1000,"entries":[],"correlation_id":"2".repeat(32)}),
        ),
        (
            "grants",
            json!({"epoch":1,"entries":[],"correlation_id":"3".repeat(32)}),
        ),
    ] {
        assert_eq!(session.send(&frame(kind, body), 0), 0, "{kind}");
    }
    let error = json!({"code":"unavailable","message":"offline","retryable":false});
    let raw = if accepted {
        frame(
            "event",
            json!({"source":surface,"kind":"action.outcome","seq":1,"logical_time":1000,"correlation_id":id,
                "payload":{"id":id,"correlation_id":id,"status":"failed","error":error}}),
        )
    } else {
        frame(
            "accept",
            json!({"id":id,"correlation_id":id,"accepted":false,"error":error}),
        )
    };
    let snapshot = || serde_json::to_value(&service.lock().unwrap().state).unwrap();
    let before = snapshot();
    assert_eq!(session.send(&raw, 1000), 1);
    assert!(!session.is_closed());
    assert!(snapshot() == before, "refusal advanced state");

    let mut context = setup["inputs"].clone();
    context["budgets"]["max_events"] = json!(512);
    let script = setup["guest_script"].clone();
    let stepper = service.clone();
    let drain = move || {
        let result = stepper
            .lock()
            .unwrap()
            .run_next(&context, &mut MockEngine::new(script.clone()))
            .unwrap();
        if let Some(result) = result {
            assert_eq!(result["journal"]["status"], "committed");
        }
    };
    if over_socket {
        // Header and body reads each pump once. Only the refused frame's retry
        // pumps again before the send succeeds.
        #[cfg(all(unix, feature = "native-engine"))]
        {
            use std::io::Write;
            let mut pumps = 0;
            session.test_set_pump_hook(Box::new(move |_, _| {
                pumps += 1;
                if pumps > 2 {
                    drain();
                }
            }));
            let (mut server, mut peer) = std::os::unix::net::UnixStream::pair().unwrap();
            peer.write_all(&u32::try_from(raw.len()).unwrap().to_be_bytes())
                .unwrap();
            peer.write_all(&raw).unwrap();
            peer.shutdown(std::net::Shutdown::Write).unwrap();
            crate::socket::serve_prepared_test_session(&mut server, &mut session).unwrap();
        }
    } else {
        drain();
        assert_eq!(session.send(&raw, 1000), 0);
    }
    assert!(
        service.lock().unwrap().state.dispatches[&id]
            .terminal_at
            .is_some()
    );
}

#[test]
fn rejected_accept_at_capacity_waits_for_a_step() {
    receipt_waits_for_drain(false, false);
}

#[test]
fn action_outcome_at_capacity_waits_for_a_step() {
    receipt_waits_for_drain(true, false);
}

#[cfg(all(unix, feature = "native-engine"))]
#[test]
fn socket_retry_at_capacity_runs_the_step_that_makes_room() {
    receipt_waits_for_drain(false, true);
}

/// Stage rows of `size` payload bytes until one is refused.
fn stage_until_refused(state: &mut ServiceState, next: &mut u64, size: usize) -> usize {
    let first = *next;
    loop {
        assert!(*next - first < 400, "inbox never filled");
        let mut row = event(*next);
        row["payload"]["text"] = json!("x".repeat(size));
        let id = json!(format!("{:032x}", *next));
        let actor = format!("hub:{}", "1".repeat(64));
        match RuntimeService::stage_inbox(state, row, 10, "hub.inbox", &actor, &id) {
            Ok(()) => *next += 1,
            Err(error) => {
                assert!(error.contains("resource_exhausted"), "{error}");
                return usize::try_from(*next - first).unwrap();
            }
        }
    }
}

/// Persist the staged rows and consume all of them in one committed step.
fn commit_staged(service: &mut RuntimeService, setup: &Value, rows: usize) {
    service
        .store
        .commit(&serde_json::to_value(&service.state).unwrap(), None)
        .unwrap();
    let mut context = setup["inputs"].clone();
    context["budgets"]["max_events"] = json!(512);
    let mut engine = MockEngine::new(setup["guest_script"].clone());
    let result = service.run_next(&context, &mut engine).unwrap().unwrap();
    assert_eq!(result["journal"]["status"], "committed");
    assert_eq!(result["journal"]["events"].as_array().unwrap().len(), rows);
    assert!(service.state.runtime.unresolved_attempt.is_none());
    assert!(service.state.staged_boundary.is_none());
}

fn committed_inbox_bytes(service: &RuntimeService) -> usize {
    let files = service.state.runtime.files.files();
    files
        .get("/data/inbox.jsonl")
        .map_or(0, |hex| hex.len() / 2)
}

/// Issue 1254: every accepted row is consumable and a drained inbox admits more.
/// Run with `--nocapture` for the capacity at the refusal point.
fn measure_capacity(committed_target: usize) {
    const ROW: usize = 60 * 1024;
    let mut setup = setup();
    setup["manifest"]["budgets"]["max_events"] = json!(512);
    let dir = tempfile::tempdir().unwrap();
    let mut service = RuntimeService::open(&dir.path().join("state.wal"), &setup, 512).unwrap();
    let mut next = 0;
    while committed_inbox_bytes(&service) < committed_target {
        stage(&mut service.state, next).unwrap();
        next += 1;
        commit_staged(&mut service, &setup, 1);
    }
    let committed = committed_inbox_bytes(&service);
    let materialized = |state: &ServiceState| {
        crate::cbor_size(&serde_json::to_value(state).unwrap()).unwrap()
    };

    let large = stage_until_refused(&mut service.state, &mut next, ROW);
    let large_bytes = materialized(&service.state);
    // Small rows take up what is left, so the step runs at the admission edge.
    let small = stage_until_refused(&mut service.state, &mut next, 1);
    println!(
        "committed_inbox_bytes={committed} rows_60k={large} materialized_bytes={large_bytes} \
         more_1b_rows={small} final_materialized_bytes={}",
        materialized(&service.state)
    );
    assert!(large > 0);
    commit_staged(&mut service, &setup, large + small);

    stage(&mut service.state, next).unwrap();
    commit_staged(&mut service, &setup, 1);
}

#[test]
fn staged_inbox_rows_from_empty_inbox_are_all_consumable() {
    measure_capacity(0);
}

#[test]
fn staged_inbox_rows_over_1_mb_committed_are_all_consumable() {
    measure_capacity(1_000_000);
}
