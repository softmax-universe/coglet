//! Transport mechanics only: ephemeral local socket fixtures, NO enrollment,
//! signed deployment credential, browser effect, WorkRouter ack or success proof.
use super::*;
use crate::browser_work::BrowserDispatchAttempt;
use serde_json::json;

fn pair() -> (BrowserWorkAdapterSession, UnixStream) {
    let (stream, peer) = UnixStream::pair().unwrap();
    stream.set_nonblocking(true).unwrap();
    peer.set_nonblocking(true).unwrap();
    let clock = Instant::now();
    let session = SurfaceSession::new(
        SurfaceBinding::new(format!("surface:{}", "1".repeat(64)), vec![]).unwrap(),
    );
    (
        BrowserWorkAdapterSession {
            stream,
            session,
            clock,
            until: clock + Duration::from_secs(30),
            header: [0; 4],
            header_read: 0,
            body: vec![],
            body_read: 0,
            frame_until: None,
            control: None,
            closed: false,
            gate: None,
            inflight: None,
            poisoned: false,
        },
        peer,
    )
}
fn hello() -> Vec<u8> {
    let body = crate::cbor(
        &json!({"type":"hello","body":{"surface":format!("surface:{}","1".repeat(64)),
        "offer":{"versions":["0.1"]},"clock":100,"correlation_id":"a".repeat(32)}}),
    )
    .unwrap();
    let mut bytes = (body.len() as u32).to_be_bytes().to_vec();
    bytes.extend(body);
    bytes
}
fn attempt(bytes: Vec<u8>) -> BrowserDispatchAttempt {
    BrowserDispatchAttempt {
        instance: "fixture".into(),
        surface: format!("surface:{}", "1".repeat(64)),
        request: "a".repeat(32),
        action: "b".repeat(32),
        bytes,
        written: 0,
        abandoned: false,
    }
}
#[test]
fn browser_channel_fragmented_actual_hello_and_receiver_identity() {
    let (mut channel, mut peer) = pair();
    let wire = hello();
    peer.write_all(&wire[..2]).unwrap();
    assert!(channel.poll_receive().unwrap().is_pending());
    let deadline = channel.frame_until;
    peer.write_all(&wire[2..5]).unwrap();
    assert!(channel.poll_receive().unwrap().is_pending());
    assert_eq!(channel.frame_until, deadline);
    peer.write_all(&wire[5..]).unwrap();
    assert!(channel.poll_receive().unwrap().is_ready());
    assert_eq!(
        channel.session().surface(),
        format!("surface:{}", "1".repeat(64))
    );
    assert_eq!(channel.session().grant_epoch(), 0);
    assert!(channel.poll_control().unwrap().is_ready());
    let mut reply = [0; 1024];
    let n = peer.read(&mut reply).unwrap();
    assert_eq!(
        u32::from_be_bytes(reply[..4].try_into().unwrap()) as usize,
        n - 4
    );
    let reply: serde_json::Value = coglet_types::decode_profile(&reply[4..n])
        .unwrap()
        .deserialized()
        .unwrap();
    assert_eq!(reply["type"], "hello_reply");
    assert!(!channel.session.has_queued_output());
    drop(peer);
    assert!(channel.poll_receive().is_err());
    assert!(channel.closed);
}
#[test]
fn browser_channel_expired_lease_refuses_even_buffered_health() {
    for buffered in [false, true] {
        let (mut channel, mut peer) = pair();
        peer.write_all(&hello()).unwrap();
        assert!(channel.poll_receive().unwrap().is_ready());
        let received = channel.session.test_last_received();
        if buffered {
            let body = crate::cbor(&json!({"type":"health","body":{
                "state":"ready","clock":200,"pending":0,"correlation_id":"b".repeat(32)
            }}))
            .unwrap();
            peer.write_all(&(body.len() as u32).to_be_bytes()).unwrap();
            peer.write_all(&body).unwrap();
        }
        // Model a blocked owner, without scheduler-dependent sleeps. Buffered
        // input is not permission to revive a session after its lease expired.
        channel.clock = Instant::now() - Duration::from_millis(3250);
        assert!(channel.poll_receive().is_err());
        assert!(channel.closed);
        assert_eq!(channel.session.test_last_received(), received);
    }
}
#[test]
fn browser_channel_original_writer_refuses_payload_swap_and_second_poll() {
    for swap in [true, false] {
        let (mut channel, mut peer) = pair();
        let original = attempt(hello());
        let (_, mut writer) = channel.dispatch_parts(&original).unwrap();
        if swap {
            assert!(matches!(
                writer.poll_write_transport_fixture(&[0; 4]),
                Poll::Ready(Err(_))
            ));
        } else {
            assert!(matches!(
                writer.poll_write_transport_fixture(&original.bytes),
                Poll::Ready(Ok(_))
            ));
            assert!(matches!(
                writer.poll_write_transport_fixture(&original.bytes),
                Poll::Ready(Err(_))
            ));
        }
        drop(writer);
        assert!(channel.poisoned);
        let mut bytes = [0; 1024];
        let n = peer.read(&mut bytes).unwrap();
        assert_eq!(n, if swap { 0 } else { original.bytes.len() });
    }
}
#[test]
fn browser_channel_partial_cursor_no_control_interleave_and_gate_revoke() {
    use std::os::fd::AsRawFd;
    let (mut channel, mut peer) = pair();
    let gate = OutputGate::new_closed();
    gate.enable().unwrap();
    channel.gate = Some(gate.clone());
    let size: libc::c_int = 4096;
    assert_eq!(
        unsafe {
            libc::setsockopt(
                channel.stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_SNDBUF,
                (&size as *const libc::c_int).cast(),
                std::mem::size_of_val(&size) as libc::socklen_t,
            )
        },
        0
    );
    let mut original = attempt(vec![0x55; SURFACE_MAX_FRAME]);
    let (_, mut writer) = channel.dispatch_parts(&original).unwrap();
    let Poll::Ready(Ok(n)) = writer.poll_write_transport_fixture(&original.bytes) else {
        panic!("expected first partial nonblocking write")
    };
    drop(writer);
    assert!(n > 0 && n < original.bytes.len());
    original.written = n;
    peer.write_all(&hello()).unwrap();
    assert!(channel.poll_receive().unwrap().is_ready());
    assert!(channel.poll_control().unwrap().is_pending());
    let mut received = vec![0; n];
    peer.read_exact(&mut received).unwrap();
    assert_eq!(received, vec![0x55; n]);
    let mut wrong = attempt(vec![0x55; SURFACE_MAX_FRAME]);
    wrong.action = "c".repeat(32);
    assert!(channel.dispatch_parts(&wrong).is_err());
    let (mut replacement, _) = pair();
    assert!(replacement.dispatch_parts(&original).is_err());
    gate.revoke().unwrap();
    let (_, mut writer) = channel.dispatch_parts(&original).unwrap();
    assert!(matches!(
        writer.poll_write_transport_fixture(&original.bytes[n..]),
        Poll::Ready(Err(_))
    ));
    drop(writer);
    assert!(channel.poisoned);
    let mut byte = [0];
    assert_eq!(peer.read(&mut byte).unwrap(), 0);
    channel.close();
}
