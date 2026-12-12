use super::*;
use crate::execution::browser_provider_native::fixture::pair;

// Component fixture: the request/result actions remain the explicit ABI fixture,
// not compiled guest output. Stage them AFTER real authenticated ingress so the
// production admission API cannot retrospectively attach an observed call.
fn admitted(
    provider: &str,
) -> (
    crate::NativeBrowserProviderConnection,
    crate::execution::browser_provider_native::fixture::Peer,
    ResultFixture,
    crate::NativeBrowserCallReceipt,
) {
    let (mut connection, peer) = pair(provider);
    assert!(connection.take_original_call("forged-call").is_err());
    let call = connection
        .take_original_call("fixture-original-call")
        .unwrap();
    assert!(
        connection
            .take_original_call("fixture-original-call")
            .is_err()
    );
    let mut f = ResultFixture::new_with_call("succeeded", success(), true, call.call());
    let actions = std::mem::take(&mut f.fixture.service.state.runtime.pending_actions);
    let dispatches = std::mem::take(&mut f.fixture.service.state.dispatches);
    // Inject a kernel CLOCK SAMPLE only. Component fixtures use an explicit
    // stand-in current-device callback below, not a real signed DeviceHandler.
    f.fixture.service.test_clock_sample =
        Some(std::sync::Arc::new(|| Ok(("native-fixture".into(), 100))));
    let base = f.fixture.service.supervised_now().unwrap();
    f.fixture.service.test_clock_sample = Some(std::sync::Arc::new(move || {
        Ok(("native-fixture".into(), 1099 - base))
    }));
    f.fixture
        .service
        .private_provision_owner(
            f.speech.surface(),
            vec!["speech.work_intent".into()],
            std::collections::BTreeSet::new(),
        )
        .unwrap();
    let receipt = f
        .fixture
        .service
        .admit_native_browser_provider_call(
            &f.speech,
            call,
            f.request["turn"].as_str().unwrap(),
            1,
            1,
            101,
            &"d".repeat(32),
            110,
        )
        .unwrap();
    f.fixture.service.state.runtime.pending_actions = actions;
    f.fixture.service.state.dispatches = dispatches;
    f.report();
    (connection, peer, f, receipt)
}

fn original(
    provider: &str,
) -> (
    crate::NativeBrowserProviderConnection,
    crate::execution::browser_provider_native::fixture::Peer,
    ResultFixture,
    crate::NativeBrowserRequestProof,
) {
    let (connection, peer, f, receipt) = admitted(provider);
    let proof = f
        .fixture
        .service
        .bind_native_browser_provider_request(receipt, &"1".repeat(32))
        .unwrap();
    (connection, peer, f, proof)
}

#[test]
fn browser_native_ingress_exact_request_mapping_rejects_substitution() {
    for field in [
        "call",
        "turn",
        "epoch",
        "text",
        "owner",
        "executor",
        "correlation",
        "source_epoch",
        "retired",
        "instance",
    ] {
        let (mut connection, peer, mut f, receipt) = admitted("openai");
        let id = "1".repeat(32);
        match field {
            "retired" => {
                f.fixture
                    .service
                    .state
                    .browser_custody
                    .retired_reports
                    .insert(id.clone());
            }
            "instance" => {
                f.fixture.service.policy_instance = Some("different-runtime".into());
            }
            _ => {
                let d = f.fixture.service.state.dispatches.get_mut(&id).unwrap();
                match field {
                    "correlation" => d.intent["correlation_id"] = json!("a".repeat(32)),
                    "source_epoch" => d.browser_origin.as_mut().unwrap().speech_epoch += 1,
                    "epoch" => d.intent["args"][field] = json!(2),
                    _ => d.intent["args"][field] = json!("different"),
                }
            }
        }
        assert!(
            f.fixture
                .service
                .bind_native_browser_provider_request(receipt, &id)
                .is_err(),
            "{field}"
        );
        peer.start.send(true).unwrap();
        connection.close();
        assert!(peer.done.join().unwrap().is_empty());
    }
}

