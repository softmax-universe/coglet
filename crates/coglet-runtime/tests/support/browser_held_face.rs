//! Actual compiled Face behind the real detached WAL fence. This unit-level
//! trusted-install fixture is not signed-install, provider, or native-Mac proof.
use super::super::SurfaceBinding;
use super::*;
use std::sync::{Arc, Mutex, mpsc};

const FACE_GRANTS: &[&str] = &[
    "intent.request",
    "intent.cancel",
    "speech.work_result",
    "speech.speak_chunk",
];
const SPEECH_EVENTS: &[&str] = &[
    "speech.barge_in",
    "speech.end",
    "speech.start",
    "speech.work_done",
    "speech.work_intent",
];

struct HeldFace {
    engine: super::super::NativeEngine,
    entered: mpsc::Sender<()>,
    resume: mpsc::Receiver<()>,
}
impl Engine for HeldFace {
    fn metadata(&self) -> Option<Value> {
        self.engine.metadata()
    }
    fn admit(&mut self, inputs: &Value, host: &StepHost) -> Result<()> {
        self.engine.admit(inputs, host)
    }
    fn execute(&mut self, inputs: &Value, host: &mut StepHost) -> Result<EngineReport> {
        self.entered.send(()).unwrap();
        self.resume
            .recv_timeout(std::time::Duration::from_secs(30))
            .unwrap();
        self.engine.execute(inputs, host)
    }
}

