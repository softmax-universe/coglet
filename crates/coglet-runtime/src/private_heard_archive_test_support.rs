// Test-only producer for the authenticated receiver test. No provenance is
// assigned here: event ingress and heard read replies construct it in production.
fn archive_setup(coglet: &str) -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    setup["manifest"]["id"] = json!(coglet);
    setup["manifest"]["subscriptions"] = json!(["speech.position", "speech.start"]);
    setup["initial_files"]
        .as_object_mut()
        .unwrap()
        .retain(|p, _| !p.starts_with("/data/"));
    setup["initial_actions"] = json!([4, 7].map(|n| json!({"coglet":coglet,"id":format!("{n:x}").repeat(32),"capability":"speech.speak_chunk",
        "args":{"stream":format!("{n:x}").repeat(32),"chunk":0,"text":"hello","final":true},
        "deadline":50_000_000,"correlation_id":"5".repeat(32)})));
    setup["guest_script"]["writes"] =
        json!({"/data/derived-private":hex::encode("private-derived")});
    setup["initial_effect_ids"]["actions"] = json!(["4".repeat(32), "7".repeat(32)]);
    setup
}

fn archive_source() -> String {
    format!("surface:{}", SecretKey::from_bytes(&[70; 32]).public())
}

/// Current runtime SurfaceSession producer. Adapter grants are independent of
/// private ownership epochs, and every playback item has a real accepted action.
fn append_archive_turn(
    service: Arc<std::sync::Mutex<RuntimeService>>,
    coglet: &str,
    adapter_epoch: u64,
    seq: u64,
    item_digit: &str,
) -> u64 {
    append_archive_turn_with_error(service, coglet, adapter_epoch, seq, item_digit, false)
}
fn append_archive_turn_with_error(
    service: Arc<std::sync::Mutex<RuntimeService>>,
    coglet: &str, adapter_epoch: u64, seq: u64, item_digit: &str, private_error: bool,
) -> u64 {
    use crate::{SurfaceBinding, SurfaceSession};
    service
        .lock()
        .unwrap()
        .test_set_clock_sample(Arc::new(|| Ok(("test-boot".into(), 130))));
    let source = archive_source();
    let adapter_epoch = adapter_epoch.max(service.lock().unwrap().surface_epoch(&source) + 1);
    let item = item_digit.repeat(32);
    let mut session = SurfaceSession::with_service(
        SurfaceBinding::new(source.clone(), vec![coglet.into()]).unwrap(),
        service.clone(),
    )
    .unwrap();
    let frame = |kind: &str, body: Value| crate::cbor(&json!({"type":kind,"body":body})).unwrap();
    let schema = "https://coglet.dev/spec/messages/speech.schema.json#/$defs/";
    for (kind, body) in [
        (
            "hello",
            json!({"surface":source,"offer":{"versions":["0.1"]},"clock":1000,"correlation_id":"1".repeat(32)}),
        ),
        (
            "capabilities",
            json!({"revision":1,"clock":1000,"entries":[
            {"name":"speech.control","events":["speech.position","speech.start"],"reads":[],"actions":["speech.speak_chunk"],"exclusive":["audio.mic","audio.speaker"],"schemas":{
                "speech.position":format!("{schema}speech-position"),"speech.start":format!("{schema}speech-start"),"speech.speak_chunk":format!("{schema}speak-chunk")}},
            {"name":"speech.history","events":[],"reads":["speech.heard"],"actions":[],"exclusive":[],"schemas":{"speech.heard":format!("{schema}heard-record")}}],"correlation_id":"2".repeat(32)}),
        ),
        (
            "grants",
            json!({"epoch":adapter_epoch,"entries":[{"coglet":coglet,"operations":["speech.position","speech.start","speech.heard","speech.speak_chunk"],"resources":["audio.mic","audio.speaker"],"expires":100_000_000}],"correlation_id":"3".repeat(32)}),
        ),
    ] {
        assert_eq!(
            session.send(&frame(kind, body), 100),
            0,
            "{kind} epoch={adapter_epoch} coglet={coglet}"
        );
    }
    session.pop().unwrap();
    service
        .lock()
        .unwrap()
        .prepare_dispatch(&session, &item, 110)
        .unwrap();
    assert_eq!(
        session.send(
            &frame(
                "accept",
                json!({"id":item,"correlation_id":"5".repeat(32),"accepted":true})
            ),
            120
        ),
        0
    );
    let event = |kind: &str, n: u64, payload: Value| json!({"source":source,"seq":n,"logical_time":1200+n,"kind":kind,"payload":payload,"correlation_id":"6".repeat(32)});
    assert_eq!(session.send(&frame("event", event("speech.position", seq, json!({"stream":item,"chunk":0,"item":item,"played_ms":10,"position_ms":10,"state":"playing"}))), 130), 0);
    let raw = session.pop().expect("runtime-owned heard read");
    let request: Value = coglet_types::decode("surface-message", &raw)
        .unwrap()
        .deserialized()
        .unwrap();
    assert_eq!(request["type"], "read");
    assert_eq!(request["body"]["capability"], "speech.heard");
    assert_eq!(session.send(&frame("read_reply", json!({"correlation_id":request["body"]["correlation_id"],"ok":true,"snapshot":1,"value":{"item":item,"played_ms":10,"text":"hello"}})), 130), 0);
    // A real accepted action's terminal failure carries private observation
    // content. It must remain inside the same classified committed history,
    // never leak through the generic error/result branches of manage reads.
    if private_error {
    let mut outcome = event("action.outcome", seq + 1, json!({
        "id":item,"correlation_id":"5".repeat(32),"status":"failed",
        "error":{"code":"unavailable","message":"private-action-error-marker",
            "retryable":false,"details":{"heard":"hello-private-detail"}}
    }));
    outcome["correlation_id"] = json!("5".repeat(32));
    assert_eq!(session.send(&frame("event", outcome), 130), 0);
    }
    assert_eq!(
        session.send(
            &frame(
                "event",
                event(
                    "speech.start",
                    seq + 2,
                    json!({"utterance":format!("{:032x}", seq+1),"position_ms":0})
                )
            ),
            130
        ),
        0
    );
    let setup = archive_setup(coglet);
    let mut context = setup["inputs"].clone();
    context["budgets"] = setup["manifest"]["budgets"].clone();
    if private_error {
        context["logical_time"] = json!(1300);
    }
    let result = service
        .lock()
        .unwrap()
        .run_next(
            &context,
            &mut crate::MockEngine::new(setup["guest_script"].clone()),
        )
        .unwrap()
        .unwrap();
    result["journal"]["step"].as_u64().unwrap()
}

fn archive_snapshot(handler: &DeviceHandler, target: &str) -> (Vec<u8>, Vec<u8>) {
    let service = handler
        .inner
        .services
        .lock()
        .unwrap()
        .get(target)
        .unwrap()
        .clone();
    let mut service = service.lock().unwrap();
    let records = serde_json::to_vec(service.records()).unwrap();
    let setup = archive_setup(target);
    let archive = service
        .export_trace(&setup["inputs"]["trace_id"], 1_000_000)
        .unwrap();
    (records, crate::cbor(&archive).unwrap())
}