#[test]
fn browser_native_poll_identity_cannot_be_retargeted_after_binding() {
    let (mut connection, peer, mut f, proof) = original("openai");
    // Internal adversarial fixture mutation: the non-constructible proof would
    // be exact for the first request, but never for an independently approved
    // second runtime request using identical provider destination metadata.
    let mut writer = connection.bind_original_call(proof).unwrap();
    let d = writer.destination().clone();
    let id = "1".repeat(32);
    f.fixture
        .service
        .provision_browser_provider_disclosure(&id, &d, 998)
        .unwrap();
    let mut attempt = f
        .fixture
        .service
        .prepare_browser_provider_result(&f.speech, &id, &"7".repeat(32), &d, 999)
        .unwrap();
    writer.test_replace_request_pin("a".repeat(32));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(matches!(
        f.fixture
            .service
            .poll_browser_provider_result_with_boundary(
                &f.speech,
                &mut attempt,
                &mut writer,
                999,
                &mut cx,
                Some(&|_| Ok(()))
            ),
        Ok(Poll::Ready(Err(_)))
    ));
    drop(writer);
    peer.start.send(true).unwrap();
    assert!(peer.done.join().unwrap().is_empty());
}

#[test]
fn browser_native_syscall_requires_current_device_gate_and_fresh_runtime_clock() {
    for mode in ["absent", "revoke", "expiry", "clock_missing"] {
        let (mut connection, peer, mut f, proof) = original("openai");
        connection.test_limit_write(1);
        let mut writer = connection.bind_original_call(proof).unwrap();
        let d = writer.destination().clone();
        let id = "1".repeat(32);
        f.fixture
            .service
            .provision_browser_provider_disclosure(&id, &d, 998)
            .unwrap();
        let mut attempt = f
            .fixture
            .service
            .prepare_browser_provider_result(&f.speech, &id, &"7".repeat(32), &d, 999)
            .unwrap();
        let mut cx = Context::from_waker(Waker::noop());
        let live = std::cell::Cell::new(true);
        let gate = |_| {
            if live.get() {
                Ok(())
            } else {
                Err("permission_denied".into())
            }
        };
        let expected = if mode == "absent" {
            0
        } else {
            assert!(
                f.fixture
                    .service
                    .poll_browser_provider_result_with_boundary(
                        &f.speech,
                        &mut attempt,
                        &mut writer,
                        999,
                        &mut cx,
                        Some(&gate)
                    )
                    .unwrap()
                    .is_pending()
            );
            assert_eq!(writer.test_ciphertext_written(), 1);
            1
        };
        match mode {
            "revoke" => live.set(false),
            "expiry" => {
                f.fixture.service.test_clock_sample =
                    Some(std::sync::Arc::new(|| Ok(("native-fixture".into(), 1100))));
            }
            "clock_missing" => {
                f.fixture.service.state.clock_anchor = None;
            }
            _ => (),
        }
        let result = f
            .fixture
            .service
            .poll_browser_provider_result_with_boundary(
                &f.speech,
                &mut attempt,
                &mut writer,
                999,
                &mut cx,
                if mode == "absent" { None } else { Some(&gate) },
            );
        assert!(matches!(result, Ok(Poll::Ready(Err(_)))), "{mode}");
        drop(writer);
        peer.start.send(true).unwrap();
        assert_eq!(
            peer.done.join().unwrap().len(),
            expected,
            "{mode}: no post-fence syscall"
        );
        assert!(f.fixture.service.browser_report_receipt(&id).is_ok());
    }
}

