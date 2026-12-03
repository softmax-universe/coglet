//! Actual native-Wasm entry held after its durable fence while a second
//! authenticated source offers an event. No sleeps select the interleaving.
use super::*;
const T: &str = "surface:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

fn observation_session(service: &Arc<Mutex<RuntimeService>>) -> SurfaceSession {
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
        self.resume
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        self.engine.execute(inputs, host)
    }
}
#[test]
fn other_source_event_is_backpressured_without_sequence_copy_during_native_guest() {
    let (_dir, service, expression, _clock) = fixture_with_subscription(true);
    let mut observation = observation_session(&service);
    let (run, config, engine) = {
        let mut locked = service.lock().unwrap();
        locked.refresh_execution_source(&expression, 0).unwrap();
        locked.refresh_execution_source(&observation, 0).unwrap();
        let (grants, _) = locked.native_execution_grants(0).unwrap().unwrap();
        let config = &locked.native.as_ref().unwrap().0;
        let context = json!({"trace_id":config.trace_id,"logical_time":0,"seed":7,"budgets":locked.state.runtime.manifest["budgets"],"grants":grants,"boundary":[]});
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
