//! Actual compiled terminal through the supervisor's finite original driver.
//! Signed installed guests are real; browser/TLS/enrollment remain fixtures.
use super::*;
use coglet_runtime::{NativeBrowserControlHandle, RuntimeService};

pub(super) trait OriginalControl {
    fn exchange(&self, bytes: &[u8]) -> Vec<u8>;
}
impl OriginalControl for NativeBrowserControlHandle {
    fn exchange(&self, bytes: &[u8]) -> Vec<u8> {
        let mut output = vec![0; 16_384];
        let mut written = 0;
        // SAFETY: original live native handoff, serialized borrower, disjoint buffers.
        let status = unsafe {
            (self.request)(
                self.context,
                bytes.as_ptr(),
                bytes.len(),
                output.as_mut_ptr(),
                output.len(),
                &mut written,
            )
        };
        assert_eq!(status, 0, "native original control");
        output.truncate(written);
        output
    }
}
impl OriginalControl for Mutex<std::os::unix::net::UnixStream> {
    fn exchange(&self, bytes: &[u8]) -> Vec<u8> {
        let mut stream = self.lock().unwrap();
        stream
            .write_all(&((bytes.len() + 1) as u32).to_be_bytes())
            .unwrap();
        stream.write_all(b"R").unwrap();
        stream.write_all(bytes).unwrap();
        let mut header = [0; 4];
        stream.read_exact(&mut header).unwrap();
        let length = u32::from_be_bytes(header) as usize;
        assert!((1..=16_384).contains(&length));
        let mut reply = vec![0; length];
        stream.read_exact(&mut reply).unwrap();
        reply
    }
}
fn request(handle: &impl OriginalControl, value: Value) -> Value {
    serde_json::from_slice(&handle.exchange(&serde_json::to_vec(&value).unwrap())).unwrap()
}
fn frames(handle: &impl OriginalControl, messages: Vec<Value>) {
    let frames: Vec<_> = messages
        .into_iter()
        .map(|m| hex::encode(coglet_runtime::cbor(&m).unwrap()))
        .collect();
    let reply = request(handle, json!({"op":"frames","frames":frames}));
    for frame in reply["frames"].as_array().unwrap() {
        let raw = hex::decode(frame.as_str().unwrap()).unwrap();
        let message: Value = coglet_types::decode_profile(&raw)
            .unwrap()
            .deserialized()
            .unwrap();
        assert!(
            matches!(message["type"].as_str(), Some("hello_reply" | "health")),
            "no raw result on control channel"
        );
    }
}

