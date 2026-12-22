//! Real Wasm/WAL expiry regression with a deterministic kernel-clock sample.
//! All injection seams are existing cfg(test) fields, absent from production.
use super::*;
use crate::{RuntimeService, SurfaceBinding, SurfaceSession};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};

const C: &str = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const S: &str = "surface:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const EXPIRES: u64 = 250_000;
#[path = "native_complementary_tests.rs"]
mod complementary;

fn fixture() -> (
    tempfile::TempDir,
    Arc<Mutex<RuntimeService>>,
    SurfaceSession,
    Arc<AtomicU64>,
) {
    fixture_with_subscription(false)
}

fn fixture_with_subscription(
    complement: bool,
) -> (
    tempfile::TempDir,
    Arc<Mutex<RuntimeService>>,
    SurfaceSession,
    Arc<AtomicU64>,
) {
    fixture_mode(complement, false)
}

fn fixture_mode(
    complement: bool,
    work: bool,
) -> (
    tempfile::TempDir,
    Arc<Mutex<RuntimeService>>,
    SurfaceSession,
    Arc<AtomicU64>,
) {
    fixture_with_wall_budget(complement, work, 5_000_000)
}

fn fixture_with_wall_budget(
    complement: bool,
    work: bool,
    wall_time_us: u64,
) -> (
    tempfile::TempDir,
    Arc<Mutex<RuntimeService>>,
    SurfaceSession,
    Arc<AtomicU64>,
) {
    fixture_with_guest(complement, work, wall_time_us, "i32.const 0")
}

