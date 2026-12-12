//! Final-writer tests use actual nonblocking local sockets, never deployment
//! credentials, browser enrollment, TLS/provider acceptance or native activation.
use super::*;
#[cfg(feature = "browser-provider-native")]
#[path = "browser_provider_native_tests.rs"]
mod native;

#[test]
fn browser_provider_denial_releases_only_fixed_public_failure_once() {
    let mut f = ResultFixture::new("succeeded", success());
    f.report();
    let id = "1".repeat(32);
    let action = "7".repeat(32);
    let fallback = "8".repeat(32);
    let d = destination("openai");
    assert!(
        f.fixture
            .service
            .prepare_browser_provider_result(&f.speech, &id, &action, &d, 999)
            .is_err()
    );
    f.fixture
        .service
        .reject_browser_result_disclosure(&f.speech, &id, &action, 999)
        .unwrap();
    // Component fixture substitutes the compiled Face's subsequent committed
    // fixed-failure intent; compiled original-call behavior has its own suite.
    let mut next = f.fixture.service.state.clone();
    let mut failure = next.runtime.pending_actions[&action].clone();
    failure["id"] = json!(fallback);
    failure["args"]["status"] = json!("failed");
    failure["args"]["value"] =
        json!({"code":"permission_denied","message":"work failed","retryable":false});
    next.runtime
        .pending_actions
        .insert(fallback.clone(), failure);
    f.fixture.service.commit_dispatch(next).unwrap();
    let mut a = f
        .fixture
        .service
        .prepare_browser_provider_permission_failure(&f.speech, &id, &fallback, &d, 999)
        .unwrap();
    let (mut writer, mut reader) = SocketWriter::new(d);
    let mut cx = Context::from_waker(Waker::noop());
    assert!(matches!(
        f.fixture
            .service
            .poll_browser_provider_result(&f.speech, &mut a, &mut writer, 999, &mut cx)
            .unwrap(),
        Poll::Ready(Ok(true))
    ));
    let mut bytes = [0; 2048];
    let n = reader.read(&mut bytes).unwrap();
    let frames = decode_frames(&bytes[..n]);
    let output: Value =
        serde_json::from_str(frames[0]["item"]["output"].as_str().unwrap()).unwrap();
    assert_eq!(
        output,
        json!({"status":"failed","value":{"code":"permission_denied","message":"work failed","retryable":false}})
    );
    assert!(
        f.fixture
            .service
            .prepare_browser_provider_permission_failure(
                &f.speech,
                &id,
                &fallback,
                writer.destination(),
                999
            )
            .is_err()
    );
    assert!(f.fixture.service.browser_report_receipt(&id).is_ok());
}

#[test]
fn browser_provider_deadline_unknown_effect_publishes_without_disclosure_or_report() {
    let timeout = json!({"code":"deadline_exceeded","message":"work deadline elapsed; effect unknown",
        "retryable":false,"details":{"effect":"unknown"}});
    let mut f = ResultFixture::new("failed", timeout.clone());
    let id = "1".repeat(32);
    let action = "7".repeat(32);
    let d = destination("openai");
    // Before the original deadline this is neither a public failure nor disclosed.
    assert!(
        f.fixture
            .service
            .prepare_browser_provider_permission_failure(&f.speech, &id, &action, &d, 999)
            .is_err()
    );
    assert!(f.fixture.service.deadline_terminal(&id, &action, 1000));
    // At the original deadline: no report, no ACK, no disclosure grant.
    let mut a = f
        .fixture
        .service
        .prepare_browser_provider_permission_failure(&f.speech, &id, &action, &d, 1000)
        .unwrap();
    let (mut writer, mut reader) = SocketWriter::new(d);
    let mut cx = Context::from_waker(Waker::noop());
    assert!(matches!(
        f.fixture
            .service
            .poll_browser_provider_result(&f.speech, &mut a, &mut writer, 1000, &mut cx)
            .unwrap(),
        Poll::Ready(Ok(true))
    ));
    let mut bytes = [0; 2048];
    let n = reader.read(&mut bytes).unwrap();
    let frames = decode_frames(&bytes[..n]);
    let output: Value =
        serde_json::from_str(frames[0]["item"]["output"].as_str().unwrap()).unwrap();
    assert_eq!(output, json!({"status":"failed","value":timeout}));
    let text = output.to_string();
    assert!(!text.contains("https://") && !text.contains("Opened the requested page."));
}

use crate::browser_work::{BrowserProviderDestination, BrowserProviderWriter};
use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    task::{Context, Poll, Waker},
};