fn assert_remote_acks(store: &Store, request: &str, acknowledged: bool) {
    assert_eq!(
        store.work_browser_assignment_acknowledged(request).unwrap(),
        acknowledged
    );
    assert_eq!(
        store.work_browser_report_acknowledged(request).unwrap(),
        acknowledged
    );
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn run(
    env: &Env,
    handler: &DeviceHandler,
    owner: &str,
    origin: &Arc<Mutex<RuntimeService>>,
    browser: &mut std::os::unix::net::UnixStream,
    supervisor: &mut BrowserInstalledSupervisor,
    handle: &impl OriginalControl,
    provider_peer: provider_peer::Peer,
    deny_disclosure: bool,
    remote: Option<&RemoteHub>,
) {
    let source = format!("surface:{}", key(175, 4).public());
    let now = || origin.lock().unwrap().supervised_clock_mapping().unwrap().0;
    frames(
        handle,
        vec![
            json!({"type":"hello","body":{"surface":source,"offer":{"versions":["0.2","0.1"]},"clock":now(),"correlation_id":"a".repeat(32)}}),
            json!({"type":"capabilities","body":{"revision":1,"clock":now(),"entries":[
            {"name":"speech.work","events":["speech.work_intent"],"reads":[],"actions":["speech.work_result"],"exclusive":[],"schemas":{
                "speech.work_intent":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/work-intent",
                "speech.work_result":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/work-result"}},
            {"name":"speech.control","events":["speech.start","speech.end","speech.barge_in"],"reads":[],"actions":["speech.speak_chunk"],"exclusive":["audio.mic","audio.speaker"],"schemas":{
                "speech.start":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/speech-start",
                "speech.end":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/speech-end",
                "speech.barge_in":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/speech-barge-in",
                "speech.speak_chunk":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/speak-chunk"}}
        ],"correlation_id":"b".repeat(32)}}),
            json!({"type":"grants","body":{"epoch":1,"entries":[{"coglet":owner,"operations":["speech.work_intent","speech.work_result","speech.start","speech.end","speech.barge_in","speech.speak_chunk"],"resources":["audio.mic","audio.speaker"],"expires":now()+60_000_000}],"correlation_id":"c".repeat(32)}}),
        ],
    );
    let turn = "2".repeat(32);
    request(
        handle,
        json!({"op":"barrier","position":{"source":source,"next_sequence":0,"grant_epoch":1,"work_epoch":1},"frames":[]}),
    );
    let metadata = request(
        handle,
        json!({"op":"admit","source":source,"owner":owner,"grant_epoch":1,"work_epoch":1,"sequence":0,"logical_time":now(),"correlation_id":"d".repeat(32),"turn":turn}),
    );
    let call = metadata["call"].as_str().unwrap();
    assert_eq!(request(handle, json!({"op":"terminal"})), Value::Null);
    let mut peer = super::super::denial::browser_peer::Peer::default();
    let mut approved = None;
    let mut awaiting_disclosure = 0;
    let mut waiting_for_execution = 0;
    let until = std::time::Instant::now() + Duration::from_secs(25);
    loop {
        assert!(
            std::time::Instant::now() < until,
            "compiled original terminal deadline"
        );
        let clock = now();
        let health = json!({"type":"health","body":{"state":"ready","clock":clock,"pending":0,"correlation_id":"f".repeat(32)}});
        frames(handle, vec![health.clone()]);
        let bytes = coglet_runtime::cbor(&health).unwrap();
        browser
            .write_all(&(bytes.len() as u32).to_be_bytes())
            .unwrap();
        browser.write_all(&bytes).unwrap();
        // Match the receiver driver, which polls off the async worker.
        tokio::task::block_in_place(|| supervisor.poll()).unwrap();
        if approved.is_none() {
            let pending = supervisor.administrator_pending().unwrap();
            if let Some(id) = pending["execution"].as_array().unwrap().first() {
                let id = id.as_str().unwrap().to_owned();
                assert!(
                    pending["disclosure"]
                        .as_array()
                        .unwrap()
                        .contains(&json!(id))
                );
                if let Some(remote) = remote {
                    assert_remote_acks(&remote.store, &id, false);
                    peer.respond(browser, now());
                    assert!(peer.operations.is_empty(), "effect before consent");
                    assert_eq!(request(handle, json!({"op":"terminal"})), Value::Null);
                    waiting_for_execution += 1;
                    if waiting_for_execution < 6 {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                        continue;
                    }
                }
                // Explicit TEST administrator decision: not deployment consent.
                supervisor.administrator_decide(&id, false, true).unwrap();
                assert!(supervisor.administrator_decide(&id, false, true).is_err());
                approved = Some(id);
            }
        }
        peer.respond(browser, now());
        let terminal = request(handle, json!({"op":"terminal"}));
        if !terminal.is_null() {
            if let Some(remote) = remote {
                assert_remote_acks(&remote.store, approved.as_deref().unwrap(), true);
            }
            assert_eq!(
                terminal, metadata,
                "exact post-WAL metadata after final writer"
            );
            break;
        }
        let pending = supervisor
            .drive_original(|provider, _, _| {
                Ok((approved.is_some() && provider.terminal_pending(call)?, None))
            })
            .unwrap();
        if pending {
            awaiting_disclosure += 1;
            if awaiting_disclosure <= 3 {
                assert!(
                    !supervisor
                        .drive_original(|provider, _, _| {
                            Ok((provider.terminal_disclosure_ready(call)?, None))
                        })
                        .unwrap(),
                    "undecided disclosure is pending, not retirement or a lease"
                );
            } else if awaiting_disclosure == 4 {
                supervisor
                    .administrator_decide(approved.as_deref().unwrap(), true, !deny_disclosure)
                    .unwrap();
                assert!(
                    supervisor
                        .administrator_decide(approved.as_deref().unwrap(), true, deny_disclosure)
                        .is_err(),
                    "independent disclosure decision is immutable"
                );
            }
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let id = approved.unwrap();
    assert!(origin.lock().unwrap().browser_report_receipt(&id).is_ok());
    let executor = handler
        .share_service(&format!("coglet:{}", key(175, 6).public()))
        .unwrap();
    assert!(
        executor
            .lock()
            .unwrap()
            .browser_assignment_receipt(&id)
            .is_ok()
    );
    assert_eq!(peer.operations, ["browser.open", "browser.keep"]);
    provider_peer.start.send(false).unwrap();
    assert_eq!(
        request(handle, json!({"op":"terminal"})),
        Value::Null,
        "exactly one SDK settlement"
    );
    assert!(
        supervisor.publish_original_terminal(call).is_err(),
        "no re-preparation after terminal"
    );
    assert!(
        supervisor.poll().is_err(),
        "failed duplicate retires original owner"
    );
    supervisor.retire(StopReason::Stop).unwrap();
    let wire = provider_peer.done.join().unwrap();
    let text = super::super::denial::decode_provider_frames(&wire);
    assert!(
        awaiting_disclosure >= 4,
        "decision occurs after actual compiled terminal"
    );
    if deny_disclosure {
        assert!(!text.contains("Opened the requested page."));
        assert!(text.contains("permission_denied") && text.contains("work failed"));
    } else {
        assert_eq!(text.matches("Opened the requested page.").count(), 1);
    }
    assert!(text.contains("fixture-original-call"));
    assert!(!text.contains("https://") && !text.contains("CANARY") && !text.contains("started"));
    if remote.is_some() {
        return;
    }
    let db = rusqlite::Connection::open(env.root.join("authority.sqlite")).unwrap();
    assert_eq!(
        db.query_row("SELECT state FROM browser_supervisor", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "retired"
    );
}