#[test]
fn browser_provider_executor_uses_own_durable_clock_not_origin_epoch() {
    let mut f = Fixture::new();
    f.service.test_clock_sample = Some(std::sync::Arc::new(|| Ok(("executor-boot".into(), 100))));
    f.service.supervised_now().unwrap();
    f.admit();
    let identity = crate::browser_work::BrowserProviderPollIdentity {
        instance: "origin-instance".into(),
        request: "1".repeat(32),
        request_digest: digest(&cbor(&f.assign["payload"]).unwrap()),
        correlation: "d".repeat(32),
        origin: crate::browser_work::BrowserOriginPin {
            binding: f.registration.binding().clone(),
            config_sha256: "origin-config".into(),
            speech_source: "origin-speech".into(),
            speech_epoch: 1,
            router_epoch: 1,
        },
        destination: crate::browser_work::BrowserProviderDestination {
            provider: "openai".into(),
            endpoint: "wss://api.openai.com/v1/realtime".into(),
            session: "original-session".into(),
            call: "original-call".into(),
            connection: "original-connection".into(),
        },
    };
    // Origin still has a valid independent epoch; it is never passed to the
    // executor guard. Only the executor's own established clock may qualify it.
    let (_connection, peer, origin, _proof) = original("openai");
    assert_eq!(
        origin.fixture.service.supervised_clock_mapping().unwrap().0,
        999
    );
    f.service.test_clock_sample = Some(std::sync::Arc::new(|| Ok(("executor-boot".into(), 1100))));
    assert!(f.service.browser_provider_executor_guard(&identity).is_ok());
    for mode in ["expired", "reboot", "missing"] {
        match mode {
            "expired" => {
                f.service.test_clock_sample = Some(std::sync::Arc::new(|| {
                    Ok(("executor-boot".into(), 1_000_100))
                }))
            }
            "reboot" => {
                f.service.test_clock_sample =
                    Some(std::sync::Arc::new(|| Ok(("different-boot".into(), 1100))))
            }
            _ => {
                f.service.state.clock_anchor = None;
            }
        }
        assert!(
            f.service
                .browser_provider_executor_guard(&identity)
                .is_err(),
            "{mode}"
        );
        assert_eq!(
            origin.fixture.service.supervised_clock_mapping().unwrap().0,
            999
        );
    }
    peer.start.send(true).unwrap();
    drop(_connection);
    assert!(peer.done.join().unwrap().is_empty());
}

#[test]
fn browser_native_tls_original_call_fixed_frames_and_partial_ciphertext() {
    for provider in ["openai", "gemini"] {
        let (mut connection, peer, mut f, proof) = original(provider);
        connection.test_limit_write(1);
        let mut writer = connection.bind_original_call(proof).unwrap();
        let d = writer.destination().clone();

        let id = "1".repeat(32);
        let action = "7".repeat(32);
        f.fixture
            .service
            .provision_browser_provider_disclosure(&id, &d, 998)
            .unwrap();
        let mut attempt = f
            .fixture
            .service
            .prepare_browser_provider_result(&f.speech, &id, &action, &d, 999)
            .unwrap();
        let mut cx = Context::from_waker(Waker::noop());
        let mut pending = 0;
        loop {
            match f
                .fixture
                .service
                .poll_browser_provider_result_with_boundary(
                    &f.speech,
                    &mut attempt,
                    &mut writer,
                    999,
                    &mut cx,
                    Some(&|_| Ok(())),
                )
                .unwrap()
            {
                Poll::Ready(Ok(true)) => break,
                Poll::Pending => pending += 1,
                other => panic!("{other:?}"),
            }
            assert!(pending < 2000);
        }
        assert!(pending > 100, "actual partial encrypted record writes");
        drop(writer);
        assert!(
            connection
                .take_original_call("fixture-original-call")
                .is_err()
        );
        peer.start.send(false).unwrap();
        connection.close();
        let wire = peer.done.join().unwrap();
        let frames = decode_frames(&wire);
        assert_eq!(frames.len(), if provider == "openai" { 2 } else { 1 });
        assert!(!String::from_utf8_lossy(&wire).contains("PRIVATE_CANARY"));
        if provider == "openai" {
            assert_eq!(frames[0]["item"]["call_id"], "fixture-original-call");
            assert_eq!(frames[1]["type"], "response.create");
        } else {
            assert_eq!(
                frames[0]["toolResponse"]["functionResponses"][0]["id"],
                "fixture-original-call"
            );
        }
    }
}

#[test]
fn browser_native_tls_actual_tcp_pending_revoke_no_later_ciphertext() {
    assert_no_ciphertext_after_pending_fence(true);
}

#[test]
fn browser_remote_owner_source_lost_store_boundary_after_pending_fences_tls() {
    // Simulate loss of the canonical Store boundary at the next physical poll.
    // The original receipt, native disclosure and writable TCP socket all remain.
    assert_no_ciphertext_after_pending_fence(false);
}