fn destination(provider: &str) -> BrowserProviderDestination {
    BrowserProviderDestination {
        provider: provider.into(),
        endpoint: if provider == "openai" { "wss://api.openai.com/v1/realtime" } else { "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1alpha.GenerativeService.BidiGenerateContentConstrained" }.into(),
        session: "fixture-session".into(), call: "fixture-original-call".into(), connection: "fixture-connection-1".into(),
    }
}
struct SocketWriter {
    destination: BrowserProviderDestination,
    socket: UnixStream,
    max: usize,
    pending: bool,
    polls: usize,
}
impl SocketWriter {
    fn new(destination: BrowserProviderDestination) -> (Self, UnixStream) {
        let (socket, reader) = UnixStream::pair().unwrap();
        socket.set_nonblocking(true).unwrap();
        reader.set_nonblocking(true).unwrap();
        (
            Self {
                destination,
                socket,
                max: usize::MAX,
                pending: false,
                polls: 0,
            },
            reader,
        )
    }
}
// SAFETY: fixture socket is owned, no deferred writes/queues/TLS flush; destination
// is immutable fixture metadata. A production authenticated writer is NOT inferred.
unsafe impl BrowserProviderWriter for SocketWriter {
    fn abort(&mut self) {} // Unbuffered fixture: no retained bytes to flush.
    fn destination(&self) -> &BrowserProviderDestination {
        &self.destination
    }
    fn poll_write(
        &mut self,
        _: &mut crate::browser_work::BrowserProviderWritePermit<'_>,
        _: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        self.polls += 1;
        if self.pending {
            return Poll::Pending;
        }
        Poll::Ready(self.socket.write(&bytes[..bytes.len().min(self.max)]))
    }
}
fn success() -> Value {
    json!({"status":"succeeded","summary":SUMMARY})
}
fn decode_frames(mut bytes: &[u8]) -> Vec<Value> {
    let mut out = Vec::new();
    while !bytes.is_empty() {
        assert_eq!(bytes[0], 0x81);
        assert_ne!(bytes[1] & 128, 0);
        let (n, header) = if bytes[1] & 127 == 126 {
            (u16::from_be_bytes([bytes[2], bytes[3]]) as usize, 4)
        } else {
            ((bytes[1] & 127) as usize, 2)
        };
        let mask = &bytes[header..header + 4];
        let payload: Vec<_> = bytes[header + 4..header + 4 + n]
            .iter()
            .enumerate()
            .map(|(i, b)| b ^ mask[i % 4])
            .collect();
        out.push(serde_json::from_slice(&payload).unwrap());
        bytes = &bytes[header + 4 + n..];
    }
    out
}
#[test]
fn browser_provider_absent_disclosure_cannot_reserve_or_write_private_result() {
    let mut f = ResultFixture::new("succeeded", success());
    f.report();
    let d = destination("openai");
    assert!(
        f.fixture
            .service
            .prepare_browser_provider_result(&f.speech, &"1".repeat(32), &"7".repeat(32), &d, 999)
            .is_err()
    );
    assert!(
        !f.fixture
            .service
            .state
            .dispatches
            .contains_key(&"7".repeat(32))
    );
    assert!(
        f.fixture
            .service
            .browser_report_receipt(&"1".repeat(32))
            .is_ok()
    );
}
#[test]
fn browser_provider_actual_frames_fixed_original_call_and_one_attempt() {
    for provider in ["openai", "gemini"] {
        let mut f = ResultFixture::new("succeeded", success());
        f.report();
        let d = destination(provider);
        let id = "1".repeat(32);
        let action = "7".repeat(32);
        f.fixture
            .service
            .provision_browser_provider_disclosure(&id, &d, 998)
            .unwrap();
        let mut a = f
            .fixture
            .service
            .prepare_browser_provider_result(&f.speech, &id, &action, &d, 999)
            .unwrap();
        let (mut writer, mut reader) = SocketWriter::new(d.clone());
        let mut cx = Context::from_waker(Waker::noop());
        assert!(matches!(
            f.fixture
                .service
                .poll_browser_provider_result(&f.speech, &mut a, &mut writer, 999, &mut cx)
                .unwrap(),
            Poll::Ready(Ok(true))
        ));
        let mut bytes = [0; 2048];
        let n = reader.read(&mut bytes).unwrap();
        let frames = decode_frames(&bytes[..n]);
        assert_eq!(frames.len(), if provider == "openai" { 2 } else { 1 });
        if provider == "openai" {
            assert_eq!(frames[0]["item"]["call_id"], d.call);
            assert_eq!(frames[1]["type"], "response.create");
        } else {
            assert_eq!(
                frames[0]["toolResponse"]["functionResponses"][0]["id"],
                d.call
            );
        }
        let wire = serde_json::to_string(&frames).unwrap();
        assert!(!wire.contains("https://example.com"));
        assert!(!wire.contains("PRIVATE_CANARY"));
        assert!(
            f.fixture
                .service
                .prepare_browser_provider_result(&f.speech, &id, &action, &d, 999)
                .is_err()
        );
        assert!(
            f.fixture
                .service
                .poll_browser_provider_result(&f.speech, &mut a, &mut writer, 999, &mut cx)
                .is_err()
        );
        assert_eq!(writer.polls, 1);
    }
}
#[test]
fn browser_provider_pending_partial_revoke_fences_actual_next_write() {
    for provider in ["openai", "gemini"] {
        let mut f = ResultFixture::new("succeeded", success());
        f.report();
        let d = destination(provider);
        let id = "1".repeat(32);
        f.fixture
            .service
            .provision_browser_provider_disclosure(&id, &d, 998)
            .unwrap();
        let mut a = f
            .fixture
            .service
            .prepare_browser_provider_result(&f.speech, &id, &"7".repeat(32), &d, 999)
            .unwrap();
        let (mut writer, mut reader) = SocketWriter::new(d);
        writer.max = 1;
        let mut cx = Context::from_waker(Waker::noop());
        assert!(matches!(
            f.fixture
                .service
                .poll_browser_provider_result(&f.speech, &mut a, &mut writer, 999, &mut cx)
                .unwrap(),
            Poll::Ready(Ok(false))
        ));
        writer.pending = true;
        assert!(
            f.fixture
                .service
                .poll_browser_provider_result(&f.speech, &mut a, &mut writer, 999, &mut cx)
                .unwrap()
                .is_pending()
        );
        f.fixture
            .service
            .revoke_browser_provider_disclosure(&id)
            .unwrap();
        writer.pending = false;
        assert!(
            f.fixture
                .service
                .poll_browser_provider_result(&f.speech, &mut a, &mut writer, 999, &mut cx)
                .is_err()
        );
        assert_eq!(writer.polls, 2);
        assert!(a.finished());
        let mut buf = [0; 16];
        assert_eq!(reader.read(&mut buf).unwrap(), 1);
        assert_eq!(
            reader.read(&mut buf).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        assert!(f.fixture.service.browser_report_receipt(&id).is_ok());
    }
}
#[test]
fn browser_provider_destination_retarget_is_not_authorized() {
    for field in ["provider", "endpoint", "session", "call", "connection"] {
        let mut f = ResultFixture::new("succeeded", success());
        f.report();
        let d = destination("openai");
        let id = "1".repeat(32);
        f.fixture
            .service
            .provision_browser_provider_disclosure(&id, &d, 998)
            .unwrap();
        let mut wrong = d.clone();
        match field {
            "provider" => wrong.provider = "gemini".into(),
            "endpoint" => wrong.endpoint.push_str("?redirect=bad"),
            "session" => wrong.session.push('2'),
            "call" => wrong.call.push('2'),
            "connection" => wrong.connection.push('2'),
            _ => unreachable!(),
        }
        assert!(
            f.fixture
                .service
                .prepare_browser_provider_result(&f.speech, &id, &"7".repeat(32), &wrong, 999)
                .is_err(),
            "{field}"
        );
        let mut a = f
            .fixture
            .service
            .prepare_browser_provider_result(&f.speech, &id, &"7".repeat(32), &d, 999)
            .unwrap();
        let (mut writer, _) = SocketWriter::new(wrong);
        let mut cx = Context::from_waker(Waker::noop());
        assert!(
            f.fixture
                .service
                .poll_browser_provider_result(&f.speech, &mut a, &mut writer, 999, &mut cx)
                .is_err()
        );
        assert_eq!(writer.polls, 0);
    }
}
#[test]
fn browser_provider_expiry_and_native_speech_lifecycle_fence_before_writer() {
    for fence in ["expiry", "speech.start", "speech-epoch", "config"] {
        let mut f = ResultFixture::new("succeeded", success());
        f.report();
        let d = destination("openai");
        let id = "1".repeat(32);
        f.fixture
            .service
            .provision_browser_provider_disclosure(&id, &d, 998)
            .unwrap();
        let mut a = f
            .fixture
            .service
            .prepare_browser_provider_result(&f.speech, &id, &"7".repeat(32), &d, 999)
            .unwrap();
        let (mut writer, _reader) = SocketWriter::new(d);
        writer.pending = true;
        let mut cx = Context::from_waker(Waker::noop());
        assert!(
            f.fixture
                .service
                .poll_browser_provider_result(&f.speech, &mut a, &mut writer, 999, &mut cx)
                .unwrap()
                .is_pending()
        );
        match fence {
            "speech.start" => {
                f.fixture
                    .service
                    .private_provision_owner(
                        f.speech.surface(),
                        vec!["speech.start".into()],
                        Default::default(),
                    )
                    .unwrap();
                let e = event(
                    f.speech.surface(),
                    "speech.start",
                    1,
                    json!({"utterance":"a".repeat(32),"position_ms":0}),
                );
                f.fixture
                    .service
                    .record_surface_event(&f.speech, &e, 999)
                    .unwrap();
            }
            "speech-epoch" => {
                f.fixture
                    .service
                    .record_surface_epoch(f.speech.surface(), 2)
                    .unwrap();
            }
            "config" => {
                let mut files = f.fixture.service.state.runtime.files.files().clone();
                files.remove("/code/face/work.json");
                f.fixture.service.state.runtime.files =
                    crate::filesystem::Snapshot::new(files).unwrap();
            }
            _ => {}
        }
        writer.pending = false;
        assert!(
            f.fixture
                .service
                .poll_browser_provider_result(
                    &f.speech,
                    &mut a,
                    &mut writer,
                    if fence == "expiry" { 1000 } else { 999 },
                    &mut cx
                )
                .is_err(),
            "{fence}"
        );
        assert_eq!(writer.polls, 1, "{fence}");
    }
}
