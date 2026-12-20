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
    deny_execution: bool,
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
    let admit = |sequence, correlation: &str| {
        request(
            handle,
            json!({"op":"barrier","position":{"source":source,"next_sequence":sequence,
            "grant_epoch":1,"work_epoch":1},"frames":[]}),
        );
        request(
            handle,
            json!({"op":"admit","source":source,"owner":owner,"grant_epoch":1,
            "work_epoch":1,"sequence":sequence,"logical_time":now(),"correlation_id":correlation,
            "turn":turn}),
        )
    };
    let metadata = admit(0, &"d".repeat(32));
    let call = metadata["call"].as_str().unwrap();
    let two_calls = deny_disclosure && remote.is_some() && !deny_execution;
    let mut second = two_calls.then(|| {
        let end = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            let frame = request(handle, json!({"op":"receive_media"}));
            if !frame.is_null() {
                break;
            }
            assert!(std::time::Instant::now() < end, "second native TLS call");
            std::thread::yield_now();
        }
        admit(1, &"e".repeat(32))
    });
    let mut first_settled = false;
    let mut declined = false;
    let mut second_approved = None;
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
        let progressed = tokio::task::block_in_place(|| supervisor.poll()).unwrap();
        let boundary = supervisor
            .drive_original(|_, _, router| Ok((router.last_boundary(), None)))
            .unwrap();
        if approved.is_none() {
            let pending = supervisor.administrator_pending().unwrap();
            let original_request = supervisor
                .drive_original(|provider, _, _| Ok((provider.bind_committed_request(call)?, None)))
                .unwrap();
            if let Some(id) = original_request.filter(|id| {
                pending["execution"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(id))
            }) {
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
                supervisor
                    .administrator_decide(&id, false, !deny_execution)
                    .unwrap();
                assert!(supervisor.administrator_decide(&id, false, true).is_err());
                if remote.is_some() && !two_calls {
                    supervisor
                        .administrator_decide(&id, true, !deny_execution)
                        .unwrap();
                }
                approved = Some(id);
            }
        }
        if two_calls && boundary == "browser_effect_waiting_disclosure" && !declined {
            assert!(peer.operations.is_empty());
            supervisor
                .administrator_decide(approved.as_deref().unwrap(), true, false)
                .unwrap();
            declined = true;
        } else if declined
            && progressed
            && boundary == "browser_prepare"
            && second_approved.is_none()
        {
            let pending = supervisor.administrator_pending().unwrap();
            let id = pending["execution"][0].as_str().unwrap();
            supervisor.administrator_decide(id, false, true).unwrap();
            supervisor.administrator_decide(id, true, true).unwrap();
            second_approved = Some(id.to_owned());
        }
        peer.respond(browser, now());
        let terminal = request(handle, json!({"op":"terminal"}));
        if !terminal.is_null() {
            if terminal == metadata && !first_settled {
                if let Some(remote) = remote.filter(|_| !deny_execution) {
                    assert_remote_acks(&remote.store, approved.as_deref().unwrap(), true);
                }
                first_settled = true;
            } else {
                assert_eq!(Some(terminal), second.take());
                assert_remote_acks(
                    &remote.unwrap().store,
                    second_approved.as_deref().unwrap(),
                    true,
                );
            }
            if first_settled && second.is_none() {
                break;
            }
        }
        if remote.is_some() {
            tokio::time::sleep(Duration::from_millis(5)).await;
            continue;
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
    if deny_execution {
        assert!(
            peer.operations.is_empty(),
            "denied execution must never open or keep"
        );
        assert!(origin.lock().unwrap().browser_report_receipt(&id).is_err());
        provider_peer.start.send(false).unwrap();
        assert_eq!(request(handle, json!({"op":"terminal"})), Value::Null);
        supervisor.retire(StopReason::Stop).unwrap();
        let text =
            super::super::denial::decode_provider_frames(&provider_peer.done.join().unwrap());
        assert!(text.contains("fixture-original-call"));
        assert_eq!(text.matches("deadline_exceeded").count(), 1);
        assert!(text.contains("effect unknown") && text.contains("retryable"));
        assert!(
            !text.contains("Opened the requested page.")
                && !text.contains("https://")
                && !text.contains("CANARY")
                && !text.contains("started")
        );
        return;
    }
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
    assert!(remote.is_some() || awaiting_disclosure >= 4);
    if two_calls {
        assert!(declined && second_approved.is_some());
        assert!(text.contains("permission_denied") && text.contains("fixture-second-call"));
        assert_eq!(text.matches("Opened the requested page.").count(), 1);
        let db = rusqlite::Connection::open(env.root.join("remote-hub/kernel.db")).unwrap();
        let polls: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM work_browser_polls WHERE request=? AND kind='effect'",
                [&id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(polls, 0, "denied original never entered the browser");
    } else if deny_disclosure {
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