fn send(session: &mut SurfaceSession, kind: &str, body: Value, now: u64) -> i32 {
    session.send(&cbor(&json!({"type":kind,"body":body})).unwrap(), now)
}
fn session(
    service: Arc<Mutex<RuntimeService>>,
    source: &str,
    owner: &str,
    speech: bool,
) -> SurfaceSession {
    let mut s = SurfaceSession::with_service(
        SurfaceBinding::new(source.into(), vec![owner.into()]).unwrap(),
        service,
    )
    .unwrap();
    assert_eq!(
        send(
            &mut s,
            "hello",
            json!({"surface":source,"offer":{"versions":["0.1"]},"clock":100,"correlation_id":"a".repeat(32)}),
            100
        ),
        0
    );
    let entries = if speech {
        let work_events = json!(["speech.work_intent", "speech.work_done"]);
        json!([
            {"name":"speech.work","events":work_events,"reads":[],"actions":["speech.work_result"],"exclusive":[],"schemas":{
                "speech.work_intent":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/work-intent",
                "speech.work_done":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/work-done",
                "speech.work_result":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/work-result"}},
            {"name":"speech.control","events":["speech.start","speech.end","speech.barge_in"],"reads":[],"actions":["speech.speak_chunk"],"exclusive":["audio.mic","audio.speaker"],"schemas":{
                "speech.start":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/speech-start",
                "speech.end":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/speech-end",
                "speech.barge_in":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/speech-barge-in",
                "speech.speak_chunk":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/speak-chunk"}}
        ])
    } else {
        let raw: Value = serde_json::from_str(include_str!(
            "../../../../spec/catalogs/intent.catalog.v2.json"
        ))
        .unwrap();
        let mut schemas = serde_json::Map::new();
        for op in ["intent.request", "intent.cancel", "intent.report"] {
            schemas.insert(op.into(), raw["operations"][op]["input"].clone());
        }
        json!([{"name":"intent.work","events":["intent.report"],"reads":[],"actions":["intent.request","intent.cancel"],"exclusive":[],"schemas":schemas}])
    };
    assert_eq!(
        send(
            &mut s,
            "capabilities",
            json!({"revision":1,"clock":101,"entries":entries,"correlation_id":"b".repeat(32)}),
            101
        ),
        0
    );
    let ops = if speech {
        json!([
            "speech.work_intent",
            "speech.work_done",
            "speech.work_result",
            "speech.start",
            "speech.end",
            "speech.barge_in",
            "speech.speak_chunk"
        ])
    } else {
        json!(["intent.request", "intent.cancel", "intent.report"])
    };
    let resources = if speech {
        json!(["audio.mic", "audio.speaker"])
    } else {
        json!([])
    };
    let epoch = s.grant_epoch() + 1;
    assert_eq!(
        send(
            &mut s,
            "grants",
            json!({"epoch":epoch,"entries":[{"coglet":owner,"operations":ops,"resources":resources,"expires":60_000_000}],"correlation_id":"c".repeat(32)}),
            102
        ),
        0
    );
    s
}

fn run_case(kind: &str) {
    let code = std::fs::read(
        std::env::var_os("COGLET_FACE_WASM").expect("qualified compiled Face required"),
    )
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let wal = dir.path().join("face-wal");
    let owner = format!("coglet:{}", iroh::SecretKey::from_bytes(&[10; 32]).public());
    let speech_source = format!("surface:{}", "c".repeat(64));
    let router_source = format!("surface:{}", "b".repeat(64));
    let binding = BrowserBinding {
        role: "browser-work/v1".into(),
        browser_executor: format!("coglet:{}", "e".repeat(64)),
        // Origin only consumes this executor pin; no executor output is injected.
        wasm_sha256: "a".repeat(64),
        browser_adapter: format!("surface:{}", "f".repeat(64)),
        intent_catalog_sha256: INTENT_PIN.into(),
        browser_catalog_sha256: BROWSER_PIN.into(),
        generation: 1,
    };
    let cases: Value =
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    let manifest = json!({"version":"1.0","id":owner,"subscriptions":["speech.work_intent","intent.report","speech.start","speech.end","speech.barge_in","speech.work_done"],"required_capabilities":FACE_GRANTS,"exclusive_outputs":["audio.mic","audio.speaker"],"budgets":{"compute":1_000_000_000,"compute_mode":coglet_engine_wamr::COMPUTE_MODE,"memory_pages":1024,"wall_time_us":20_000_000,"max_events":16,"host_bytes":64_000_000}});
    setup["manifest"] = manifest.clone();
    setup["initial_actions"] = json!([]);
    setup["initial_effect_ids"] = json!({"actions":[],"timers":[],"llm_requests":[]});
    setup["initial_files"] = json!({
        "/code/bin/step.wasm":hex::encode(&code),
        "/code/face/identity.json":hex::encode(serde_json::to_vec(&json!({"coglet":owner})).unwrap()),
        "/code/face/work.json":hex::encode(serde_json::to_vec(&json!({"catalog_sha256":INTENT_PIN,"speech_source":speech_source,"router_source":router_source,"executor":binding.browser_executor,"timeout_us":29_999_890,"browser":binding})).unwrap())
    });
    // Trusted-host build metadata, as in the signed Face test fixture. The
    // executable bytes and both executable digests are the actual compiled guest.
    let provenance = cbor(&json!({"version":"2.0","source_tree":"ab".repeat(32),
        "recipe_sha256":"11".repeat(32),"policy_sha256":"22".repeat(32),
        "transform_sha256":"33".repeat(32),"original_sha256":digest(&code),
        "rewritten_sha256":digest(&code)}))
    .unwrap();
    setup["initial_files"]["/code/build/provenance.cbor"] = json!(hex::encode(provenance));
    let catalog = super::super::TrustedExtensionCatalog::from_pinned_bytes(
        include_bytes!("../../../../spec/catalogs/intent.catalog.v2.json"),
        INTENT_PIN,
    )
    .unwrap();
    let scope = super::super::execution::ReceiptScope {
        actor: "local".into(),
        ticket: None,
        method: "hub.install".into(),
    };
    let mut service = RuntimeService::open_for_install_with_catalog(
        &wal,
        &setup,
        128,
        catalog.clone(),
        (
            &json!({"live_commit":"0".repeat(40)}),
            &"f".repeat(32),
            &scope,
        ),
        None,
        &|| Ok(1),
    )
    .unwrap();
    service.managed_start().unwrap();
    service
        .private_provision_owner(
            &speech_source,
            SPEECH_EVENTS.iter().map(|s| (*s).into()).collect(),
            Default::default(),
        )
        .unwrap();
    let shared = Arc::new(Mutex::new(service));
    let router = session(shared.clone(), &router_source, &owner, false);
    let mut speech = session(shared.clone(), &speech_source, &owner, true);
    let mut context = setup["inputs"].clone();
    context["coglet"] = json!(owner);
    context["budgets"] = manifest["budgets"].clone();
    context["grants"] = json!(FACE_GRANTS);
    context["logical_time"] = json!(110);
    let mut engine =
        super::super::NativeEngine::new(code, &manifest["budgets"], 128 * 1024 * 1024, 256 * 1024)
            .unwrap();
    let mut seq = 1;
    let mut playback = None;
    if kind == "speech.barge_in" {
        assert_eq!(
            send(
                &mut speech,
                "event",
                event(
                    &speech_source,
                    "speech.start",
                    seq,
                    json!({"utterance":"a".repeat(32),"position_ms":0})
                ),
                103
            ),
            0
        );
        seq += 1;
        assert_eq!(
            send(
                &mut speech,
                "event",
                event(
                    &speech_source,
                    "speech.end",
                    seq,
                    json!({"utterance":"a".repeat(32),"revision":1,"text":"Portable playback fixture.","position_ms":1})
                ),
                104
            ),
            0
        );
        seq += 1;
        let output = shared
            .lock()
            .unwrap()
            .run_next(&context, &mut engine)
            .unwrap()
            .unwrap();
        let spoken = output["journal"]["actions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["capability"] == "speech.speak_chunk")
            .unwrap()
            .clone();
        {
            let mut s = shared.lock().unwrap();
            s.prepare_dispatch(&speech, spoken["id"].as_str().unwrap(), 111)
                .unwrap();
            s.record_surface_accept(&speech, &json!({"id":spoken["id"],"correlation_id":spoken["correlation_id"],"accepted":true}),112).unwrap();
        }
        assert_eq!(
            send(
                &mut speech,
                "event",
                event(
                    &speech_source,
                    "speech.start",
                    seq,
                    json!({"utterance":"b".repeat(32),"position_ms":2})
                ),
                113
            ),
            0
        );
        seq += 1;
        playback = Some(spoken);
        context["logical_time"] = json!(120);
    }
    let intent = json!({"turn":"2".repeat(32),"call":"3".repeat(32),"epoch":1,"name":"face.do","arguments":{"app":"browser","request":"open https://example.com/"}});
    assert_eq!(
        send(
            &mut speech,
            "event",
            event(&speech_source, "speech.work_intent", seq, intent),
            120
        ),
        0
    );
    seq += 1;
    let (run, highwater) = {
        let mut s = shared.lock().unwrap();
        assert!(
            s.state
                .runtime
                .pending_actions
                .values()
                .all(|a| a["capability"] != "intent.request"),
            "FIRST request-producing wake must not have a pending request"
        );
        let highwater = s.state.surface_sequences.clone();
        (s.prepare_detached(&context).unwrap().unwrap(), highwater)
    };
    let (entered, entry) = mpsc::channel();
    let (resume, wait) = mpsc::channel();
    let worker = shared.clone();
    let thread = std::thread::spawn(move || {
        let mut held = HeldFace {
            engine,
            entered,
            resume: wait,
        };
        let result =
            RuntimeService::execute_detached(&worker, run, &mut held, &|f| f(), &|_, _| Ok(()));
        worker.lock().unwrap().detached_execution = false;
        result
    });
    entry
        .recv_timeout(std::time::Duration::from_secs(10))
        .unwrap();
    if kind == "restart" {
        // Preserve the real durable unresolved cut before the original worker
        // finishes. Its later authenticated observation is recovery evidence,
        // not invented actions or permission to resume the original request.
        let checkpoint = dir.path().join("unresolved.wal");
        std::fs::copy(&wal, &checkpoint).unwrap();
        resume.send(()).unwrap();
        thread.join().unwrap().unwrap();
        let record = shared.lock().unwrap().records().last().unwrap().clone();
        let mut reopened =
            RuntimeService::open_with_catalog(&checkpoint, &setup, 128, catalog).unwrap();
        assert!(reopened.state.runtime.unresolved_attempt.is_some());
        assert!(
            !reopened
                .state
                .browser_custody
                .retired_origin_attempt_calls
                .is_empty()
        );
        reopened.recover_attempt(&record).unwrap();
        let request = reopened
            .state
            .runtime
            .pending_actions
            .values()
            .find(|a| a["capability"] == "intent.request")
            .unwrap()
            .clone();
        let id = request["id"].as_str().unwrap();
        assert!(reopened.state.browser_custody.retired_reports.contains(id));
        assert!(
            reopened
                .state
                .browser_custody
                .retired_origin_attempt_calls
                .is_empty()
        );
        // Deliberately probe with the exact retained original-epoch session,
        // before ANY lifecycle event, grant change, or new link negotiation.
        let error = reopened.prepare_dispatch(&router, id, 131).unwrap_err();
        assert!(
            error.contains("retired") || error.contains("fenced"),
            "{error}"
        );
        assert!(!reopened.state.dispatches.contains_key(id));
        return;
    }
    let payload = match kind {
        "speech.start" => json!({"utterance":"e".repeat(32),"position_ms":3}),
        "speech.barge_in" => {
            let p = playback.as_ref().unwrap();
            json!({"utterance":"b".repeat(32),"stream":p["args"]["stream"],"item":p["id"],"played_ms":0,"position_ms":3,"reflex":"ducked"})
        }
        "speech.work_done" => {
            json!({"turn":"2".repeat(32),"call":"3".repeat(32),"epoch":1,"status":"cancelled","value":{"code":"cancelled","message":"Cancelled.","retryable":false}})
        }
        _ => {
            json!({"turn":"4".repeat(32),"call":"5".repeat(32),"epoch":2,"name":"face.do","arguments":{"app":"browser","request":"open https://example.com/"}})
        }
    };
    let frame = event(&speech_source, kind, seq, payload);
    let status = send(&mut speech, "event", frame.clone(), 130);
    // Release before assertions so a failed regression never strands a worker.
    let unchanged = shared.lock().unwrap().state.surface_sequences == highwater;
    resume.send(()).unwrap();
    thread.join().unwrap().unwrap();
    assert_eq!(status, 1, "{kind}: authenticated ingress must backpressure");
    assert!(
        unchanged,
        "{kind}: backpressure cannot consume the lifecycle sequence"
    );
    assert!(!speech.is_closed());
    let request = {
        let mut s = shared.lock().unwrap();
        let request = s
            .state
            .runtime
            .pending_actions
            .values()
            .find(|a| a["capability"] == "intent.request")
            .expect("actual compiled Face request")
            .clone();
        let id = request["id"].as_str().unwrap();
        let dispatch = s.prepare_dispatch(&router, id, 131);
        assert!(
            dispatch.is_err(),
            "{kind}: request must be fenced BEFORE lifecycle retry"
        );
        let error = dispatch.unwrap_err();
        assert!(
            error.contains("retired") || error.contains("fenced"),
            "{kind}: {error}"
        );
        assert_eq!(s.state.surface_sequences, highwater);
        request
    };
    assert_eq!(
        send(&mut speech, "event", frame, 132),
        0,
        "{kind}: exact unconsumed lifecycle frame must remain admissible"
    );
    let id = request["id"].as_str().unwrap();
    assert!(
        shared
            .lock()
            .unwrap()
            .prepare_dispatch(&router, id, 133)
            .is_err()
    );
    drop(router);
    drop(speech);
    drop(
        Arc::try_unwrap(shared)
            .ok()
            .expect("all worker/session owners released")
            .into_inner()
            .unwrap(),
    );
    let mut reopened = RuntimeService::open_with_catalog(&wal, &setup, 128, catalog).unwrap();
    reopened.managed_start().unwrap();
    assert!(reopened.state.browser_custody.retired_reports.contains(id));
    // A fresh negotiated adapter, not an old Arc masquerading as a restart.
    let shared = Arc::new(Mutex::new(reopened));
    let router = session(shared.clone(), &router_source, &owner, false);
    assert!(
        shared
            .lock()
            .unwrap()
            .prepare_dispatch(&router, id, 140)
            .is_err(),
        "{kind}: reopening must not revive the original request"
    );
}

#[test]
#[ignore = "requires COGLET_FACE_WASM qualified compiled Face artifact"]
fn compiled_face_first_request_held_detached_speech_start() {
    run_case("speech.start");
}
#[test]
#[ignore = "requires COGLET_FACE_WASM qualified compiled Face artifact"]
fn compiled_face_first_request_held_detached_barge_in() {
    run_case("speech.barge_in");
}
#[test]
#[ignore = "requires COGLET_FACE_WASM qualified compiled Face artifact"]
fn compiled_face_first_request_held_detached_work_done() {
    run_case("speech.work_done");
}
#[test]
#[ignore = "requires COGLET_FACE_WASM qualified compiled Face artifact"]
fn compiled_face_first_request_held_detached_higher_epoch() {
    run_case("speech.work_intent");
}

#[test]
#[ignore = "requires COGLET_FACE_WASM qualified compiled Face artifact"]
fn compiled_face_first_request_held_detached_restart_before_reconciliation() {
    run_case("restart");
}
