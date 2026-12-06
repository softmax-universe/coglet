use super::*;
use crate::execution::browser_provider_native::fixture::pair;

#[test]
fn browser_native_tls_original_call_fixed_frames_and_partial_ciphertext() {
    for provider in ["openai", "gemini"] {
        let (mut connection, peer) = pair(provider);
        // Unknown call cannot become an original provider call by metadata alone.
        assert!(connection.bind_original_call("forged-call").is_err());
        connection.test_limit_write(1);
        let mut writer = connection
            .bind_original_call("fixture-original-call")
            .unwrap();
        let d = writer.destination().clone();
        let mut f = ResultFixture::new("succeeded", success());
        f.report();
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
                .poll_browser_provider_result(&f.speech, &mut attempt, &mut writer, 999, &mut cx)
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
                .bind_original_call("fixture-original-call")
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
    let (mut connection, peer) = pair("openai");
    connection.test_limit_write(1);
    let mut writer = connection
        .bind_original_call("fixture-original-call")
        .unwrap();
    let d = writer.destination().clone();
    let mut f = ResultFixture::new("succeeded", success());
    f.report();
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
                .poll_browser_provider_result(&f.speech, &mut attempt, &mut writer, 999, &mut cx)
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
    f.fixture
        .service
        .revoke_browser_provider_disclosure(&id)
        .unwrap();
    assert!(
        f.fixture
            .service
            .poll_browser_provider_result(&f.speech, &mut attempt, &mut writer, 999, &mut cx)
            .is_err()
    );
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
        "revoked ciphertext must never follow filler"
    );
    assert!(captured.iter().filter(|b| **b == 0x5a).count() >= filled);
    assert!(f.fixture.service.browser_report_receipt(&id).is_ok());
}

#[test]
fn browser_native_tls_drop_partial_burns_socket_without_flush() {
    let (mut connection, peer) = pair("gemini");
    connection.test_limit_write(1);
    let mut writer = connection
        .bind_original_call("fixture-original-call")
        .unwrap();
    let d = writer.destination().clone();
    let mut f = ResultFixture::new("succeeded", success());
    f.report();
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
            .poll_browser_provider_result(&f.speech, &mut attempt, &mut writer, 999, &mut cx)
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