fn fixture_with_guest(
    complement: bool,
    work: bool,
    wall_time_us: u64,
    tail: &str,
) -> (
    tempfile::TempDir,
    Arc<Mutex<RuntimeService>>,
    SurfaceSession,
    Arc<AtomicU64>,
) {
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    let actions: Vec<_> = ["f", "4"].iter().map(|id| json!({"coglet":C,"id":id.repeat(32),
        "capability":"expression.set_expression","args":{"expression":"happy","intensity":500,"duration_ms":10},
        "deadline":50_000_000,"correlation_id":id.repeat(32)})).collect();
    let mut data = String::new();
    let mut calls = String::new();
    for (i, action) in actions.iter().enumerate() {
        let raw = cbor(action).unwrap();
        let escaped: String = raw.iter().map(|b| format!("\\{b:02x}")).collect();
        let ptr = i * 2048;
        data.push_str(&format!("(data (i32.const {ptr}) \"{escaped}\")"));
        calls.push_str(&format!(
            "i32.const {ptr} i32.const {} call $emit drop ",
            raw.len()
        ));
    }
    // No busy loop or sleep: native entry and both real hostcalls still execute.
    let wasm = wat::parse_str(format!(
        "(module
        (import \"coglet_v0\" \"emit\" (func $emit (param i32 i32) (result i32)))
        (memory (export \"memory\") 1 2) {data}
        (func (export \"abi_alloc\") (param i32) (result i32) i32.const 8192)
        (func (export \"handle\") (param i32 i32 i64 i64 i64) (result i32) {calls} {tail}))"
    ))
    .unwrap();
    setup["manifest"]["id"] = json!(C);
    setup["manifest"]["subscriptions"] = if complement {
        json!(["speech.start"])
    } else {
        json!([])
    };
    setup["manifest"]["required_capabilities"] = json!(["expression.set_expression"]);
    setup["manifest"]["exclusive_outputs"] = json!(["display.face"]);
    if work {
        setup["manifest"]["subscriptions"] = json!(["speech.work_intent"]);
        setup["manifest"]["required_capabilities"] =
            json!(["expression.set_expression", "speech.work_result"]);
        setup["manifest"]["exclusive_outputs"] =
            json!(["display.face", "audio.mic", "audio.speaker"]);
    }
    setup["manifest"]["budgets"]["compute_mode"] = json!(coglet_engine_wamr::COMPUTE_MODE);
    setup["manifest"]["budgets"]["compute"] = json!(100_000);
    setup["manifest"]["budgets"]["memory_pages"] = json!(2);
    setup["manifest"]["budgets"]["wall_time_us"] = json!(wall_time_us);
    setup["manifest"]["budgets"]["host_bytes"] = json!(1_000_000);
    setup["initial_actions"] = json!([]);
    setup["initial_effect_ids"]["actions"] = json!([]);
    setup["initial_timers"] = json!([{"id":"d".repeat(32),"at":0}]);
    setup["initial_effect_ids"]["timers"] = json!(["d".repeat(32)]);
    setup["initial_files"]["/code/bin/step.wasm"] = json!(hex::encode(&wasm));
    let raw = hex::decode(
        setup["initial_files"]["/code/build/provenance.cbor"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let mut provenance = crate::profile_codec::decode_build_record(&raw).unwrap();
    provenance["rewritten_sha256"] = json!(digest(&wasm));
    setup["initial_files"]["/code/build/provenance.cbor"] =
        json!(hex::encode(cbor(&provenance).unwrap()));
    let dir = tempfile::tempdir().unwrap();
    let mut service = RuntimeService::open(&dir.path().join("wal"), &setup, 128).unwrap();
    let clock = Arc::new(AtomicU64::new(0));
    let sample = clock.clone();
    service.test_clock_sample = Some(Arc::new(move || {
        Ok(("native-expiry-test".into(), sample.load(Ordering::SeqCst)))
    }));
    assert_eq!(service.supervised_now().unwrap(), 0);
    service
        .enable_native(NativeSchedule {
            trace_id: setup["inputs"]["trace_id"].as_str().unwrap().into(),
            seed: 7,
            runtime_bytes: 8_388_608,
            stack_bytes: 65_536,
        })
        .unwrap();
    // Timer wake is itself a commit. Establish it BEFORE arming the clock hook,
    // so the next commit is the entry fence, after the live admission check.
    service.queue_due_timers(0).unwrap();
    let service = Arc::new(Mutex::new(service));
    let mut session = SurfaceSession::with_service(
        SurfaceBinding::new(S.into(), vec![C.into()]).unwrap(),
        service.clone(),
    )
    .unwrap();
    for message in [
        json!({"type":"hello","body":{"surface":S,"offer":{"versions":["0.1"]},"clock":1000,"correlation_id":"1".repeat(32)}}),
        json!({"type":"capabilities","body":{"revision":1,"clock":1000,"entries":[{"name":"expression.control","events":[],"reads":[],"actions":["expression.set_expression"],"exclusive":["display.face"],"schemas":{"expression.set_expression":"https://coglet.dev/spec/messages/expression.schema.json#/$defs/set-expression"}}],"correlation_id":"2".repeat(32)}}),
        json!({"type":"grants","body":{"epoch":1,"entries":[{"coglet":C,"operations":["expression.set_expression"],"resources":["display.face"],"expires":1000+EXPIRES}],"correlation_id":"3".repeat(32)}}),
    ] {
        assert_eq!(session.send(&cbor(&message).unwrap(), 0), 0);
    }
    assert!(session.pop().is_some()); // hello_reply, not an action
    assert!(session.pop().is_none());
    (dir, service, session, clock)
}

#[test]
fn native_unreachable_is_durable_before_app_pump_fails() {
    for app_owned in [true, false] {
        let (dir, service, mut session, _) =
            fixture_with_guest(false, false, 5_000_000, "unreachable");
        if app_owned {
            service.lock().unwrap().close_app_links_on_guest_trap();
            for _ in 0..2 {
                assert_eq!(session.pump_dispatch(0), Err(APP_GUEST_TRAP.into()));
            }
        } else {
            session.pump_dispatch(0).unwrap();
        }
        assert!(session.pop().is_none(), "aborted effects escaped");
        assert_eq!(
            service.lock().unwrap().queued(),
            0,
            "trap must consume wake"
        );
        drop(session);
        drop(service);
        let store = crate::DurableStore::open_completed(&dir.path().join("wal")).unwrap();
        let [record] = store.records() else {
            panic!("expected exactly one durable attempt");
        };
        assert_eq!(record["status"], "aborted");
        assert_eq!(record["failure"]["kind"], "trap");
        assert_eq!(
            record["failure"]["error"]["message"],
            "Trap(\"Exception: unreachable\")"
        );
        assert_eq!(record["failure"]["error"]["retryable"], false);
        assert_eq!(record["actions"], json!([]));
        assert_eq!(
            record["calls"][0]["result"], 0,
            "guest staged an emit before trapping"
        );
    }
}

#[test]
fn native_dispatch_rechecks_clock_after_guest_outlives_grant() {
    let (dir, service, mut session, clock) = fixture();
    let advance = clock.clone();
    // Admission observes 0. Expiry happens inside the durable entry fence;
    // guest execution/reconciliation cannot make the grant valid again.
    service.lock().unwrap().store.before_commit = Some(Box::new(move || {
        advance.store(EXPIRES + 1, Ordering::SeqCst);
    }));
    session.pump_dispatch(0).unwrap();
    assert_eq!(clock.load(Ordering::SeqCst), EXPIRES + 1);
    let guard = service.lock().unwrap();
    assert_eq!(guard.records().len(), 1);
    assert_eq!(guard.records()[0]["status"], "committed");
    assert_eq!(guard.records()[0]["actions"].as_array().unwrap().len(), 2);
    assert!(session.pop().is_none(), "expired lease exposed output");
    assert!(
        guard.store.state().unwrap()["dispatches"]
            .as_object()
            .unwrap()
            .is_empty()
    );
    drop(guard);
    drop(session);
    drop(service);
    let store = crate::DurableStore::open(&dir.path().join("wal")).unwrap();
    assert!(
        store.state().unwrap()["dispatches"]
            .as_object()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn native_dispatch_rechecks_clock_for_each_new_action() {
    let (_dir, service, mut session, clock) = fixture();
    // Commit the same real guest while its grant is still valid. This positive
    // control also ensures the expiry proof cannot pass by disabling execution.
    RuntimeService::run_native(&service, &session, 0).unwrap();
    assert_eq!(service.lock().unwrap().records().len(), 1);
    let advance = clock.clone();
    // The first action is authorized at 0; its persistence crosses expiry.
    // The second action MUST sample again, rather than reuse the pump's clock.
    service.lock().unwrap().store.before_commit = Some(Box::new(move || {
        advance.store(EXPIRES + 1, Ordering::SeqCst);
    }));
    session.pump_dispatch(0).unwrap();
    let raw = session
        .pop()
        .expect("valid first action was not dispatched");
    let first: Value = coglet_types::decode("surface-message", &raw)
        .unwrap()
        .deserialized()
        .unwrap();
    assert_eq!(first["body"]["action"]["id"], "f".repeat(32));
    assert!(
        session.pop().is_none(),
        "second action reused the pre-expiry clock"
    );
    assert_eq!(
        service.lock().unwrap().store.state().unwrap()["dispatches"]
            .as_object()
            .unwrap()
            .len(),
        1
    );
}

#[cfg(unix)]
const WAMR_WAIT: Duration = Duration::from_secs(10);

#[cfg(unix)]
fn hold_wamr<'scope, 'env>(
    scope: &'scope std::thread::Scope<'scope, 'env>,
) -> (
    std::sync::mpsc::Sender<()>,
    std::thread::ScopedJoinHandle<'scope, coglet_engine::StepOutcome>,
) {
    use coglet_engine::{GuestMemory, Host, StepBudget};
    use std::sync::mpsc;

    struct BlockingImport {
        entered: mpsc::Sender<()>,
        release: mpsc::Receiver<()>,
    }

    impl Host for BlockingImport {
        fn call(
            &mut self,
            _: &str,
            _: &str,
            _: &[u64],
            _: &mut dyn GuestMemory,
            _: &mut StepBudget,
        ) -> coglet_engine::Result<u32> {
            self.entered.send(()).unwrap();
            self.release.recv_timeout(WAMR_WAIT).unwrap();
            Ok(0)
        }
    }

    let wasm = wat::parse_str(
        r#"(module
            (import "coglet_v0" "log" (func $log (param i32 i32) (result i32)))
            (memory (export "memory") 1 2)
            (func (export "_initialize") i32.const 0 i32.const 0 call $log drop)
            (func (export "abi_alloc") (param i32) (result i32) i32.const 0)
            (func (export "handle") (param i32 i32 i64 i64 i64) (result i32) i32.const 0))"#,
    )
    .unwrap();
    let wamr = Wamr::interpreter();
    let limits = Limits {
        compute_mode: coglet_engine_wamr::COMPUTE_MODE.into(),
        compute: 100_000,
        memory_pages: 2,
        host_bytes: 1_000_000,
        runtime_bytes: 8_388_608,
        stack_bytes: 65_536,
        deadline: Instant::now() + 2 * WAMR_WAIT,
    };
    let module = wamr.load(&wasm, &limits).unwrap();
    let holder = wamr.instantiate(&module, limits).unwrap();
    let (entered, in_guest) = mpsc::channel();
    let (release, released) = mpsc::channel();
    let holder = scope.spawn(move || {
        holder.handle(
            StepInput {
                events: vec![0x80],
                step: 0,
                logical_time: 0,
                seed: 0,
            },
            &mut BlockingImport {
                entered,
                release: released,
            },
        )
    });
    in_guest.recv_timeout(WAMR_WAIT).unwrap();
    (release, holder)
}

#[cfg(unix)]
#[test]
fn native_mcp_revocation_while_waiting_for_wamr_keeps_the_batch() {
    use crate::phase_evidence::Phase;
    use std::{sync::mpsc, thread};

    const WAIT: Duration = Duration::from_secs(5);

    let (dir, service, session, _) = fixture();
    let (approval, revoker) = crate::native_mcp::NativeMcpApproval::from_trusted_supervisor(
        SurfaceBinding::new(S.into(), vec![C.into()]).unwrap(),
        &["mcp.accounts"],
        Duration::from_secs(30),
    )
    .unwrap();
    let (fencing, fence_started) = mpsc::channel();
    let (mut run, config, mut engine, before, phases) = {
        let mut locked = service.lock().unwrap();
        locked.enable_phase_sink();
        let (config, engine) = locked.native.take().unwrap();
        let context = json!({"trace_id":config.trace_id,"logical_time":0,"seed":7,
            "budgets":locked.state.runtime.manifest["budgets"],"grants":[],"boundary":[]});
        let run = locked.prepare_detached(&context).unwrap().unwrap();
        let before = locked.store.state().unwrap().clone();
        locked.test_before_next_commit(move || fencing.send(()).unwrap());
        (run, config, engine, before, locked.phase_sink().unwrap())
    };
    run.native_mcp.push(approval.into_authority());

    let (starting, started) = mpsc::channel();
    let (result, fenced_while_blocked) = thread::scope(|scope| {
        let (release, holder) = hold_wamr(scope);
        let worker = scope.spawn(|| {
            starting.send(()).unwrap();
            RuntimeService::execute_detached_with_entry(
                &service,
                run,
                &mut engine,
                &|fence| fence(),
                &|_, _| Ok(()),
                Some(NativeEngine::execute_at_entry),
            )
        });
        started.recv_timeout(WAIT).unwrap();
        // A second real WAMR execution cannot reach the fence while the first
        // one is inside a host import holding the process-wide runtime lock.
        let fenced_while_blocked = fence_started
            .recv_timeout(Duration::from_millis(100))
            .is_ok();
        if fenced_while_blocked {
            // Acquiring the coordinator waits out the premature fence and its
            // post-WAL approval check before revocation.
            drop(service.lock().unwrap());
        }
        revoker.revoke();
        release.send(()).unwrap();
        assert_eq!(holder.join().unwrap().result, Ok(()));
        (worker.join().unwrap(), fenced_while_blocked)
    });
    assert!(
        !fenced_while_blocked,
        "entry fence ran before acquiring WAMR"
    );
    assert_eq!(result, Err("permission_denied".into()));
    let phases = phases.snapshot();
    assert!(phases.available);
    assert!(
        phases.entries[..phases.count]
            .iter()
            .all(|entry| entry.phase != Phase::EngineEnter)
    );
    {
        let mut locked = service.lock().unwrap();
        assert_eq!(locked.store.state().unwrap(), &before);
        assert!(locked.records().is_empty());
        locked.native = Some((config, engine));
        locked.detached_execution = false;
    }
    let wal_copy = dir.path().join("after-refusal.wal");
    std::fs::copy(dir.path().join("wal"), &wal_copy).unwrap();
    let reopened = crate::DurableStore::open_completed(&wal_copy).unwrap();
    assert_eq!(reopened.state().unwrap(), &before);
    RuntimeService::run_native(&service, &session, 0).unwrap();
    assert_eq!(service.lock().unwrap().records()[0]["status"], "committed");
}

#[cfg(unix)]
#[test]
fn native_mcp_pre_entry_deadline_preserves_live_session_and_batch() {
    use crate::phase_evidence::Phase;
    use std::{sync::mpsc, thread};

    const WALL_TIME_US: u64 = 200_000;
    let (_dir, service, mut session, _) = fixture_with_wall_budget(false, false, WALL_TIME_US);
    let cached_surface = format!("surface:{}", "c".repeat(64));
    let (approval, _revoker) = crate::native_mcp::NativeMcpApproval::from_trusted_supervisor(
        SurfaceBinding::new(cached_surface.clone(), vec![C.into()]).unwrap(),
        &["mcp.accounts"],
        Duration::from_secs(30),
    )
    .unwrap();
    let authority = approval.into_authority();
    let (entering, at_wamr) = mpsc::channel();
    let (before, phases) = {
        let mut locked = service.lock().unwrap();
        locked.close_app_links_on_guest_trap();
        let cached = crate::surface::ExecutionSourceLease {
            pin: crate::surface::ExecutionSourcePin {
                surface: cached_surface.clone(),
                coglet: C.into(),
                epoch: locked.surface_epoch(&cached_surface),
                revision: 1,
                operations: ["mcp.accounts".into()].into(),
                resources: Default::default(),
            },
            live: Arc::new(true.into()),
            sampled_at: 0,
            until: EXPIRES,
            reads: Default::default(),
            native_mcp: Some(authority.clone()),
        };
        locked.execution_sources.insert(cached_surface, cached);
        locked.enable_phase_sink();
        locked.native.as_mut().unwrap().1.test_before_wamr =
            Some(Box::new(move |started| entering.send(started).unwrap()));
        (
            locked.store.state().unwrap().clone(),
            locked.phase_sink().unwrap(),
        )
    };
    let epoch = session.grant_epoch();
    thread::scope(|scope| {
        let (release, holder) = hold_wamr(scope);
        let pump = scope.spawn(|| session.pump_dispatch(0));
        let deadline =
            at_wamr.recv_timeout(WAMR_WAIT).unwrap() + Duration::from_micros(WALL_TIME_US);
        thread::sleep(deadline.saturating_duration_since(Instant::now()));
        assert!(!pump.is_finished());
        authority.check_live().unwrap();
        release.send(()).unwrap();
        assert_eq!(holder.join().unwrap().result, Ok(()));
        pump.join().unwrap().unwrap();
    });

    let snapshot = phases.snapshot();
    let entries = &snapshot.entries[..snapshot.count];
    assert!(
        entries
            .iter()
            .any(|entry| entry.phase == Phase::EngineReturn)
    );
    assert!(entries.iter().all(|entry| entry.phase != Phase::FenceEnter));
    assert!(!session.is_closed());
    assert_eq!(session.grant_epoch(), epoch);
    session
        .authorize(C, "expression.set_expression", "action", 0)
        .unwrap();
    assert!(session.front().is_none());
    authority.check_live().unwrap();
    {
        let locked = service.lock().unwrap();
        assert!(!locked.detached_execution);
        assert_eq!(locked.store.state().unwrap(), &before);
        assert!(locked.records().is_empty());
        assert_eq!(locked.queued(), 1);
    }
    session.pump_dispatch(0).unwrap();
    assert_eq!(service.lock().unwrap().records()[0]["status"], "committed");
}
