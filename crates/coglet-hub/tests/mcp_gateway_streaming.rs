//! Real reqwest/HTTP streaming proof: an SSE response need not end to complete.
use coglet_hub::mcp_gateway::*;
use serde_json::json;
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::mpsc,
    time::{Duration, Instant},
};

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
        socket
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            )
            .unwrap();
        // Split frames and UTF-8 across real TCP writes, retaining the open body.
        for bytes in body.as_bytes().chunks(7) {
            socket.write_all(bytes).unwrap();
        }
        socket.flush().unwrap();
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
