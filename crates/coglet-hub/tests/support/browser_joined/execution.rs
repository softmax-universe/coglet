//! Compiled browser.open/browser.keep execution and original-ID fault controls.
use super::*;
use admission::Admission;
use coglet_runtime::browser_work::BrowserAssignmentReceipt;
use setup::Fixture;
use std::sync::MutexGuard;

pub(super) enum Execution<'a> {
    Finished,
    // Keep the original Store connections alive through the async recovery.
    RecoverAssignment {
        admission: Admission,
        receipt: Value,
    },
    Complete {
        admission: Admission,
        service: MutexGuard<'a, RuntimeService>,
        kept: Value,
    },
}

pub(super) fn execute<'a>(
    fixture: &mut Fixture,
    admission: Admission,
    shared: &'a Arc<Mutex<RuntimeService>>,
    mut service: MutexGuard<'a, RuntimeService>,
    ack: &BrowserAssignmentReceipt,
    fault: Option<&Value>,
) -> Execution<'a> {
    let env = &fixture.env;
    let local = fixture.local;
    let owner_key = &fixture.owner_key;
    let registration = &fixture.registration;
    let router = &fixture.router;
    let browser = &mut fixture.browser;
    let code = &fixture.code;
    let manifest = &fixture.manifest;
    let Admission {
        a,
        mut b,
        path_a,
        path_b,
        wa,
        wb,
        la,
        lb,
        request,
        route,
        input,
        origin_surface,
    } = admission;
    let id = request["request"].as_str().unwrap();
    let correlation = fixture
        .face_origin
        .as_ref()
        .map_or(id, |f| f.request_action["correlation_id"].as_str().unwrap());
    let opened = action(&step(&mut service, code, manifest, 130), "browser.open");
    if let Some(case) = fault.filter(|case| case["operation"] == "browser.open") {
        crash_entry(
            case,
            &mut b,
            &path_b,
            &wb,
            &mut service,
            registration,
            router,
            browser,
            id,
            &opened,
            140,
        );
        let receipt = serde_json::to_value(ack).unwrap();
        drop(service);
        return Execution::RecoverAssignment {
            admission: Admission {
                a,
                b,
                path_a,
                path_b,
                wa,
                wb,
                la,
                lb,
                request,
                route,
                input,
                origin_surface,
            },
            receipt,
        };
    }
    if let Some(case) = fault.filter(|c| c["phase"] == "store_final_window") {
        assert!(local);
        let signer = if case["side"] == "origin" {
            owner_key
        } else {
            &env.coglet_key
        };
        store_window_controls::check(
            case,
            &path_b,
            &wa,
            &wb,
            signer,
            &mut b,
            &mut service,
            registration,
            router,
            browser,
            id,
            &opened,
        );
        return Execution::Finished;
    }
    dispatch(
        &mut b,
        &wb,
        &mut service,
        registration,
        router,
        browser,
        id,
        &opened,
        140,
    );
    receipt(
        &mut service,
        browser,
        &opened,
        1,
        json!({"tab_id":9,"nav_seq":1,"url":"https://example.com/redirect?q=CANARY","title":"PRIVATE_CANARY","nodes":[],"truncated":false}),
        150,
    );
    let kept = action(&step(&mut service, code, manifest, 160), "browser.keep");
    if let Some(stage) = fault.and_then(|f| f["clock_stage"].as_str()) {
        use std::{io::Write, task::Poll};
        let sample = |seconds| WorkClock {
            unix_s: Some(T0 + seconds),
            logical_us: Some(170),
        };
        let mut attempt = b
            .work_browser_prepare_dispatch(
                &wb,
                id,
                kept["id"].as_str().unwrap(),
                &mut service,
                registration,
                router,
                browser,
                || sample(if stage == "prepare" { 5 } else { 0 }),
            )
            .unwrap();
        let (mut sender, _receiver) = std::os::unix::net::UnixStream::pair().unwrap();
        if stage != "prepare" {
            let mut samples = 0;
            let result = b
                .work_browser_poll_dispatch(
                    &wb,
                    &service,
                    registration,
                    router,
                    browser,
                    &mut attempt,
                    || {
                        samples += 1;
                        sample(if samples < 3 {
                            0
                        } else if stage == "expiry" {
                            1000
                        } else {
                            5
                        })
                    },
                    |bytes, check| {
                        let result = check();
                        if stage == "pending" && result.is_ok() {
                            Poll::Pending
                        } else {
                            Poll::Ready(result.and_then(|()| sender.write(&bytes[..1])))
                        }
                    },
                )
                .unwrap();
            assert_eq!(result.is_pending(), stage == "pending");
            if stage == "expiry" {
                assert!(matches!(result, Poll::Ready(Err(_))));
            }
        }
        let db = rusqlite::Connection::open(&path_b).unwrap();
        let high: String = db
            .query_row("SELECT high FROM scoped_memory_clock", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            high,
            (T0 + if stage == "expiry" { 1000 } else { 5 }).to_string()
        );
        drop(db);
        for reopened in [false, true] {
            if reopened {
                drop(b);
                b = Store::open(&path_b).unwrap();
            }
            assert!(
                b.work_browser_poll_dispatch(
                    &wb,
                    &service,
                    registration,
                    router,
                    browser,
                    &mut attempt,
                    || sample(3),
                    |_, _| panic!("clock rollback reached physical writer")
                )
                .is_err()
            );
        }
        return Execution::Finished;
    }
    if fault.is_some_and(|c| {
        matches!(
            c["phase"].as_str(),
            Some("before_keep" | "stop_before_keep")
        )
    }) {
        if fault.is_some_and(|c| c["phase"] == "stop_before_keep") {
            let stopped = json!({"source":browser.surface(),"kind":"browser.stopped","seq":2,"logical_time":165,"correlation_id":correlation,"payload":{"reason":"user_toolbar_stop"}});
            drop(service);
            send(browser, "event", stopped, 165);
        } else {
            b.work_browser_fence_local(id, &mut service).unwrap();
            drop(service);
        }
        let mut service = shared.lock().unwrap();
        assert!(
            b.work_browser_prepare_dispatch(
                &wb,
                id,
                kept["id"].as_str().unwrap(),
                &mut service,
                registration,
                router,
                browser,
                || clock(170)
            )
            .is_err(),
            "a fence after open must forbid keep entry"
        );
        assert!(
            service
                .browser_joined_evidence(registration, id, 170)
                .is_err()
        );
        return Execution::Finished;
    }
    if fault.is_some_and(|c| {
        matches!(
            c["phase"].as_str(),
            Some("keep_poll_fence" | "keep_poll_stop")
        )
    }) {
        use std::io::{Read, Write};
        use std::task::Poll;
        let mut attempt = b
            .work_browser_prepare_dispatch(
                &wb,
                id,
                kept["id"].as_str().unwrap(),
                &mut service,
                registration,
                router,
                browser,
                || clock(170),
            )
            .unwrap();
        let (mut sender, mut receiver) = std::os::unix::net::UnixStream::pair().unwrap();
        assert!(matches!(
            b.work_browser_poll_dispatch(
                &wb,
                &service,
                registration,
                router,
                browser,
                &mut attempt,
                || clock(171),
                |bytes, recheck| Poll::Ready(recheck().and_then(|()| sender.write(&bytes[..1])))
            )
            .unwrap(),
            Poll::Ready(Ok(false))
        ));
        let mut byte = [0];
        receiver.read_exact(&mut byte).unwrap();
        if fault.is_some_and(|c| c["phase"] == "keep_poll_stop") {
            let stopped = json!({"source":browser.surface(),"kind":"browser.stopped","seq":2,"logical_time":171,"correlation_id":correlation,"payload":{"reason":"user_toolbar_stop"}});
            drop(service);
            send(browser, "event", stopped, 171);
        } else {
            b.work_browser_fence_local(id, &mut service).unwrap();
            drop(service);
        }
        let service = shared.lock().unwrap();
        assert!(
            b.work_browser_poll_dispatch(
                &wb,
                &service,
                registration,
                router,
                browser,
                &mut attempt,
                || clock(172),
                |_, _| panic!("fenced final writer must not send even buffered header bytes")
            )
            .is_err()
        );
        receiver.set_nonblocking(true).unwrap();
        assert_eq!(
            receiver.read(&mut byte).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        return Execution::Finished;
    }
    if let Some(case) = fault.filter(|case| case["operation"] == "browser.keep") {
        crash_entry(
            case,
            &mut b,
            &path_b,
            &wb,
            &mut service,
            registration,
            router,
            browser,
            id,
            &kept,
            170,
        );
        let receipt = serde_json::to_value(ack).unwrap();
        drop(service);
        return Execution::RecoverAssignment {
            admission: Admission {
                a,
                b,
                path_a,
                path_b,
                wa,
                wb,
                la,
                lb,
                request,
                route,
                input,
                origin_surface,
            },
            receipt,
        };
    }
    dispatch(
        &mut b,
        &wb,
        &mut service,
        registration,
        router,
        browser,
        id,
        &kept,
        170,
    );
    if fault.is_some_and(|c| c["phase"] == "late_keep") {
        b.work_router_expire(Some(1000)).unwrap();
        let db = rusqlite::Connection::open(&path_b).unwrap();
        let unknown = faults::terminal(&db, "executor", id);
        assert_eq!(unknown["status"], "failed");
        assert_eq!(unknown["error"]["retryable"], false);
        assert_eq!(unknown["error"]["details"], json!({"effect":"unknown"}));
        // The actual original adapter responds after the unknown terminal.
        receipt(&mut service, browser, &kept, 2, json!({}), 1002);
        let joined = service
            .browser_joined_evidence(registration, id, 1004)
            .unwrap();
        b.work_browser_retain_joined(WorkRole::Executor, &wb, &joined, &clock(1004))
            .unwrap();
        assert_eq!(faults::terminal(&db, "executor", id), unknown);
        let audit = b.audit().unwrap();
        assert!(
            audit
                .iter()
                .any(|a| a["method"] == "work_browser.joined" && a["outcome"] == "audit_only")
        );
        let result = step(&mut service, code, manifest, 1005);
        assert!(
            result["journal"]["actions"]
                .as_array()
                .unwrap()
                .iter()
                .all(|a| a["capability"] != "intent.complete"
                    || a["args"]["status"] != "succeeded"),
            "late receipt must not yield success"
        );
        b = Store::open(&path_b).unwrap();
        assert_eq!(faults::terminal(&db, "executor", id), unknown);
        assert!(
            b.work_browser_prepare_dispatch(
                &wb,
                id,
                kept["id"].as_str().unwrap(),
                &mut service,
                registration,
                router,
                browser,
                || clock(1006)
            )
            .is_err()
        );
        return Execution::Finished;
    }
    if fault.is_some_and(|c| c["phase"] == "keep_failed") {
        service
            .record_surface_accept(
                browser,
                &json!({"id":kept["id"],"correlation_id":kept["correlation_id"],"accepted":true}),
                180,
            )
            .unwrap();
        service.record_surface_outcome(browser, &json!({"source":browser.surface(),"kind":"action.outcome","seq":2,"logical_time":181,"correlation_id":kept["correlation_id"],"payload":{"id":kept["id"],"correlation_id":kept["correlation_id"],"status":"failed","error":{"code":"unavailable","message":"PRIVATE_ERROR_CANARY https://example.com/private","retryable":false}}}),181).unwrap();
        let complete = action(&step(&mut service, code, manifest, 190), "intent.complete");
        assert_eq!(complete["args"]["status"], "failed");
        assert_eq!(complete["args"]["summary"], "");
        assert!(!complete["args"].to_string().contains("CANARY"));
        assert!(
            service
                .browser_joined_evidence(registration, id, 200)
                .is_err(),
            "partial open success is not full success"
        );
        assert_eq!(
            b.work_browser_complete(&wb, &complete["args"], || Ok((
                clock(200),
                service
                    .browser_work_readiness(registration, router, browser, id, 200)
                    .map_err(|_| coglet_hub::Error::Denied)?
            )))
            .unwrap(),
            "terminal"
        );
        let db = rusqlite::Connection::open(&path_b).unwrap();
        assert_eq!(faults::terminal(&db, "executor", id)["status"], "failed");
        return Execution::Finished;
    }
    Execution::Complete {
        admission: Admission {
            a,
            b,
            path_a,
            path_b,
            wa,
            wb,
            la,
            lb,
            request,
            route,
            input,
            origin_surface,
        },
        service,
        kept,
    }
}
