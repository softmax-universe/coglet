//! Native owner API exercised with actual signed installs, compiled guests and
//! TLS final writer. Browser/Store/SDK remain separately scoped fixture boundaries.
use super::*;
use crate::browser_work::BrowserRegistration;
use crate::execution::browser_provider_native::fixture::Peer;
use crate::{DeviceHandler, InstalledBrowserProvider, NativeBrowserProviderConnection};
#[path = "browser_original_control_completion.rs"]
mod control_completion;
pub(super) use control_completion::complete_control;

macro_rules! host_case {
    ($name:ident, $mode:literal, $seed:literal) => {
        #[ignore = "requires qualified Face/browser Wasm and COGLET_SIGNED_TEST_VALIDATOR"]
        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn $name() {
            super::run($mode, $seed).await;
        }
    };
}
host_case!(
    installed_native_provider_delayed_compiled_terminal,
    "host-success",
    154
);
host_case!(
    installed_native_provider_disclosure_absent_then_fixed_failure,
    "host-denied",
    155
);
host_case!(
    installed_native_provider_partial_then_revoke,
    "host-revoke",
    156
);

#[allow(clippy::too_many_arguments)]
pub(super) async fn run_host(
    mode: &str,
    handler: DeviceHandler,
    owner: &str,
    mut connection: NativeBrowserProviderConnection,
    peer: Peer,
    origin: Arc<Mutex<RuntimeService>>,
    consumer: Arc<Mutex<RuntimeService>>,
    speech: &Arc<Mutex<SurfaceSession>>,
    origin_router: &SurfaceSession,
    router: &SurfaceSession,
    browser: &SurfaceSession,
    registration: &BrowserRegistration,
    face_code: &[u8],
    face_manifest: &Value,
    browser_code: &[u8],
    browser_manifest: &Value,
) {
    if mode == "host-revoke" {
        connection.test_limit_write(1);
    }
    let mut host =
        InstalledBrowserProvider::attach(handler.clone(), owner.into(), connection).unwrap();
    let speech_session = || speech.lock().unwrap();
    let work = host
        .admit_original_call(
            &speech_session(),
            "fixture-original-call",
            &"2".repeat(32),
            1,
            1,
            105,
            &"d".repeat(32),
        )
        .unwrap();
    let call = &work.call;
    let source = speech_session();
    assert_eq!(
        work,
        crate::NativeBrowserSpeechWork {
            owner: owner.into(),
            turn: "2".repeat(32),
            call: work.call.clone(),
            epoch: 1,
            source: source.surface().into(),
            source_grant_epoch: source.grant_epoch(),
            sequence: 1,
            logical_time: 105,
            correlation_id: "d".repeat(32),
            name: "face.do",
        }
    );
    drop(source);
    assert!(host.bind_committed_request(call).unwrap().is_none());
    let request_action = {
        let mut s = origin.lock().unwrap();
        let request = action(
            &step_granted(&mut s, face_code, face_manifest, 110, FACE_OPS),
            "intent.request",
        );
        assert_eq!(request["args"]["call"], work.call);
        s.prepare_dispatch(origin_router, request["id"].as_str().unwrap(), 111)
            .unwrap();
        request
    };
    let request = &request_action["args"];
    let id = request["request"].as_str().unwrap();
    assert_eq!(
        host.bind_committed_request(call).unwrap().as_deref(),
        Some(id)
    );
    assert_eq!(
        host.bind_committed_request(call).unwrap().as_deref(),
        Some(id)
    );
    assert!(host.bind_committed_request(&"f".repeat(32)).is_err());
    assert!(
        host.prepare_terminal(call, &speech_session())
            .unwrap()
            .is_none(),
        "no started result before actual completion"
    );
    let report = {
        let mut s = consumer.lock().unwrap();
        s.install_browser_work_boundary(registration).unwrap();
        let event = json!({"source":router.surface(),"kind":"intent.assign","seq":1,"logical_time":120,"payload":request,"correlation_id":request_action["correlation_id"]});
        // Ephemeral fixture administrator approvals, NEVER deployment consent.
        s.provision_browser_private_execution(registration, router, browser, &event, 120)
            .unwrap();
        s.admit_browser_work(registration, router, browser, &event, 120)
            .unwrap();
        let opened = action(
            &step(&mut s, browser_code, browser_manifest, 130),
            "browser.open",
        );
        local_dispatch(&mut s, registration, router, browser, id, &opened, 140);
        receipt_outcome(
            &mut s,
            browser,
            &opened,
            1,
            json!({"tab_id":9,"nav_seq":1,"url":"https://example.com/redirect?q=CANARY","title":"PRIVATE_CANARY","nodes":[],"truncated":false}),
            150,
        );
        let kept = action(
            &step(&mut s, browser_code, browser_manifest, 160),
            "browser.keep",
        );
        local_dispatch(&mut s, registration, router, browser, id, &kept, 170);
        receipt_outcome(&mut s, browser, &kept, 2, json!({}), 180);
        let complete = action(
            &step(&mut s, browser_code, browser_manifest, 190),
            "intent.complete",
        );
        local_dispatch(&mut s, registration, router, browser, id, &complete, 200);
        complete["args"].clone()
    };
    {
        let mut s = origin.lock().unwrap();
        let event = json!({"source":origin_router.surface(),"kind":"intent.report","seq":1,"logical_time":207,"correlation_id":request_action["correlation_id"],"payload":report});
        s.admit_browser_report(origin_router, &event, 207).unwrap();
        let result = action(
            &step_granted(&mut s, face_code, face_manifest, 210, FACE_OPS),
            "speech.work_result",
        );
        assert_eq!(result["args"]["status"], "succeeded");
        assert!(!result.to_string().contains("CANARY"));
    }
    if mode == "host-denied" {
        assert!(host.prepare_terminal(call, &speech_session()).is_err());
        host.refuse_denied_terminal(call, &speech_session())
            .unwrap();
        let mut s = origin.lock().unwrap();
        // Refusal is committed at the REAL origin clock, not fixture time 210.
        // The next compiled wake must advance from that durable boundary.
        let now = s.supervised_clock_mapping().unwrap().0;
        let failed = action(
            &step_granted(&mut s, face_code, face_manifest, now, FACE_OPS),
            "speech.work_result",
        );
        assert_eq!(failed["args"]["status"], "failed");
        assert_eq!(
            failed["args"]["value"],
            json!({"code":"permission_denied","message":"work failed","retryable":false})
        );
    } else {
        let mut s = origin.lock().unwrap();
        let now = s.supervised_clock_mapping().unwrap().0;
        s.provision_browser_provider_disclosure(id, host.destination(call).unwrap(), now)
            .unwrap();
        drop(s);
        assert!(
            host.refuse_denied_terminal(call, &speech_session())
                .is_err(),
            "approved disclosure cannot be burned as a denial"
        );
    }
    let speech_guard = speech.lock().unwrap();
    let mut publication = host.prepare_terminal(call, &speech_guard).unwrap().unwrap();
    assert_eq!(publication.work(), &work);
    let mut cx = Context::from_waker(Waker::noop());
    if mode == "host-revoke" {
        assert!(!matches!(
            publication.poll(&mut cx).unwrap(),
            Poll::Ready(Ok(true))
        ));
        origin
            .lock()
            .unwrap()
            .revoke_browser_provider_disclosure(id)
            .unwrap();
        assert!(publication.poll(&mut cx).is_err());
        drop(publication);
        drop(speech_guard);
        host.close();
        peer.start.send(false).unwrap();
        let wire = peer.done.join().unwrap();
        assert!(!decode_client_frames(&wire).contains(SUMMARY));
    } else {
        peer.start.send(false).unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            match publication.poll(&mut cx).unwrap() {
                Poll::Ready(Ok(true)) => break,
                Poll::Ready(Err(e)) => panic!("native host final writer: {e}"),
                _ => {
                    assert!(std::time::Instant::now() < until);
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
        assert!(publication.finished());
        drop(publication);
        drop(speech_guard);
        assert!(
            host.prepare_terminal(call, &speech_session()).is_err(),
            "single original reservation, no replay"
        );
        host.close();
        let wire = peer.done.join().unwrap();
        let text = decode_client_frames(&wire);
        assert!(text.contains("fixture-original-call"));
        assert!(!text.contains("CANARY"));
        assert!(!text.contains("https://"));
        if mode == "host-denied" {
            assert!(text.contains("permission_denied"));
            assert!(!text.contains(SUMMARY));
        } else {
            assert!(text.contains(SUMMARY));
        }
    }
}
