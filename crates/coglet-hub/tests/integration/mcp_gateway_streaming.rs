//! Real reqwest/HTTP streaming proof: an SSE response need not end to complete.
use coglet_hub::mcp_gateway::*;
use serde_json::json;
use std::{
    io::{self, Read, Write},
    net::TcpListener,
    sync::mpsc,
    time::{Duration, Instant},
};

fn write_response(mut writer: impl Write, body: &str) -> io::Result<()> {
    let result = (|| {
        writer.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
        )?;
        // Split frames and UTF-8 across real TCP writes, retaining the open body.
        for bytes in body.as_bytes().chunks(7) {
            writer.write_all(bytes)?;
        }
        writer.flush()
    })();
    match result {
        // The client may finish (including TooLarge) before we finish writing.
        // Its result is asserted by the caller; other fixture failures still fail.
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset
            ) =>
        {
            Ok(())
        }
        result => result,
    }
}

fn stream_response(body: &'static str, limit: usize) -> Result<UpstreamResponse, VendorError> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let (release, blocked) = mpsc::channel();
    let thread = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut request = Vec::new();
        let mut chunk = [0; 2048];
        // Consume the full request, so early response completion doesn't reset it.
        loop {
            let n = socket.read(&mut chunk).unwrap();
            assert!(n > 0);
            request.extend_from_slice(&chunk[..n]);
            if let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                let header = String::from_utf8_lossy(&request[..end]).to_lowercase();
                let length: usize = header
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length: "))
                    .unwrap()
                    .trim()
                    .parse()
                    .unwrap();
                if request.len() >= end + 4 + length {
                    break;
                }
            }
        }
        write_response(&mut socket, body).unwrap();
        let _ = blocked.recv_timeout(Duration::from_secs(4));
    });
    let vendor = ComposioVendor::loopback_plaintext_for_tests(
        &format!("http://{addr}"),
        Secret::new("vendor-key-never-exported"),
        limit,
    )
    .unwrap();
    let start = Instant::now();
    let result = vendor.forward(
        &VendorSession {
            session_id: "s1".into(),
            mcp_url: format!("http://{addr}/tool_router/v3/s1/mcp"),
        },
        UpstreamRequest {
            body: serde_json::to_vec(&json!({"jsonrpc":"2.0","id":7,"method":"tools/list"}))
                .unwrap(),
            mcp_session_id: None,
            protocol_version: None,
            timeout: Duration::from_secs(2),
        },
    );
    let elapsed = start.elapsed();
    let _ = release.send(());
    thread.join().unwrap();
    assert!(
        elapsed < Duration::from_secs(1),
        "must complete before vendor connection EOF/timeout: {elapsed:?}"
    );
    result
}
// Inject each failure without depending on TCP buffering or disconnect timing.
struct FailingWriter {
    writes_left: usize,
    kind: io::ErrorKind,
}

impl Write for FailingWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.writes_left == 0 {
            return Err(self.kind.into());
        }
        self.writes_left -= 1;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Err(self.kind.into())
    }
}

#[test]
fn fixture_response_only_tolerates_client_disconnects() {
    for kind in [
        io::ErrorKind::BrokenPipe,
        io::ErrorKind::ConnectionReset,
        io::ErrorKind::PermissionDenied,
        io::ErrorKind::TimedOut,
        io::ErrorKind::WriteZero,
    ] {
        // Header, first body chunk, later body chunk, and flush respectively.
        for writes_left in 0..=3 {
            let result = write_response(FailingWriter { writes_left, kind }, "12345678");
            if matches!(
                kind,
                io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset
            ) {
                result.unwrap();
            } else {
                assert_eq!(result.unwrap_err().kind(), kind);
            }
        }
    }
}

#[test]
fn gateway_vendor_sse_returns_matching_response_without_waiting_for_eof() {
    let response = stream_response("data: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/message\",\"params\":{}}\r\n\r\ndata: {\"jsonrpc\":\"2.0\",\"id\":99,\"result\":{}}\r\n\r\ndata: {\"jsonrpc\":\"2.0\",\"id\":7,\"result\":{\"tools\":[]}}\r\n\r\n", 65536).unwrap();
    assert!(
        String::from_utf8(response.body)
            .unwrap()
            .contains("\"id\":7")
    );
}
#[test]
fn gateway_vendor_sse_caps_notifications_before_matching_response() {
    assert_eq!(stream_response("data: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/message\",\"params\":{\"text\":\"very long notification exceeds the configured byte budget\"}}\n\n", 32).unwrap_err(), VendorError::TooLarge);
}
