//! Bounds on individual HTTP messages, not the lifetime of an SSE response.
use super::*;
use std::io::{Cursor, Write};
use std::net::TcpListener;

/// Keep the connection open until the client returns: success or rejection
/// must not depend on EOF. The fixture consumes exactly one POST (no retry).
fn fixture(kind: &str, body: String) -> Result<Reply, Error> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let kind = kind.to_owned();
    let (release, hold) = std::sync::mpsc::channel::<()>();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream);
        let mut length = 0;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if line == "\r\n" {
                break;
            }
            if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = value.trim().parse().unwrap();
            }
        }
        let mut request = vec![0; length];
        reader.read_exact(&mut request).unwrap();
        let stream = reader.get_mut();
        write!(
            stream,
            "HTTP/1.1 200 OK\r\ncontent-type: {kind}\r\nconnection: close\r\n\r\n"
        )
        .unwrap();
        // Oversized fixtures may be rejected before the whole write completes.
        let _ = stream.write_all(body.as_bytes());
        let _ = hold.recv_timeout(Duration::from_secs(5));
    });
    let client = coglet_common::http::direct_client_builder()
        .timeout(Duration::from_secs(3))
        .build()
        .unwrap();
    let result = exchange(
        client.post(url).json(&json!({"id": 1})),
        Some(1),
        false,
        &|_, _| {},
    );
    drop(release);
    server.join().unwrap();
    result
}

#[test]
fn http_sse_exceeds_four_mib_before_the_matching_response() {
    let mut body = String::new();
    let comment = format!(": {}\n\n", "keepalive".repeat(100));
    let notification =
        "data: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/tools/list_changed\"}\n\n";
    while body.len() <= MAX_MESSAGE {
        body.push_str(&comment);
        body.push_str(notification);
    }
    body.push_str("data: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":42}\n\n");
    let reply = fixture("text/event-stream", body).unwrap();
    assert_eq!(reply.result.unwrap().unwrap(), json!(42));
    assert!(reply.changed);
}

#[test]
fn http_rejects_an_oversized_multiline_data_event_without_eof() {
    let line = format!("data: {}\n", "x".repeat(1024));
    let body = line.repeat(MAX_MESSAGE / 1024 + 1);
    assert!(
        matches!(fixture("text/event-stream", body), Err(Error::Broken(e)) if e == "oversized SSE data event")
    );
}

#[test]
fn http_rejects_an_oversized_unterminated_line_without_eof() {
    let body = format!(":{}", "x".repeat(MAX_MESSAGE));
    assert!(
        matches!(fixture("text/event-stream", body), Err(Error::Broken(e)) if e == "oversized SSE line")
    );
}

#[test]
fn http_json_cannot_hide_an_oversized_tail() {
    let mut body = "{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":42}".to_owned();
    body.push_str(&" ".repeat(MAX_MESSAGE));
    assert!(
        matches!(fixture("application/json", body), Err(Error::Broken(e)) if e == "oversized JSON response")
    );
}

#[test]
fn line_reader_stops_after_limit_plus_one_bytes() {
    // An infinite unterminated input cannot cause an unbounded read/allocation.
    let mut body = BufReader::with_capacity(64, std::io::repeat(b'x'));
    let mut called = false;
    assert!(
        matches!(events(&mut body, |_| { called = true; Ok(false) }), Err(Error::Broken(e)) if e == "oversized SSE line")
    );
    assert!(!called);
}

#[test]
fn data_limit_counts_inserted_newlines_and_resets_per_event() {
    let first = format!("data: {}\n", "x".repeat(MAX_MESSAGE - 7));
    let exact = format!("{first}data: 123456\n\n");
    let mut count = 0;
    events(Cursor::new(exact.repeat(2)), |data| {
        assert_eq!(data.len(), MAX_MESSAGE);
        count += 1;
        Ok(false)
    })
    .unwrap();
    assert_eq!(count, 2);
    let oversized = format!("{first}data: 1234567\n\n");
    assert!(
        matches!(events(Cursor::new(oversized), |_| panic!("oversized event delivered")), Err(Error::Broken(e)) if e == "oversized SSE data event")
    );
}
