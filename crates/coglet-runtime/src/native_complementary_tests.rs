//! Actual native-Wasm entry held after its durable fence while a second
//! authenticated source offers an event. No sleeps select the interleaving.
use super::*;
const T: &str = "surface:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

fn observation_session(service: &Arc<Mutex<RuntimeService>>) -> SurfaceSession {
    // Ingress authority is distinct from operation grants. Under the private
    // profile these speech observations require a trusted-local owner binding,
    // otherwise the retry only exercises permission denial after contention.
    #[cfg(feature = "private-ownership-foundation")]
    service
        .lock()
        .unwrap()
        .private_provision_owner(T, vec!["speech.start".into()], Default::default())
        .unwrap();
    let mut session = SurfaceSession::with_service(
        SurfaceBinding::new(T.into(), vec![C.into()]).unwrap(),
        service.clone(),
    )
    .unwrap();
    let epoch = session.grant_epoch() + 1;
    for message in [
        json!({"type":"hello","body":{"surface":T,"offer":{"versions":["0.1"]},"clock":1000,"correlation_id":"1".repeat(32)}}),
        json!({"type":"capabilities","body":{"revision":1,"clock":1000,"entries":[{"name":"speech.control","events":["speech.start"],"reads":[],"actions":[],"exclusive":["audio.mic"],"schemas":{"speech.start":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/speech-start"}}],"correlation_id":"2".repeat(32)}}),
        json!({"type":"grants","body":{"epoch":epoch,"entries":[{"coglet":C,"operations":["speech.start"],"resources":["audio.mic"],"expires":1000+EXPIRES}],"correlation_id":"3".repeat(32)}}),
    ] {
        assert_eq!(session.send(&cbor(&message).unwrap(), 0), 0);
    }
    session.pop();
    session
}
struct Held<E> {
    engine: E,
    entered: std::sync::mpsc::Sender<()>,
    resume: std::sync::mpsc::Receiver<()>,
}
impl<E: Engine> Engine for Held<E> {
    fn metadata(&self) -> Option<Value> {
        self.engine.metadata()
    }
    fn admit(&mut self, inputs: &Value, host: &StepHost) -> Result<()> {
        self.engine.admit(inputs, host)
    }
    fn execute(&mut self, inputs: &Value, host: &mut StepHost) -> Result<EngineReport> {
        self.entered.send(()).unwrap();
        // Covers setup/barrier watchdogs plus the deliberate 3.1s whole-frame
        // deadline hold; this is not a production guest allowance.
        self.resume
            .recv_timeout(std::time::Duration::from_secs(15))
            .unwrap();
        self.engine.execute(inputs, host)
    }
}
fn start_held_detached(
    service: &Arc<Mutex<RuntimeService>>,
    seed: u64,
) -> (
    std::sync::mpsc::Sender<()>,
    std::thread::JoinHandle<Result<()>>,
) {
    let (run, config, engine) = {
        let mut locked = service.lock().unwrap();
        let (grants, _) = locked.native_execution_grants(0).unwrap().unwrap();
        let config = &locked.native.as_ref().unwrap().0;
        let context = json!({"trace_id":config.trace_id,"logical_time":0,"seed":seed,"budgets":locked.state.runtime.manifest["budgets"],"grants":grants,"boundary":[]});
        let run = locked.prepare_detached(&context).unwrap().unwrap();
        let (config, engine) = locked.native.take().unwrap();
        (run, config, engine)
    };
    let (entered, entry) = std::sync::mpsc::channel();
    let (resume, wait) = std::sync::mpsc::channel();
    let worker = service.clone();
    let thread = std::thread::spawn(move || {
        let mut held = Held {
            engine,
            entered,
            resume: wait,
        };
        let result =
            RuntimeService::execute_detached(&worker, run, &mut held, &|fence| fence(), &|_, _| {
                Ok(())
            });
        let mut locked = worker.lock().unwrap();
        locked.native = Some((config, held.engine));
        locked.detached_execution = false;
        result
    });
    entry
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    (resume, thread)
}

#[test]
fn other_source_event_is_backpressured_without_sequence_copy_during_native_guest() {
    let (_dir, service, expression, _clock) = fixture_with_subscription(true);
    let mut observation = observation_session(&service);
    {
        let mut locked = service.lock().unwrap();
        locked.refresh_execution_source(&expression, 0).unwrap();
        locked.refresh_execution_source(&observation, 0).unwrap();
    }
    let (resume, thread) = start_held_detached(&service, 7);
    let frame=cbor(&json!({"type":"event","body":{"kind":"speech.start","source":T,"seq":1,"logical_time":1000,"correlation_id":"4".repeat(32),"payload":{"utterance":"5".repeat(32),"position_ms":0}}})).unwrap();
    assert_eq!(
        observation.send(&frame, 0),
        1,
        "live native contention must be retryable"
    );
    assert!(!observation.is_closed());
    assert!(
        !service
            .lock()
            .unwrap()
            .state
            .surface_sequences
            .contains_key(T)
    );
    resume.send(()).unwrap();
    thread.join().unwrap().unwrap();
    assert_eq!(
        observation.send(&frame, 0),
        0,
        "same unconsumed frame admitted after reconciliation"
    );
    assert_eq!(service.lock().unwrap().state.surface_sequences[T].0, 1);
    assert_eq!(service.lock().unwrap().records().len(), 1);
}

#[test]
fn other_source_accept_and_outcome_are_backpressured_during_native_guest() {
    let (_dir, service, mut expression, _clock) = fixture_with_subscription(true);
    let mut observation = observation_session(&service);
    {
        let mut locked = service.lock().unwrap();
        locked.refresh_execution_source(&expression, 0).unwrap();
        locked.refresh_execution_source(&observation, 0).unwrap();
    }
    RuntimeService::run_native(&service, &expression, 0).unwrap();
    let f_id = "f".repeat(32);
    let a_id = "4".repeat(32);
    {
        let mut locked = service.lock().unwrap();
        locked.prepare_dispatch(&expression, &f_id, 0).unwrap();
        locked.prepare_dispatch(&expression, &a_id, 0).unwrap();
        locked
            .record_surface_accept(
                &expression,
                &json!({"id":a_id,"correlation_id":a_id,"accepted":true}),
                0,
            )
            .unwrap();
    }
    let event_frame = cbor(&json!({"type":"event","body":{"kind":"speech.start","source":T,"seq":1,"logical_time":1000,"correlation_id":"5".repeat(32),"payload":{"utterance":"6".repeat(32),"position_ms":0}}})).unwrap();
    assert_eq!(observation.send(&event_frame, 0), 0);
    let (resume, thread) = start_held_detached(&service, 8);

    let reject_frame = cbor(&json!({"type":"accept","body":{"id":f_id,"correlation_id":f_id,"accepted":false,"error":{"code":"permission_denied","message":"revoked","retryable":false}}})).unwrap();
    let outcome_frame = cbor(&json!({"type":"event","body":{"source":S,"kind":"action.outcome","seq":1,"logical_time":1000,"correlation_id":a_id,"payload":{"id":a_id,"correlation_id":a_id,"status":"failed","error":{"code":"unavailable","message":"busy","retryable":false}}}})).unwrap();
    assert_eq!(
        expression.send(&reject_frame, 0),
        1,
        "rejection accept during native step must backpressure"
    );
    assert!(!expression.is_closed());
    assert_eq!(
        expression.send(&outcome_frame, 0),
        1,
        "action outcome during native step must backpressure"
    );
    assert!(!expression.is_closed());

    resume.send(()).unwrap();
    thread.join().unwrap().unwrap();

    assert_eq!(expression.send(&reject_frame, 0), 0);
    assert_eq!(expression.send(&outcome_frame, 0), 0);
    assert!(!expression.is_closed());
    let locked = service.lock().unwrap();
    assert_eq!(
        serde_json::to_value(&locked.state.dispatches[&f_id]).unwrap()["accept"]["accepted"],
        json!(false)
    );
    assert_eq!(
        serde_json::to_value(&locked.state.dispatches[&a_id]).unwrap()["outcome"]["status"],
        json!("failed")
    );
}

/// Each link samples its clock before it holds the commit gate, so another
/// link may write at a later time first. What the late link then writes is
/// stamped at that write, not before it.
#[test]
fn receipt_sampled_before_another_links_commit_is_stamped_at_that_commit() {
    let (_dir, service, mut expression, _clock) = fixture_with_subscription(true);
    let observation = observation_session(&service);
    {
        let mut locked = service.lock().unwrap();
        locked.refresh_execution_source(&expression, 0).unwrap();
        locked.refresh_execution_source(&observation, 0).unwrap();
    }
    RuntimeService::run_native(&service, &expression, 0).unwrap();
    let id = "4".repeat(32);
    {
        let mut locked = service.lock().unwrap();
        locked.prepare_dispatch(&expression, &id, 0).unwrap();
        locked.state.runtime.time = 60;
    }
    let reject = cbor(&json!({"type":"accept","body":{"id":id,"correlation_id":id,"accepted":false,"error":{"code":"permission_denied","message":"revoked","retryable":false}}})).unwrap();
    assert_eq!(expression.send(&reject, 0), 0);
    assert!(!expression.is_closed());
    let locked = service.lock().unwrap();
    let dispatch = serde_json::to_value(&locked.state.dispatches[&id]).unwrap();
    assert_eq!(dispatch["accept"]["accepted"], json!(false));
    assert_eq!(dispatch["terminal_at"], json!(60));
    let staged = locked.state.staged_boundary.as_ref().unwrap();
    let inbox = hex::decode(&staged.runtime.files.files()["/data/inbox.jsonl"]).unwrap();
    let last: Value = serde_json::from_slice(
        inbox
            .split(|b| *b == b'\n')
            .rfind(|line| !line.is_empty())
            .unwrap(),
    )
    .unwrap();
    assert_eq!(last["event"]["kind"], json!("runtime.action_rejected"));
    assert_eq!(last["event"]["logical_time"], json!(60));
}

#[test]
fn pump_sampled_before_another_links_commit_steps_at_the_committed_boundary() {
    let (_dir, service, expression, clock) = fixture_with_subscription(true);
    let observation = observation_session(&service);
    {
        let mut locked = service.lock().unwrap();
        locked.refresh_execution_source(&expression, 0).unwrap();
        locked.refresh_execution_source(&observation, 0).unwrap();
        locked.state.runtime.time = 60;
    }
    clock.store(60, std::sync::atomic::Ordering::SeqCst);
    RuntimeService::run_native(&service, &expression, 0).unwrap();
    let locked = service.lock().unwrap();
    assert_eq!(locked.records().len(), 1);
    assert_eq!(locked.records()[0]["logical_time"], 60);
}

/// A pump's refusal of an expired action is a write like any other.
#[test]
fn pump_rejection_sampled_before_another_links_commit_is_stamped_at_that_commit() {
    let (_dir, service, expression, _clock) = fixture_with_subscription(true);
    let observation = observation_session(&service);
    {
        let mut locked = service.lock().unwrap();
        locked.refresh_execution_source(&expression, 0).unwrap();
        locked.refresh_execution_source(&observation, 0).unwrap();
    }
    RuntimeService::run_native(&service, &expression, 0).unwrap();
    let mut locked = service.lock().unwrap();
    locked.state.runtime.time = 60_000_000;
    locked
        .next_dispatch(&expression, &Default::default(), 55_000_000)
        .unwrap();
    assert_eq!(locked.state.runtime.time, 60_000_000);
    let staged = locked.state.staged_boundary.as_ref().unwrap();
    assert_eq!(staged.runtime.time, 60_000_000);
    let inbox = hex::decode(&staged.runtime.files.files()["/data/inbox.jsonl"]).unwrap();
    let rows: Vec<Value> = inbox
        .split(|b| *b == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).unwrap())
        .collect();
    assert!(!rows.is_empty());
    for row in rows {
        assert_eq!(row["event"]["kind"], json!("runtime.action_rejected"));
        assert_eq!(row["event"]["logical_time"], json!(60_000_000));
    }
}

#[test]
fn outcome_sampled_before_another_links_commit_is_stamped_at_that_commit() {
    let (_dir, service, expression, _clock) = fixture_with_subscription(true);
    let observation = observation_session(&service);
    {
        let mut locked = service.lock().unwrap();
        locked.refresh_execution_source(&expression, 0).unwrap();
        locked.refresh_execution_source(&observation, 0).unwrap();
    }
    RuntimeService::run_native(&service, &expression, 0).unwrap();
    let id = "4".repeat(32);
    let mut locked = service.lock().unwrap();
    locked.prepare_dispatch(&expression, &id, 0).unwrap();
    let accept = json!({"id":id,"correlation_id":id,"accepted":true});
    locked
        .record_surface_accept(&expression, &accept, 0)
        .unwrap();
    locked.state.runtime.time = 60;
    let outcome = json!({"source":expression.surface(),"kind":"action.outcome","seq":1,"logical_time":1000,
        "correlation_id":id,"payload":{"id":id,"correlation_id":id,"status":"succeeded","result":{}}});
    locked
        .record_surface_outcome(&expression, &outcome, 0)
        .unwrap();
    let dispatch = serde_json::to_value(&locked.state.dispatches[&id]).unwrap();
    assert_eq!(dispatch["terminal_at"], json!(60));
    assert_eq!(locked.state.runtime.time, 60);
}

/// Staging and timer delivery stamp on their own, whatever their caller did.
#[test]
fn staged_row_and_due_timer_never_move_the_committed_time_back() {
    let (_dir, service, expression, _clock) = fixture_with_subscription(true);
    let observation = observation_session(&service);
    {
        let mut locked = service.lock().unwrap();
        locked.refresh_execution_source(&expression, 0).unwrap();
        locked.refresh_execution_source(&observation, 0).unwrap();
    }
    RuntimeService::run_native(&service, &expression, 0).unwrap();
    let id = "4".repeat(32);
    let mut locked = service.lock().unwrap();
    locked.prepare_dispatch(&expression, &id, 0).unwrap();
    locked.state.runtime.time = 60;
    let coglet = locked.state.runtime.manifest["id"].clone();
    let mut next = locked.state.clone();
    let event = json!({"source":coglet,"kind":"runtime.action_rejected","seq":next.runtime.next_source_seq,
        "logical_time":60,"correlation_id":id,"payload":{"id":id,"correlation_id":id,"accepted":false,
        "error":{"code":"deadline_exceeded","message":"Runtime dispatch refused","retryable":false}}});
    RuntimeService::stage_terminal(&mut next, event, 55).unwrap();
    assert_eq!(next.runtime.time, 60);
    assert_eq!(next.staged_boundary.as_ref().unwrap().runtime.time, 60);
    let wake = next.router.events().last().unwrap().clone();
    assert_eq!(wake["kind"], json!("runtime.inbox"));
    assert_eq!(wake["logical_time"], json!(60));

    let timer = "6".repeat(32);
    locked
        .state
        .runtime
        .pending_timers
        .insert(timer.clone(), json!({"id":timer,"at":10}));
    locked.queue_due_timers_inner(55, &|| Ok(())).unwrap();
    assert_eq!(locked.state.runtime.time, 60);
    let wake = locked
        .state
        .router
        .events()
        .find(|event| event["kind"] == "runtime.timer")
        .unwrap();
    assert_eq!(wake["logical_time"], json!(60));
}

#[test]
fn disconnect_and_drop_revoke_cached_complementary_sources_immediately() {
    let (_dir, service, expression, _clock) = fixture_with_subscription(true);
    let mut observation = observation_session(&service);
    {
        let mut locked = service.lock().unwrap();
        locked.refresh_execution_source(&expression, 0).unwrap();
        locked.refresh_execution_source(&observation, 0).unwrap();
        assert!(locked.native_execution_grants(0).unwrap().is_some());
    }
    observation.disconnect();
    assert!(
        service
            .lock()
            .unwrap()
            .native_execution_grants(0)
            .unwrap()
            .is_none()
    );
    let observation = observation_session(&service);
    let mut locked = service.lock().unwrap();
    locked.refresh_execution_source(&observation, 0).unwrap();
    assert!(locked.native_execution_grants(0).unwrap().is_some());
    // Deliberately hold the coordinator while dropping: revocation is lock-free.
    drop(observation);
    assert!(locked.native_execution_grants(0).unwrap().is_none());
}

#[test]
fn stale_health_and_scheduler_cannot_evict_successor_execution_source() {
    let (_dir, service, expression, _clock) = fixture_with_subscription(true);
    let mut stale = observation_session(&service);
    service
        .lock()
        .unwrap()
        .refresh_execution_source(&expression, 0)
        .unwrap();
    let successor = observation_session(&service);
    let original = {
        let mut locked = service.lock().unwrap();
        locked.refresh_execution_source(&successor, 0).unwrap();
        locked.native_execution_grants(0).unwrap().unwrap()
    };
    let health = json!({"type":"health","body":{"state":"ready","clock":1000,
        "pending":0,"correlation_id":"8".repeat(32)}});
    assert_eq!(stale.send(&cbor(&health).unwrap(), 0), 0);
    RuntimeService::run_native(&service, &stale, 0).unwrap();
    {
        let locked = service.lock().unwrap();
        assert_eq!(
            locked.native_execution_grants(0).unwrap().unwrap(),
            original
        );
        assert!(
            locked.records().is_empty(),
            "stale caller cannot schedule native work"
        );
    }
    stale.disconnect();
    RuntimeService::run_native(&service, &expression, 0).unwrap();
    assert_eq!(
        service.lock().unwrap().records().len(),
        1,
        "successor remains authorized after stale health, scheduler and disconnect"
    );
}

#[test]
fn socket_retry_samples_fresh_clock_and_never_resends_after_frame_deadline() {
    use std::io::Write;
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;
    for scenario in ["fresh", "expired-grant", "frame-deadline"] {
        let (_dir, service, expression, clock) = fixture_with_subscription(true);
        let mut observation = observation_session(&service);
        let sends = Arc::new(AtomicU64::new(0));
        observation.test_socket_sends = Some(sends.clone());
        let (run, config, engine) = {
            let mut locked = service.lock().unwrap();
            locked.refresh_execution_source(&expression, 0).unwrap();
            locked.refresh_execution_source(&observation, 0).unwrap();
            let (grants, _) = locked.native_execution_grants(0).unwrap().unwrap();
            let config = &locked.native.as_ref().unwrap().0;
            let context = json!({"trace_id":config.trace_id,"logical_time":0,"seed":7,
                "budgets":locked.state.runtime.manifest["budgets"],"grants":grants,"boundary":[]});
            let run = locked.prepare_detached(&context).unwrap().unwrap();
            let (config, engine) = locked.native.take().unwrap();
            (run, config, engine)
        };
        let (entered, entry) = std::sync::mpsc::channel();
        let (resume, wait) = std::sync::mpsc::channel();
        let worker = service.clone();
        let native = std::thread::spawn(move || {
            let mut held = Held {
                engine,
                entered,
                resume: wait,
            };
            let result = RuntimeService::execute_detached(
                &worker,
                run,
                &mut held,
                &|fence| fence(),
                &|_, _| Ok(()),
            );
            let mut locked = worker.lock().unwrap();
            locked.native = Some((config, held.engine));
            locked.detached_execution = false;
            result
        });
        entry.recv_timeout(Duration::from_secs(5)).unwrap();
        // Stop the actual socket thread at its FIRST clock resample after a
        // backpressured send. A barrier, not a timing guess, selects this race.
        let (blocked, blocked_rx) = std::sync::mpsc::channel();
        let (release, release_rx) = std::sync::mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        let once = AtomicBool::new(false);
        let completed_sends = sends.clone();
        let sample = clock.clone();
        service.lock().unwrap().test_clock_sample = Some(Arc::new(move || {
            if completed_sends.load(Ordering::SeqCst) > 0 && !once.swap(true, Ordering::SeqCst) {
                blocked.send(()).unwrap();
                release_rx
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(10))
                    .unwrap();
            }
            Ok(("native-expiry-test".into(), sample.load(Ordering::SeqCst)))
        }));
        let (mut client, mut server) = std::os::unix::net::UnixStream::pair().unwrap();
        let socket = std::thread::spawn(move || {
            crate::socket::serve_prepared_test_session(&mut server, &mut observation)
        });
        let frame = cbor(
            &json!({"type":"event","body":{"kind":"speech.start","source":T,
            "seq":1,"logical_time":1000,"correlation_id":"4".repeat(32),
            "payload":{"utterance":"5".repeat(32),"position_ms":0}}}),
        )
        .unwrap();
        client
            .write_all(&(frame.len() as u32).to_be_bytes())
            .unwrap();
        client.write_all(&frame).unwrap();
        blocked_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        if scenario == "expired-grant" {
            clock.store(EXPIRES + 1, Ordering::SeqCst);
        } else if scenario == "fresh" {
            clock.store(10, Ordering::SeqCst);
        } else {
            // Hold the confirmed resample beyond the ORIGINAL whole-frame
            // deadline. The next send must not run, even if contention clears.
            std::thread::sleep(Duration::from_millis(3100));
        }
        resume.send(()).unwrap();
        release.send(()).unwrap();
        native.join().unwrap().unwrap();
        if scenario == "fresh" {
            let until = std::time::Instant::now() + Duration::from_secs(5);
            loop {
                if service
                    .lock()
                    .unwrap()
                    .state
                    .surface_sequences
                    .get(T)
                    .is_some_and(|v| v.0 == 1)
                {
                    break;
                }
                assert!(
                    std::time::Instant::now() < until,
                    "valid fresh-clock retry did not admit the exact original frame"
                );
                std::thread::yield_now();
            }
            client.shutdown(std::net::Shutdown::Write).unwrap();
            socket.join().unwrap().unwrap();
            continue;
        }
        let result = socket.join().unwrap();
        assert!(result.is_err(), "{scenario}: {result:?}");
        let sends = sends.load(Ordering::SeqCst);
        if scenario == "frame-deadline" {
            assert_eq!(result.unwrap_err(), "surface backpressure deadline");
            assert_eq!(sends, 1, "expired whole-frame deadline forbids ANY resend");
        } else {
            assert!(sends >= 2, "fresh-clock retry never ran");
            assert_eq!(result.unwrap_err(), "fatal surface message");
        }
        let locked = service.lock().unwrap();
        assert!(
            !locked.state.surface_sequences.contains_key(T),
            "refused event consumed its source sequence"
        );
        assert_eq!(
            locked.records().len(),
            1,
            "original real native guest completed"
        );
    }
}

#[test]
fn prepared_native_entry_refresh_preserves_original_inactivity_bound_and_purge() {
    // Each branch reserves the actual Wasm engine before a health refresh or
    // disconnect. The shared production predicate runs at the real WAL fence.
    for (asynchronous, scenario) in [
        (false, "fresh"),
        (false, "expired-original"),
        (false, "purged"),
        (true, "fresh"),
        (true, "expired-original"),
        (true, "purged"),
        (true, "original-disconnect"),
        (true, "original-drop"),
    ] {
        let (_dir, service, mut expression, clock) = fixture_with_subscription(true);
        let mut observation = observation_session(&service);
        for (session, operations, resources) in [
            (
                &mut expression,
                json!(["expression.set_expression"]),
                json!(["display.face"]),
            ),
            (
                &mut observation,
                json!(["speech.start"]),
                json!(["audio.mic"]),
            ),
        ] {
            let grants = json!({"type":"grants","body":{"epoch":2,"entries":[{
                "coglet":C,"operations":operations,"resources":resources,
                "expires":10_001_000}],"correlation_id":"6".repeat(32)}});
            assert_eq!(session.send(&cbor(&grants).unwrap(), 0), 0);
        }
        let initial_health = json!({"type":"health","body":{"state":"ready","clock":1000,
            "pending":0,"correlation_id":"9".repeat(32)}});
        assert_eq!(observation.send(&cbor(&initial_health).unwrap(), 0), 0);
        // Refresh only the triggering source BEFORE preparation. The other
        // source remains bounded at 3s; after its later health refresh both live
        // sources cover 3s, so only the ORIGINAL scheduler allowance can refuse.
        clock.store(2_000_000, Ordering::SeqCst);
        let health = json!({"type":"health","body":{"state":"ready","clock":2_001_000,
            "pending":0,"correlation_id":"7".repeat(32)}});
        assert_eq!(expression.send(&cbor(&health).unwrap(), 2_000_000), 0);
        let (prepared, prepared_rx) = std::sync::mpsc::channel();
        let (resume, resume_rx) = std::sync::mpsc::channel();
        service.lock().unwrap().test_native_prepared = Some(Box::new(move || {
            prepared.send(()).unwrap();
            resume_rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
        }));
        let worker = service.clone();
        let mut original = Some(expression);
        let scheduler = if asynchronous {
            RuntimeService::spawn_native(&service, original.as_ref().unwrap(), 2_000_000)
                .unwrap()
                .expect("actual prepared wake")
        } else {
            let expression = original.take().unwrap();
            std::thread::spawn(move || RuntimeService::run_native(&worker, &expression, 2_000_000))
        };
        prepared_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert!(service.lock().unwrap().detached_execution);
        clock.store(2_500_000, Ordering::SeqCst);
        let health = json!({"type":"health","body":{"state":"ready","clock":2_501_000,
            "pending":0,"correlation_id":"8".repeat(32)}});
        assert_eq!(observation.send(&cbor(&health).unwrap(), 2_500_000), 0);
        if let Some(original) = &mut original {
            assert_eq!(
                original.send(&cbor(&health).unwrap(), 2_500_000),
                0,
                "original control remains writable while its native wake is held"
            );
            assert!(
                !scheduler.is_finished(),
                "health did not join or complete the guest"
            );
        }
        assert!(
            service
                .lock()
                .unwrap()
                .native_execution_grants(3_000_000)
                .unwrap()
                .is_some(),
            "refreshed leases outlive the original reservation"
        );
        if scenario == "original-disconnect" {
            original.as_mut().unwrap().disconnect();
        } else if scenario == "original-drop" {
            drop(original.take());
        } else if scenario == "expired-original" {
            clock.store(3_000_000, Ordering::SeqCst);
        } else if scenario == "purged" {
            observation.disconnect();
            assert!(
                !service.lock().unwrap().execution_sources.contains_key(T),
                "disconnect must remove the cached source, not only clear its live flag"
            );
        }
        resume.send(()).unwrap();
        scheduler.join().unwrap().unwrap();
        let locked = service.lock().unwrap();
        assert!(!locked.detached_execution);
        assert!(locked.native.is_some(), "scheduler restored engine custody");
        if scenario == "fresh" {
            assert_eq!(locked.records().len(), 1, "actual WAMR positive control");
            assert_eq!(locked.records()[0]["status"], "committed");
        } else {
            assert!(locked.records().is_empty(), "refused before guest entry");
            assert!(locked.state.runtime.unresolved_attempt.is_none());
        }
    }
}

#[test]
fn two_negotiated_half_resource_grants_never_enter_native_guest() {
    let (_dir, service, expression, _clock) = fixture_mode(false, true);
    let mut speech = SurfaceSession::with_service(
        SurfaceBinding::new(T.into(), vec![C.into()]).unwrap(),
        service.clone(),
    )
    .unwrap();
    let other = format!("surface:{}", "d".repeat(64));
    let mut speaker = SurfaceSession::with_service(
        SurfaceBinding::new(other.clone(), vec![C.into()]).unwrap(),
        service.clone(),
    )
    .unwrap();
    for (session, source, entry, resources, ops) in [
        (
            &mut speech,
            T.to_owned(),
            "speech.work",
            vec!["audio.mic"],
            vec!["speech.work_intent", "speech.work_result"],
        ),
        (
            &mut speaker,
            other,
            "speech.control",
            vec!["audio.speaker"],
            vec!["speech.speak_chunk"],
        ),
    ] {
        assert_eq!(session.send(&cbor(&json!({"type":"hello","body":{"surface":source,"offer":{"versions":["0.1"]},"clock":1000,"correlation_id":"1".repeat(32)}})).unwrap(),0),0);
        let entries = if entry == "speech.work" {
            json!([{"name":"speech.control","events":[],"reads":[],"actions":[],"exclusive":["audio.mic","audio.speaker"],"schemas":{}},
                {"name":"speech.work","events":["speech.work_intent"],"reads":[],"actions":["speech.work_result"],"exclusive":[],"schemas":{
                    "speech.work_intent":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/work-intent",
                    "speech.work_result":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/work-result"}}])
        } else {
            json!([{"name":"speech.control","events":[],"reads":[],"actions":["speech.speak_chunk"],"exclusive":["audio.speaker"],"schemas":{
            "speech.speak_chunk":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/speak-chunk"}}])
        };
        assert_eq!(session.send(&cbor(&json!({"type":"capabilities","body":{"revision":1,"clock":1000,"entries":entries,"correlation_id":"2".repeat(32)}})).unwrap(),0),0);
        assert_eq!(session.send(&cbor(&json!({"type":"grants","body":{"epoch":1,"entries":[{"coglet":C,"operations":ops,"resources":resources,"expires":1000+EXPIRES}],"correlation_id":"3".repeat(32)}})).unwrap(),0),0);
    }
    {
        let mut locked = service.lock().unwrap();
        locked.refresh_execution_source(&speech, 0).unwrap();
        locked.refresh_execution_source(&speaker, 0).unwrap();
    }
    RuntimeService::run_native(&service, &expression, 0).unwrap();
    assert!(
        service.lock().unwrap().records().is_empty(),
        "unioned names cannot authorize a half-granted speech operation"
    );
    assert!(
        service
            .lock()
            .unwrap()
            .state
            .runtime
            .unresolved_attempt
            .is_none()
    );
    assert_eq!(speech.send(&cbor(&json!({"type":"grants","body":{"epoch":2,"entries":[{"coglet":C,"operations":["speech.work_intent","speech.work_result"],"resources":["audio.mic","audio.speaker"],"expires":1000+EXPIRES}],"correlation_id":"4".repeat(32)}})).unwrap(),0),0);
    service
        .lock()
        .unwrap()
        .refresh_execution_source(&speech, 0)
        .unwrap();
    RuntimeService::run_native(&service, &expression, 0).unwrap();
    assert_eq!(
        service.lock().unwrap().records().len(),
        1,
        "positive control enters the actual native guest"
    );
}
