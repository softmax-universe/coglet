//! A private-authority denial control using the actual compiled Face request and
//! ordinary installed router. No provider connection, human opt-in or typed
//! native browser executor exists in this fixture; none is inferred.
use super::*;
use coglet_runtime::{RuntimeService, SurfaceBinding, SurfaceSession};

fn send_speech(
    session: &mut SurfaceSession,
    runtime: &Arc<Mutex<RuntimeService>>,
    kind: &str,
    body: Value,
) {
    let now = runtime
        .lock()
        .unwrap()
        .supervised_clock_mapping()
        .unwrap()
        .0;
    assert_eq!(
        session.send(
            &coglet_runtime::cbor(&json!({"type":kind,"body":body})).unwrap(),
            now
        ),
        0,
        "{kind}"
    );
    while let Some(raw) = session.pop() {
        let message: Value = coglet_types::decode_profile(&raw)
            .unwrap()
            .deserialized()
            .unwrap();
        assert!(
            matches!(message["type"].as_str(), Some("hello_reply" | "health")),
            "no fabricated started/work result"
        );
    }
}
pub(super) async fn deny_without_execution_approval(
    env: &Env,
    handler: &DeviceHandler,
    owner: &str,
    router: &mut coglet_hub::browser_installed_router::BrowserInstalledRouter,
    peer: &mut std::os::unix::net::UnixStream,
) {
    let runtime = handler.share_service(owner).unwrap();
    // The exact source is signed in Face's installed config (fixture seed 175).
    let source = format!("surface:{}", key(175, 4).public());
    handler
        .provision_private_owner(
            owner,
            &source,
            vec!["speech.work_intent".into()],
            Default::default(),
        )
        .await
        .unwrap();
    let mut speech = SurfaceSession::with_service(
        SurfaceBinding::new(source.clone(), vec![owner.into()]).unwrap(),
        runtime.clone(),
    )
    .unwrap();
    let now = || {
        runtime
            .lock()
            .unwrap()
            .supervised_clock_mapping()
            .unwrap()
            .0
    };
    send_speech(
        &mut speech,
        &runtime,
        "hello",
        json!({"surface":source,"offer":{"versions":["0.2","0.1"]},"clock":now(),"correlation_id":"a".repeat(32)}),
    );
    send_speech(
        &mut speech,
        &runtime,
        "capabilities",
        json!({"revision":1,"clock":now(),"entries":[{"name":"speech.work","events":["speech.work_intent"],"reads":[],"actions":["speech.work_result"],"exclusive":[],"schemas":{
        "speech.work_intent":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/work-intent",
        "speech.work_result":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/work-result"}}, {"name":"speech.control","events":["speech.start","speech.end","speech.barge_in"],"reads":[],"actions":["speech.speak_chunk"],"exclusive":["audio.mic","audio.speaker"],"schemas":{
        "speech.start":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/speech-start",
        "speech.end":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/speech-end",
        "speech.barge_in":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/speech-barge-in",
        "speech.speak_chunk":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/speak-chunk"}}],"correlation_id":"b".repeat(32)}),
    );
    send_speech(
        &mut speech,
        &runtime,
        "grants",
        json!({"epoch":1,"entries":[{"coglet":owner,"operations":["speech.work_intent","speech.work_result","speech.start","speech.end","speech.barge_in","speech.speak_chunk"],"resources":["audio.mic","audio.speaker"],"expires":now()+30_000_000}],"correlation_id":"c".repeat(32)}),
    );
    // Native aggregation requires the complete live speech contributor as well
    // as the router, even when this wake uses only speech.work_intent.
    send_speech(
        &mut speech,
        &runtime,
        "health",
        json!({"state":"ready","clock":now(),"pending":0,"correlation_id":"e".repeat(32)}),
    );
    let logical = now();
    send_speech(
        &mut speech,
        &runtime,
        "event",
        json!({"source":source,"kind":"speech.work_intent","seq":1,"logical_time":logical,"correlation_id":"d".repeat(32),"payload":{"turn":"2".repeat(32),"call":"3".repeat(32),"epoch":1,"name":"face.do","arguments":{"app":"browser","request":"open https://example.com/"}}}),
    );
    let mut denied = false;
    // The real wake releases coordinator custody but this poll still waits for
    // its bounded execution; repeated polling is not a substitute for source
    // leases. Maintain both actual fixture peers, never extend production leases.
    let until = std::time::Instant::now() + Duration::from_secs(15);
    while std::time::Instant::now() < until {
        send_speech(
            &mut speech,
            &runtime,
            "health",
            json!({"state":"ready","clock":now(),"pending":0,"correlation_id":"e".repeat(32)}),
        );
        let bytes = coglet_runtime::cbor(&json!({"type":"health","body":{"state":"ready","clock":now(),"pending":0,"correlation_id":"f".repeat(32)}})).unwrap();
        peer.write_all(&(bytes.len() as u32).to_be_bytes()).unwrap();
        peer.write_all(&bytes).unwrap();
        if let Err(error) = router.poll() {
            eprintln!("unapproved owner retired: {error:?}");
            denied = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        denied,
        "private execution absence must retire, not act or invent success"
    );
    let db = rusqlite::Connection::open(env.root.join("authority.sqlite")).unwrap();
    let requests: i64 = db.query_row("SELECT COUNT(*) FROM work_adapter_actions WHERE coglet=?1 AND capability='intent.request' AND accepted=1", [owner], |r| r.get(0)).unwrap();
    assert_eq!(
        requests, 1,
        "actual compiled Face request reached ordinary Store admission"
    );
    let completed: i64 = db.query_row("SELECT COUNT(*) FROM work_adapter_actions WHERE capability='intent.complete' AND accepted=1", [], |r| r.get(0)).unwrap();
    assert_eq!(
        completed, 0,
        "no completion without independent private execution approval"
    );
}