fn assert_no_ciphertext_after_pending_fence(revoke_disclosure: bool) {
    let (mut connection, peer, mut f, proof) = original("openai");
    connection.test_limit_write(1);
    let mut writer = connection.bind_original_call(proof).unwrap();
    let d = writer.destination().clone();

    let id = "1".repeat(32);
    f.fixture
        .service
        .provision_browser_provider_disclosure(&id, &d, 998)
        .unwrap();
    let mut attempt = f
        .fixture
        .service
        .prepare_browser_provider_result(&f.speech, &id, &"7".repeat(32), &d, 999)
        .unwrap();
    let mut cx = Context::from_waker(Waker::noop());
    let mut filled = 0;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        filled += writer.test_fill_tcp();
        assert!(
            f.fixture
                .service
                .poll_browser_provider_result_with_boundary(
                    &f.speech,
                    &mut attempt,
                    &mut writer,
                    999,
                    &mut cx,
                    Some(&|_| Ok(()))
                )
                .unwrap()
                .is_pending()
        );
        if writer.test_actual_would_block() {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no actual final TCP WouldBlock"
        );
    }
    assert!(
        writer.test_actual_would_block(),
        "Pending must come from a real TCP WouldBlock, not a partial write"
    );
    peer.start.send(true).unwrap();
    assert!(
        writer
            .wait_writable(std::time::Duration::from_secs(1))
            .unwrap()
    );
    let before_fence = filled + writer.test_ciphertext_written();
    if revoke_disclosure {
        f.fixture
            .service
            .revoke_browser_provider_disclosure(&id)
            .unwrap();
    }
    let boundary_calls = std::cell::Cell::new(0);
    let result = f
        .fixture
        .service
        .poll_browser_provider_result_with_boundary(
            &f.speech,
            &mut attempt,
            &mut writer,
            999,
            &mut cx,
            Some(&|_| {
                boundary_calls.set(boundary_calls.get() + 1);
                Err("unavailable: canonical Store boundary lost".into())
            }),
        );
    if revoke_disclosure {
        assert!(result.is_err());
        assert_eq!(boundary_calls.get(), 0);
    } else {
        assert!(matches!(result, Ok(Poll::Ready(Err(_)))), "{result:?}");
        assert!(boundary_calls.get() > 0);
    }
    assert!(attempt.finished());
    if !revoke_disclosure {
        // Restoring only reachability cannot revive the original TLS cursor.
        assert!(
            f.fixture
                .service
                .poll_browser_provider_result_with_boundary(
                    &f.speech,
                    &mut attempt,
                    &mut writer,
                    999,
                    &mut cx,
                    Some(&|_| panic!("retired cursor reentered the writer boundary")),
                )
                .is_err()
        );
    }
    drop(writer);
    assert!(
        connection
            .send_text("must not flush retained TLS bytes")
            .is_err()
    );
    assert!(connection.receive_text().is_err());
    let captured = peer.done.join().unwrap();
    assert_eq!(
        captured.len(),
        before_fence,
        "fenced ciphertext must never follow filler"
    );
    assert!(captured.iter().filter(|b| **b == 0x5a).count() >= filled);
    assert!(f.fixture.service.browser_report_receipt(&id).is_ok());
}

#[test]
fn browser_native_tls_drop_partial_burns_socket_without_flush() {
    let (mut connection, peer, mut f, proof) = original("gemini");
    connection.test_limit_write(1);
    let mut writer = connection.bind_original_call(proof).unwrap();
    let d = writer.destination().clone();

    let id = "1".repeat(32);
    f.fixture
        .service
        .provision_browser_provider_disclosure(&id, &d, 998)
        .unwrap();
    let mut attempt = f
        .fixture
        .service
        .prepare_browser_provider_result(&f.speech, &id, &"7".repeat(32), &d, 999)
        .unwrap();
    let mut cx = Context::from_waker(Waker::noop());
    assert!(
        f.fixture
            .service
            .poll_browser_provider_result_with_boundary(
                &f.speech,
                &mut attempt,
                &mut writer,
                999,
                &mut cx,
                Some(&|_| Ok(()))
            )
            .unwrap()
            .is_pending()
    );
    drop(writer);
    assert!(connection.send_text("must not flush").is_err());
    peer.start.send(true).unwrap();
    assert_eq!(
        peer.done.join().unwrap().len(),
        1,
        "only pre-fence ciphertext byte accepted"
    );
}
