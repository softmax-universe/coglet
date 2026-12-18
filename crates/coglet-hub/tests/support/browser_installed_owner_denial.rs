//! Actual compiled Face/consumer request through the ordinary installed router.
//! The optional original TLS/provider peer and browser actuator are fixtures;
//! neither human enrollment, typed S4a nor live provider acceptance is inferred.
use super::*;
use coglet_runtime::{RuntimeService, SurfaceBinding, SurfaceSession};
#[path = "browser_installed_owner_peer.rs"]
pub(super) mod browser_peer;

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
fn speech_health(session: &mut SurfaceSession, runtime: &Arc<Mutex<RuntimeService>>) {
    let clock = runtime
        .lock()
        .unwrap()
        .supervised_clock_mapping()
        .unwrap()
        .0;
    send_speech(
        session,
        runtime,
        "health",
        json!({"state":"ready","clock":clock,"pending":0,"correlation_id":"e".repeat(32)}),
    );
}
#[allow(clippy::too_many_arguments)]
pub(super) async fn drive_compiled_request(
    env: &Env,
    handler: &DeviceHandler,
    owner: &str,
    router: &mut coglet_hub::browser_installed_router::BrowserInstalledRouter,
    peer: &mut std::os::unix::net::UnixStream,
    mode: &str,
    provider_connection: Option<(
        coglet_runtime::NativeBrowserProviderConnection,
        provider_peer::Peer,
    )>,
    mut pressure: std::os::unix::net::UnixStream,
) {
    let approve_fixture_execution = mode != "owner-unapproved";
    let with_provider_fixture = mode.starts_with("owner-provider");
    let complete_fixture_browser = mode == "owner-complete" || with_provider_fixture;
    let external_browser = mode == "owner-provider-swift";
    let runtime = handler.share_service(owner).unwrap();
    let source = format!("surface:{}", key(175, 4).public());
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
        json!({"epoch":1,"entries":[{"coglet":owner,"operations":["speech.work_intent","speech.work_result","speech.start","speech.end","speech.barge_in","speech.speak_chunk"],"resources":["audio.mic","audio.speaker"],"expires":now()+60_000_000}],"correlation_id":"c".repeat(32)}),
    );
    // Native aggregation requires the complete live speech contributor as well
    // as the router, even when this wake uses only speech.work_intent.
    speech_health(&mut speech, &runtime);
    let logical = now();
    let mut provider_fixture = if with_provider_fixture {
        let (connection, peer) = provider_connection.unwrap();
        let mut host = coglet_runtime::InstalledBrowserProvider::attach(
            handler.clone(),
            owner.into(),
            connection,
        )
        .unwrap();
        let work = host
            .admit_original_call(
                &speech,
                "fixture-original-call",
                &"2".repeat(32),
                1,
                1,
                logical,
                &"d".repeat(32),
            )
            .unwrap();
        assert!(host.bind_committed_request(&work.call).unwrap().is_none());
        Some((host, work, peer))
    } else {
        None
    };
    if !with_provider_fixture {
        send_speech(
            &mut speech,
            &runtime,
            "event",
            json!({"source":source,"kind":"speech.work_intent","seq":1,"logical_time":logical,"correlation_id":"d".repeat(32),"payload":{"turn":"2".repeat(32),"call":"3".repeat(32),"epoch":1,"name":"face.do","arguments":{"app":"browser","request":"open https://example.com/"}}}),
        );
    }
    if !external_browser {
        let health = coglet_runtime::cbor(&json!({"type":"health","body":{"state":"ready","clock":now(),"pending":0,"correlation_id":"f".repeat(32)}})).unwrap();
        for _ in 0..8 {
            peer.write_all(&(health.len() as u32).to_be_bytes())
                .unwrap();
            peer.write_all(&health).unwrap();
        }
        // A full receive batch yields before the first compiled wake.
        assert!(!router.poll().unwrap());
        assert_eq!(router.last_boundary(), "browser_control");
    }
    let mut waiting_polls = 0;
    let mut approved_request = None;
    let mut approved_polls = 0;
    let mut browser_peer = browser_peer::Peer::default();
    let mut report_received = false;
    let mut blocked = None;
    let mut prepared = false;
    let mut resumed = false;
    // Service actual fixture peers between finite phases, without extending leases.
    let until = std::time::Instant::now() + Duration::from_secs(25);
    while std::time::Instant::now() < until {
        speech_health(&mut speech, &runtime);
        let bytes = coglet_runtime::cbor(&json!({"type":"health","body":{"state":"ready","clock":now(),"pending":0,"correlation_id":"f".repeat(32)}})).unwrap();
        if !external_browser && blocked.is_none() {
            peer.write_all(&(bytes.len() as u32).to_be_bytes()).unwrap();
            peer.write_all(&bytes).unwrap();
        }
        let poll_started = std::time::Instant::now();
        let poll_result = router.poll();
        if external_browser {
            eprintln!(
                "installed owner phase {} elapsed_ms={}",
                router.last_boundary(),
                poll_started.elapsed().as_millis()
            );
        }
        if let Err(error) = poll_result {
            panic!(
                "approved owner unexpectedly retired at {}: {error:?}",
                router.last_boundary()
            );
        }
        prepared |= router.last_boundary() == "browser_prepare";
        if mode == "owner-cursor"
            && prepared
            && !resumed
            && router.last_boundary() == "executor_completion"
            && blocked.is_none()
        {
            // Fill the SAME original socket, without changing the guarded writer.
            peer.set_nonblocking(true).unwrap();
            let mut discard = [0; 4096];
            loop {
                match peer.read(&mut discard) {
                    Ok(0) => panic!("original peer EOF"),
                    Ok(_) => (),
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => (),
                    Err(e) => panic!("drain original peer: {e}"),
                }
            }
            peer.set_nonblocking(false).unwrap();
            let mut count = 0;
            loop {
                match pressure.write(&[0x55]) {
                    Ok(0) => panic!("original writer closed"),
                    Ok(n) => count += n,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => (),
                    Err(e) => panic!("fill original socket: {e}"),
                }
            }
            assert!(count > 0);
            blocked = Some(count);
        } else if mode == "owner-cursor" && router.last_boundary() == "browser_poll" {
            if let Some(count) = blocked.take() {
                assert!(
                    !poll_result.unwrap(),
                    "full socket retains original WouldBlock attempt"
                );
                // Queue real public health while the original cursor is inflight.
                tokio::time::sleep(Duration::from_millis(1100)).await;
                speech_health(&mut speech, &runtime);
                peer.write_all(&(bytes.len() as u32).to_be_bytes()).unwrap();
                peer.write_all(&bytes).unwrap();
                router.poll().unwrap();
                let mut sentinel = vec![0; count];
                peer.read_exact(&mut sentinel).unwrap();
                assert!(
                    sentinel.iter().all(|b| *b == 0x55),
                    "no control interleaving"
                );
                resumed = true;
            }
        }
        if !router.awaiting_execution_approval().is_empty() {
            waiting_polls += 1;
            if waiting_polls <= 12 {
                // Preserve delivery custody while awaiting the decision.
                continue;
            }
            if !approve_fixture_execution {
                break;
            }
        }
        if approve_fixture_execution {
            if approved_request.is_some() {
                approved_polls += 1;
                if complete_fixture_browser {
                    if !external_browser {
                        browser_peer.respond(peer, now());
                    }
                    report_received = runtime
                        .lock()
                        .unwrap()
                        .browser_report_receipt(approved_request.as_deref().unwrap())
                        .is_ok();
                    if report_received {
                        if with_provider_fixture {
                            speech_health(&mut speech, &runtime);
                            router.poll().unwrap();
                        }
                        break;
                    }
                } else if original_open_waiting(peer) {
                    break;
                }
            } else if let Some(request) = router.awaiting_execution_approval().into_iter().next() {
                // Explicit ephemeral TEST administrator decision, never deployment
                // consent, provider authorization or automatic enrollment.
                assert!(router.provision_private_execution(&"0".repeat(32)).is_err());
                router.provision_private_execution(&request).unwrap();
                assert!(router.awaiting_execution_approval().is_empty());
                if let Some((host, work, _)) = &mut provider_fixture {
                    assert_eq!(
                        host.bind_committed_request(&work.call).unwrap().as_deref(),
                        Some(request.as_str())
                    );
                    assert!(
                        host.prepare_terminal(&work.call, &speech)
                            .unwrap()
                            .is_none(),
                        "no started result before actual completion"
                    );
                }
                approved_request = Some(request);
            }
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    if mode == "owner-cursor" {
        assert!(resumed, "original WouldBlock path exercised");
    }
    if approve_fixture_execution {
        if complete_fixture_browser {
            assert!(
                report_received,
                "actual compiled complete/report reaches original receiver"
            );
            if !external_browser {
                assert_eq!(
                    browser_peer.operations,
                    vec!["browser.open", "browser.keep"]
                );
            }
        } else {
            assert!(
                approved_polls > 0 && original_open_waiting(peer),
                "actual original open published without a fabricated outcome"
            );
        }
        if mode == "owner-open-speech-start" {
            // The next authenticated turn fences before the ordinary cancel.
            // The earlier open is not claimed undone.
            speech_health(&mut speech, &runtime);
            send_speech(
                &mut speech,
                &runtime,
                "event",
                json!({"source":source,
                "kind":"speech.start", "seq":2, "logical_time":now(), "correlation_id":"a".repeat(32),
                "payload":{"utterance":"4".repeat(32),"position_ms":0}}),
            );
            // Wait for actual durable ordinary cancellation, not a number of
            // polls that assumes native execution is synchronous.
            let db = rusqlite::Connection::open(env.root.join("authority.sqlite")).unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            loop {
                speech_health(&mut speech, &runtime);
                router.poll().unwrap();
                let cancelled: i64 = db.query_row("SELECT COUNT(*) FROM work_adapter_actions WHERE capability='intent.cancel' AND accepted=1", [], |r| r.get(0)).unwrap();
                if cancelled == 1 {
                    break;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "ordinary cancel after publication fence"
                );
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        }
        let executor = handler
            .share_service(&format!("coglet:{}", key(175, 6).public()))
            .unwrap();
        assert!(
            executor
                .lock()
                .unwrap()
                .browser_assignment_receipt(approved_request.as_deref().unwrap())
                .is_ok(),
            "ack is actual recipient WAL admission"
        );
    } else {
        assert!(
            waiting_polls > 12 && router.awaiting_execution_approval().len() == 1,
            "private execution absence stays pending, never acts or invents success"
        );
    }
    let db = rusqlite::Connection::open(env.root.join("authority.sqlite")).unwrap();
    let requests: i64 = db.query_row("SELECT COUNT(*) FROM work_adapter_actions WHERE coglet=?1 AND capability='intent.request' AND accepted=1", [owner], |r| r.get(0)).unwrap();
    if !approve_fixture_execution {
        let deliveries: i64 = db
            .query_row("SELECT COUNT(*) FROM work_browser_deliveries", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(
            deliveries, 0,
            "waiting must not burn a delivery source sequence"
        );
    }
    assert_eq!(
        requests, 1,
        "actual compiled Face request reached ordinary Store admission"
    );
    let completed: i64 = db.query_row("SELECT COUNT(*) FROM work_adapter_actions WHERE capability='intent.complete' AND accepted=1", [], |r| r.get(0)).unwrap();
    if mode == "owner-open-speech-start" {
        let cancelled: i64 = db.query_row("SELECT COUNT(*) FROM work_adapter_actions WHERE capability='intent.cancel' AND accepted=1", [], |r| r.get(0)).unwrap();
        assert_eq!(
            cancelled, 1,
            "compiled ordinary cancel reached Store after fence"
        );
    }
    assert_eq!(
        completed,
        if complete_fixture_browser { 1 } else { 0 },
        "completion requires both retained authentic browser outcomes"
    );
    if let Some((mut host, work, provider_peer)) = provider_fixture {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !host.terminal_pending(&work.call).unwrap() {
            speech_health(&mut speech, &runtime);
            router.poll().unwrap();
            assert!(
                std::time::Instant::now() < deadline,
                "compiled original provider terminal"
            );
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        speech_health(&mut speech, &runtime);
        // Distinct explicit TEST-only disclosure decision, made only after the
        // ordinary compiled report; execution consent alone still denies export.
        assert!(host.prepare_terminal(&work.call, &speech).is_err());
        if mode == "owner-provider-denied" {
            host.refuse_denied_terminal(&work.call, &speech).unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while !host.terminal_pending(&work.call).unwrap() {
                speech_health(&mut speech, &runtime);
                router.poll().unwrap();
                assert!(
                    std::time::Instant::now() < deadline,
                    "compiled disclosure-denied terminal"
                );
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            speech_health(&mut speech, &runtime);
        } else {
            speech_health(&mut speech, &runtime);
            let destination = host.destination(&work.call).unwrap().clone();
            let disclosure_time = now();
            runtime
                .lock()
                .unwrap()
                .provision_browser_provider_disclosure(
                    approved_request.as_deref().unwrap(),
                    &destination,
                    disclosure_time,
                )
                .unwrap();
        }
        let mut publication = host
            .prepare_terminal(&work.call, &speech)
            .unwrap()
            .expect("actual compiled terminal after report");
        provider_peer.start.send(false).unwrap();
        if mode.starts_with("owner-provider-store-") || mode.starts_with("owner-provider-expiry-") {
            let target = if mode.ends_with("origin") {
                owner.to_owned()
            } else {
                format!("coglet:{}", key(175, 6).public())
            };
            let db = rusqlite::Connection::open(env.root.join("authority.sqlite")).unwrap();
            if mode.starts_with("owner-provider-store-") {
                // Remove Store scope only: signed delegation and runtime consent
                // remain valid, so a runtime-only writer would leak the result.
                assert_eq!(db.execute(
                    "DELETE FROM proto_scopes WHERE peer=?1 AND target=?2 AND method='hub.start' AND actor=?3 AND ticket=?4",
                    rusqlite::params![env.hub.id().to_string(), target, env.actor, env.ticket]
                ).unwrap(), 1);
            } else {
                assert_eq!(db.execute(
                    "UPDATE proto_scopes SET expires=?1 WHERE peer=?2 AND target=?3 AND method='hub.start' AND actor=?4 AND ticket=?5",
                    rusqlite::params![(T0 + 100).to_string(), env.hub.id().to_string(), target, env.actor, env.ticket]
                ).unwrap(), 1);
                let clock = env.clock.clone();
                // Sample 1 is Store admission, 2 the pre-write native gate, 3
                // the real TLS syscall boundary. Advance only Unix time there.
                let at = env.reads.load(Ordering::SeqCst) + 3;
                *env.trap.lock().unwrap() = Some((
                    at,
                    Box::new(move || {
                        clock.store(T0 + 100, Ordering::SeqCst);
                    }),
                ));
            }
            let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
            let result = router.poll_provider(&mut publication, &mut cx);
            assert!(
                matches!(result, Err(_) | Ok(std::task::Poll::Ready(Err(_)))),
                "Store fence must refuse the actual physical poll: {result:?}"
            );
            if mode.starts_with("owner-provider-expiry-") {
                assert!(
                    env.trap.lock().unwrap().is_none(),
                    "actual physical clock boundary reached"
                );
                let high: String = db
                    .query_row(
                        "SELECT high FROM scoped_memory_clock WHERE id=1",
                        [],
                        |row| row.get(0),
                    )
                    .unwrap();
                assert_eq!(
                    high,
                    (T0 + 100).to_string(),
                    "physical denial commits Unix high-water"
                );
                env.clock.store(T0, Ordering::SeqCst);
            }
            assert!(
                router.poll_provider(&mut publication, &mut cx).is_err(),
                "original reservation cannot replay"
            );
            assert!(
                publication.into_terminal_receipt().is_err(),
                "abandoned original publication is retired, NOT completed terminal custody"
            );
            host.close();
            assert!(
                provider_peer.done.join().unwrap().is_empty(),
                "zero provider plaintext after Store fence"
            );
            assert!(
                runtime
                    .lock()
                    .unwrap()
                    .browser_report_receipt(approved_request.as_deref().unwrap())
                    .is_ok(),
                "local evidence retained"
            );
            return;
        }
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            match router.poll_provider(&mut publication, &mut cx).unwrap() {
                std::task::Poll::Ready(Ok(true)) => break,
                std::task::Poll::Ready(Err(error)) => panic!("original provider writer: {error}"),
                _ => {
                    assert!(std::time::Instant::now() < deadline);
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
        let completed = publication
            .into_terminal_receipt()
            .expect("only complete original final writer mints receipt");
        // Non-constructible/non-cloneable token crosses the native peer seam,
        // never a host-supplied terminal Value. Its metadata is not a new result.
        drop(completed);
        assert!(
            host.prepare_terminal(&work.call, &speech).is_err(),
            "one original terminal reservation"
        );
        host.close();
        let wire = provider_peer.done.join().unwrap();
        let text = decode_provider_frames(&wire);
        if mode == "owner-provider-denied" {
            assert!(!text.contains("Opened the requested page."));
            assert!(text.contains("permission_denied") && text.contains("work failed"));
        } else {
            assert_eq!(text.matches("Opened the requested page.").count(), 1);
        }
        assert!(text.contains("fixture-original-call"));
        assert!(
            !text.contains("https://") && !text.contains("CANARY") && !text.contains("started")
        );
    }
}

fn original_open_waiting(peer: &std::os::unix::net::UnixStream) -> bool {
    use std::os::fd::AsRawFd;
    let mut bytes = vec![0; 65_536];
    let n = unsafe {
        libc::recv(
            peer.as_raw_fd(),
            bytes.as_mut_ptr().cast(),
            bytes.len(),
            libc::MSG_PEEK | libc::MSG_DONTWAIT,
        )
    };
    if n <= 0 {
        return false;
    }
    let mut remaining = &bytes[..n as usize];
    while remaining.len() >= 4 {
        let len = u32::from_be_bytes(remaining[..4].try_into().unwrap()) as usize;
        if remaining.len() < 4 + len {
            return false;
        }
        let frame: Value = coglet_types::decode_profile(&remaining[4..4 + len])
            .unwrap()
            .deserialized()
            .unwrap();
        if frame["type"] == "act" {
            return frame["body"]["action"]["capability"] == "browser.open";
        }
        remaining = &remaining[4 + len..];
    }
    false
}

pub(super) fn decode_provider_frames(mut wire: &[u8]) -> String {
    let mut result = String::new();
    while !wire.is_empty() {
        assert!(wire.len() >= 6 && wire[0] == 0x81 && wire[1] & 0x80 != 0);
        let (len, head) = match wire[1] & 0x7f {
            126 => (
                u16::from_be_bytes(wire[2..4].try_into().unwrap()) as usize,
                4,
            ),
            127 => (
                u64::from_be_bytes(wire[2..10].try_into().unwrap()) as usize,
                10,
            ),
            len => (len as usize, 2),
        };
        assert!(wire.len() >= head + 4 + len);
        let mask = &wire[head..head + 4];
        let plain: Vec<_> = wire[head + 4..head + 4 + len]
            .iter()
            .enumerate()
            .map(|(i, b)| b ^ mask[i % 4])
            .collect();
        result.push_str(std::str::from_utf8(&plain).unwrap());
        wire = &wire[head + 4 + len..];
    }
    result
}
