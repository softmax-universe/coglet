//! Scoped peer completion proof: real signed runtimes, compiled guests and TLS.
//! Assignment/browser/report ingress and Store callback are LOCAL fixtures here;
//! the actual installed Store gate is separately tested by browser_installed_owner.
use super::*;
#[allow(clippy::too_many_arguments)]
pub(crate) fn complete_control(
    mode: &str,
    control: &crate::NativeBrowserOriginalControlPeer,
    call: &str,
    origin: &Arc<Mutex<RuntimeService>>,
    consumer: &Arc<Mutex<RuntimeService>>,
    origin_router: &mut SurfaceSession,
    router: &mut SurfaceSession,
    browser: &mut SurfaceSession,
    registration: &BrowserRegistration,
    face_code: &[u8],
    face_manifest: &Value,
    browser_code: &[u8],
    browser_manifest: &Value,
) {
    {
        let mut s = consumer.lock().unwrap();
        s.managed_start().unwrap();
        s.supervised_now().unwrap();
    }
    let request_action = {
        let mut s = origin.lock().unwrap();
        let now = s.supervised_clock_mapping().unwrap().0;
        let request = action(
            &step_granted(&mut s, face_code, face_manifest, now, FACE_OPS),
            "intent.request",
        );
        assert_eq!(request["args"]["call"], call);
        let now = s.supervised_clock_mapping().unwrap().0;
        drop(s);
        health(origin_router, now);
        let mut s = origin.lock().unwrap();
        s.prepare_dispatch(origin_router, request["id"].as_str().unwrap(), now)
            .unwrap();
        request
    };
    let request = &request_action["args"];
    let id = request["request"].as_str().unwrap();
    control
        .drive(|host, _| {
            assert_eq!(host.bind_committed_request(call)?.as_deref(), Some(id));
            Ok(((), None))
        })
        .unwrap();
    let report = {
        let mut s = consumer.lock().unwrap();
        s.install_browser_work_boundary(registration).unwrap();
        let now = s.supervised_clock_mapping().unwrap().0;
        let event = json!({"source":router.surface(),"kind":"intent.assign","seq":1,"logical_time":120,"payload":request,"correlation_id":request_action["correlation_id"]});
        s.provision_browser_private_execution(registration, router, browser, &event, now)
            .unwrap();
        s.admit_browser_work(registration, router, browser, &event, now)
            .unwrap();
        let now = s.supervised_clock_mapping().unwrap().0;
        let opened = action(
            &step(&mut s, browser_code, browser_manifest, now),
            "browser.open",
        );
        let now = s.supervised_clock_mapping().unwrap().0;
        drop(s);
        health(router, now);
        health(browser, now);
        let mut s = consumer.lock().unwrap();
        local_dispatch(&mut s, registration, router, browser, id, &opened, now);
        receipt_outcome(
            &mut s,
            browser,
            &opened,
            1,
            json!({"tab_id":9,"nav_seq":1,"url":"https://example.com/","title":"PRIVATE_CANARY","nodes":[],"truncated":false}),
            now + 1,
        );
        let now = s.supervised_clock_mapping().unwrap().0;
        let kept = action(
            &step(&mut s, browser_code, browser_manifest, now),
            "browser.keep",
        );
        let now = s.supervised_clock_mapping().unwrap().0;
        drop(s);
        health(router, now);
        health(browser, now);
        let mut s = consumer.lock().unwrap();
        local_dispatch(&mut s, registration, router, browser, id, &kept, now);
        receipt_outcome(&mut s, browser, &kept, 2, json!({}), now + 1);
        let now = s.supervised_clock_mapping().unwrap().0;
        let complete = action(
            &step(&mut s, browser_code, browser_manifest, now),
            "intent.complete",
        );
        let now = s.supervised_clock_mapping().unwrap().0;
        drop(s);
        health(router, now);
        health(browser, now);
        let mut s = consumer.lock().unwrap();
        local_dispatch(&mut s, registration, router, browser, id, &complete, now);
        complete["args"].clone()
    };
    {
        let now = origin.lock().unwrap().supervised_clock_mapping().unwrap().0;
        health(origin_router, now);
        let mut s = origin.lock().unwrap();
        let event = json!({"source":origin_router.surface(),"kind":"intent.report","seq":1,"logical_time":207,"correlation_id":request_action["correlation_id"],"payload":report});
        s.admit_browser_report(origin_router, &event, now).unwrap();
        let now = s.supervised_clock_mapping().unwrap().0;
        let result = action(
            &step_granted(&mut s, face_code, face_manifest, now, FACE_OPS),
            "speech.work_result",
        );
        assert_eq!(result["args"]["status"], "succeeded");
        assert!(!result.to_string().contains("CANARY"));
    }
    control
        .drive(|host, speech| {
            let destination = host.destination(call)?.clone();
            {
                let mut s = origin.lock().unwrap();
                let now = s.supervised_clock_mapping()?.0;
                s.provision_browser_provider_disclosure(id, &destination, now)?;
            }
            let mut publication = host
                .prepare_terminal(call, speech)?
                .ok_or("missing compiled terminal")?;
            let mut cx = Context::from_waker(Waker::noop());
            // Explicit test Store boundary ONLY: no claim of installed WorkRouter
            // authorization or current signed delegations from this fixture.
            // DeviceHandler retains actual runtime owners/clocks through TCP polls;
            // this test callback intentionally supplies no Store authority check.
            let poll = |p: &mut crate::InstalledBrowserPublication<'_>, cx: &mut Context<'_>| {
                p.poll_with_store_boundary(cx, |native| native.poll(&|_, _, _| Ok(())))
            };
            if mode != "control-terminal" {
                if mode.ends_with("partial") {
                    assert!(matches!(poll(&mut publication, &mut cx)?, Poll::Pending));
                    assert!(publication.test_ciphertext_written() > 0);
                } else {
                    assert_eq!(publication.test_ciphertext_written(), 0);
                }
                origin
                    .lock()
                    .unwrap()
                    .revoke_browser_provider_disclosure(id)?;
                assert!(poll(&mut publication, &mut cx).is_err());
                assert!(
                    publication.finished(),
                    "retirement is deliberately distinct from complete publication"
                );
                assert!(
                    publication.into_terminal_receipt().is_err(),
                    "abandoned/partial cannot mint completed custody"
                );
                return Ok(((), None));
            }
            let until = std::time::Instant::now() + Duration::from_secs(3);
            loop {
                match poll(&mut publication, &mut cx)? {
                    Poll::Ready(Ok(true)) => break,
                    Poll::Ready(Err(_)) => return Err("native publication failed".into()),
                    _ => assert!(std::time::Instant::now() < until),
                }
            }
            Ok(((), Some(publication.into_terminal_receipt()?)))
        })
        .unwrap();
}

fn health(session: &mut SurfaceSession, now: u64) {
    send(
        session,
        "health",
        json!({"state":"ready","clock":now,"pending":0,"correlation_id":"f".repeat(32)}),
        now,
    );
    while session.pop().is_some() {}
}
