use coglet_llm::pool_http::{Control, Error, Gate, Phase, Request, Result, exchange};
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
const BOUND: Duration = Duration::from_secs(5);
#[derive(Default)]
struct Writer {
    allowed: bool,
    retained: Vec<u8>,
    calls: Vec<Phase>,
}
type Hook = Box<dyn FnMut(Phase) + Send>;
struct Host {
    writer: Arc<Mutex<Writer>>,
    before: Option<Hook>,
    after: Option<Hook>,
}
impl Host {
    fn new() -> Self {
        Self {
            writer: Arc::new(Mutex::new(Writer {
                allowed: true,
                ..Writer::default()
            })),
            before: None,
            after: None,
        }
    }
}
impl Gate for Host {
    type Writer<'writer> = Writer;
    fn with_writer<T>(
        &mut self,
        phase: Phase,
        _control: &Control<'_>,
        callback: impl FnOnce(&mut Writer) -> Result<T>,
    ) -> Result<T> {
        if let Some(before) = self.before.as_mut() {
            before(phase);
        }
        let mut writer = self.writer.lock().unwrap();
        // This test host reauthorizes AFTER acquiring the same writer as callback.
        if !writer.allowed {
            return Err(Error::Denied);
        }
        writer.calls.push(phase);
        let result = callback(&mut writer);
        if let Some(after) = self.after.as_mut() {
            after(phase);
        }
        result
    }
}
fn control(cancelled: &AtomicBool) -> Control<'_> {
    Control {
        cancelled,
        deadline: Instant::now() + BOUND,
    }
}
fn listener() -> TcpListener {
    TcpListener::bind("127.0.0.1:0").unwrap()
}
fn request(address: SocketAddr, body: &[u8]) -> Request {
    Request::post(
        address,
        "/v1/messages",
        &[
            ("Content-Type", "application/json"),
            ("x-test", "synthetic"),
        ],
        body,
    )
    .unwrap()
}
fn accept(listener: &TcpListener) -> TcpStream {
    let (stream, _) = listener.accept().unwrap();
    stream.set_read_timeout(Some(BOUND)).unwrap();
    stream.set_write_timeout(Some(BOUND)).unwrap();
    stream
}
fn read_request(stream: &mut TcpStream) -> Vec<u8> {
    let mut raw = Vec::new();
    loop {
        let mut part = [0; 2048];
        let n = stream.read(&mut part).unwrap();
        assert_ne!(n, 0);
        raw.extend_from_slice(&part[..n]);
        if let Some(offset) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = std::str::from_utf8(&raw[..offset]).unwrap();
            let length: usize = head
                .lines()
                .find_map(|line| line.strip_prefix("Content-Length: "))
                .unwrap()
                .parse()
                .unwrap();
            if raw.len() == offset + 4 + length {
                return raw;
            }
        }
    }
}
fn retain(writer: &mut Writer, response: coglet_llm::pool_http::Response<'_>) -> Result<()> {
    assert_eq!(response.status, 200);
    assert!(writer.allowed);
    assert_eq!(writer.calls.last(), Some(&Phase::Retain));
    writer.retained.extend_from_slice(response.body);
    Ok(())
}

#[test]
fn real_exchange_and_writer_owned_retention() {
    let listener = listener();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let mut stream = accept(&listener);
        let raw = read_request(&mut stream);
        assert!(raw.starts_with(b"POST /v1/messages HTTP/1.1\r\n"));
        assert!(raw.windows(19).any(|w| w == b"Connection: close\r\n"));
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello")
            .unwrap();
    });
    let mut host = Host::new();
    exchange(
        request(address, b"{}"),
        &mut host,
        &control(&AtomicBool::new(false)),
        retain,
    )
    .unwrap();
    assert_eq!(host.writer.lock().unwrap().retained, b"hello");
    server.join().unwrap();
}

// Channels order server fragments against client read callbacks, without sleeps
// as readiness evidence. TCP may split/coalesce bytes; WouldBlock is permitted.
#[test]
fn fragmented_content_length_and_chunked() {
    for fragments in [
        vec![
            b"HTTP/1.1 200 OK\r\nContent-Len".to_vec(),
            b"gth: 5\r\n\r\nh".to_vec(),
            b"ello".to_vec(),
        ],
        vec![
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec(),
            b"2\r".to_vec(),
            b"\nhe\r\n3\r\nllo\r\n0\r\n\r\n".to_vec(),
        ],
    ] {
        let listener = listener();
        let address = listener.local_addr().unwrap();
        let (read_tx, read_rx) = mpsc::channel();
        let (sent_tx, sent_rx) = mpsc::channel();
        let server = thread::spawn(move || {
            let mut stream = accept(&listener);
            read_request(&mut stream);
            for fragment in fragments {
                stream.write_all(&fragment).unwrap();
                sent_tx.send(()).unwrap();
                read_rx.recv_timeout(BOUND * 3).unwrap();
            }
        });
        let mut host = Host::new();
        // Every read callback may WouldBlock. A send token permits one read
        // callback, and its completion permits the server's next fragment.
        host.before = Some(Box::new(move |phase| {
            if phase == Phase::Read {
                match sent_rx.recv_timeout(BOUND * 3) {
                    Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => (),
                    Err(mpsc::RecvTimeoutError::Timeout) => panic!("fragment not sent"),
                }
            }
        }));
        host.after = Some(Box::new(move |phase| {
            if phase == Phase::Read {
                read_tx.send(()).ok();
            }
        }));
        // Server exit drops its sender, permitting the final EOF read callback.
        exchange(
            request(address, b"{}"),
            &mut host,
            &control(&AtomicBool::new(false)),
            retain,
        )
        .unwrap();
        assert_eq!(host.writer.lock().unwrap().retained, b"hello");
        server.join().unwrap();
    }
}

#[test]
fn malformed_oversize_truncated_redirect_and_encodings_refused() {
    let mut cases: Vec<Vec<u8>> = [
        "HTTP/1.1 200 OK\r\nContent-Length: 1\r\nContent-Length: 1\r\n\r\nx",
        "HTTP/1.1 200 OK\r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\nx",
        "HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nx",
        "HTTP/1.1 200 OK\r\nContent-Length: 1\r\n\r\nxx",
        "HTTP/1.1 200 OK\r\nContent-Length: 1048577\r\n\r\n",
        "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/\r\nContent-Length: 0\r\n\r\n",
        "HTTP/1.1 101 Upgrade\r\nUpgrade: websocket\r\n\r\n",
        "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nContent-Encoding: gzip\r\n\r\n",
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip, chunked\r\n\r\n",
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n1\r\nx\r\n",
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\nX-Trailer: no\r\n\r\n",
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n100001\r\n",
        "HTTP/1.1 200 OK\nContent-Length: 0\n\n",
        "HTTP/1.1 200 OK\r\n\r\n",
        "HTTP/1.1 200 OK\r\nContent-Length: +1\r\n\r\nx",
    ]
    .iter()
    .map(|s| s.as_bytes().to_vec())
    .collect();
    cases.push(
        format!(
            "HTTP/1.1 200 OK\r\nX-Large: {}\r\nContent-Length: 0\r\n\r\n",
            "x".repeat(17000)
        )
        .into_bytes(),
    );
    cases.push(
        format!(
            "HTTP/1.1 200 OK\r\n{}Content-Length: 0\r\n\r\n",
            (0..33).map(|n| format!("X-{n}: x\r\n")).collect::<String>()
        )
        .into_bytes(),
    );
    for raw in cases {
        let listener = listener();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let mut stream = accept(&listener);
            read_request(&mut stream);
            let _ = stream.write_all(&raw); // early refusal may close while writing
        });
        let mut host = Host::new();
        assert!(
            exchange(
                request(address, b"{}"),
                &mut host,
                &control(&AtomicBool::new(false)),
                retain
            )
            .is_err()
        );
        assert!(host.writer.lock().unwrap().retained.is_empty());
        server.join().unwrap();
    }
}

#[test]
fn postblocked_writer_revocation_sends_nothing() {
    let listener = listener();
    let address = listener.local_addr().unwrap();
    let (blocked_tx, blocked_rx) = mpsc::channel();
    let (resume_tx, resume_rx) = mpsc::channel();
    let mut host = Host::new();
    let writer = host.writer.clone();
    host.before = Some(Box::new(move |phase| {
        if phase == Phase::Write {
            blocked_tx.send(()).unwrap();
            resume_rx.recv_timeout(BOUND * 3).unwrap();
        }
    }));
    let client = thread::spawn(move || {
        exchange(
            request(address, b"{}"),
            &mut host,
            &control(&AtomicBool::new(false)),
            retain,
        )
    });
    let mut stream = accept(&listener);
    blocked_rx.recv_timeout(BOUND * 3).unwrap();
    writer.lock().unwrap().allowed = false;
    resume_tx.send(()).unwrap();
    assert_eq!(client.join().unwrap(), Err(Error::Denied));
    let mut received = Vec::new();
    stream.read_to_end(&mut received).unwrap();
    assert!(received.is_empty());
    assert!(!writer.lock().unwrap().calls.contains(&Phase::Write));
}

#[test]
fn partial_send_then_revocation_permits_no_later_syscall_or_retry() {
    let listener = listener();
    let address = listener.local_addr().unwrap();
    let (wrote_tx, wrote_rx) = mpsc::channel();
    let (resume_tx, resume_rx) = mpsc::channel();
    let mut host = Host::new();
    let writer = host.writer.clone();
    let mut writes = 0;
    host.before = Some(Box::new(move |phase| {
        if phase == Phase::Write {
            writes += 1;
            if writes == 2 {
                wrote_tx.send(()).unwrap();
                resume_rx.recv_timeout(BOUND * 3).unwrap();
            }
        }
    }));
    let client = thread::spawn(move || {
        exchange(
            request(address, &vec![b'x'; 32768]),
            &mut host,
            &control(&AtomicBool::new(false)),
            retain,
        )
    });
    let mut stream = accept(&listener);
    wrote_rx.recv_timeout(BOUND * 3).unwrap();
    // Second write is blocked BEFORE acquisition. Revocation wins that writer.
    writer.lock().unwrap().allowed = false;
    resume_tx.send(()).unwrap();
    assert_eq!(client.join().unwrap(), Err(Error::Denied));
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).unwrap();
    assert!(!raw.is_empty() && raw.len() <= 4096);
    assert_eq!(
        writer
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|p| **p == Phase::Write)
            .count(),
        1
    );
    listener.set_nonblocking(true).unwrap();
    assert!(matches!(listener.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock));
}

#[test]
fn decoded_response_cannot_escape_denied_retention() {
    let listener = listener();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let mut stream = accept(&listener);
        read_request(&mut stream);
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello")
            .unwrap();
    });
    let mut host = Host::new();
    let writer = host.writer.clone();
    host.before = Some(Box::new(move |phase| {
        if phase == Phase::Retain {
            writer.lock().unwrap().allowed = false;
        }
    }));
    assert_eq!(
        exchange(
            request(address, b"{}"),
            &mut host,
            &control(&AtomicBool::new(false)),
            |_, _| panic!("retention must not run")
        ),
        Err(Error::Denied)
    );
    assert!(host.writer.lock().unwrap().retained.is_empty());
    server.join().unwrap();
}

#[test]
fn cancellation_resampled_after_writer_acquisition_and_initial_deadline() {
    let listener = listener();
    let address = listener.local_addr().unwrap();
    let cancelled = Arc::new(AtomicBool::new(false));
    let cancellation = cancelled.clone();
    let mut host = Host::new();
    host.before = Some(Box::new(move |phase| {
        if phase == Phase::Write {
            cancellation.store(true, Ordering::Release);
        }
    }));
    assert_eq!(
        exchange(
            request(address, b"{}"),
            &mut host,
            &control(&cancelled),
            retain
        ),
        Err(Error::Cancelled)
    );
    let mut stream = accept(&listener);
    let mut bytes = Vec::new();
    stream.read_to_end(&mut bytes).unwrap();
    assert!(bytes.is_empty());
    let expired = Control {
        deadline: Instant::now(),
        cancelled: &AtomicBool::new(false),
    };
    assert_eq!(
        exchange(request(address, b"{}"), &mut Host::new(), &expired, retain),
        Err(Error::Deadline)
    );
}

#[test]
fn body_wait_obeys_overall_deadline_and_has_no_implicit_retry() {
    let listener = listener();
    let address = listener.local_addr().unwrap();
    let (ready_tx, ready_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let server = thread::spawn(move || {
        let mut stream = accept(&listener);
        read_request(&mut stream);
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nh")
            .unwrap();
        ready_tx.send(()).unwrap();
        done_rx.recv_timeout(BOUND * 3).unwrap();
        listener.set_nonblocking(true).unwrap();
        assert!(matches!(listener.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock));
    });
    let client = thread::spawn(move || {
        let cancelled = AtomicBool::new(false);
        let deadline = Control {
            cancelled: &cancelled,
            deadline: Instant::now() + BOUND,
        };
        exchange(request(address, b"{}"), &mut Host::new(), &deadline, retain)
    });
    ready_rx.recv_timeout(BOUND * 3).unwrap();
    assert_eq!(client.join().unwrap(), Err(Error::Deadline));
    done_tx.send(()).unwrap();
    server.join().unwrap();
}

#[test]
fn deadline_resampled_inside_callback_after_blocked_acquisition() {
    let listener = listener();
    let address = listener.local_addr().unwrap();
    let deadline = Instant::now() + BOUND;
    let (blocked_tx, blocked_rx) = mpsc::channel();
    let (resume_tx, resume_rx) = mpsc::channel();
    let mut host = Host::new();
    host.before = Some(Box::new(move |phase| {
        if phase == Phase::Write {
            blocked_tx.send(()).unwrap();
            resume_rx.recv_timeout(BOUND * 3).unwrap();
        }
    }));
    let client = thread::spawn(move || {
        let cancelled = AtomicBool::new(false);
        let control = Control {
            deadline,
            cancelled: &cancelled,
        };
        exchange(request(address, b"{}"), &mut host, &control, retain)
    });
    let mut stream = accept(&listener);
    blocked_rx.recv_timeout(BOUND * 3).unwrap();
    // Channel proves arrival at the blocked acquisition; this wait only expires
    // the clock, never stands in for transport/gate readiness.
    while Instant::now() < deadline {
        thread::sleep(deadline.saturating_duration_since(Instant::now()));
    }
    resume_tx.send(()).unwrap();
    assert_eq!(client.join().unwrap(), Err(Error::Deadline));
    let mut bytes = Vec::new();
    stream.read_to_end(&mut bytes).unwrap();
    assert!(bytes.is_empty());
}

#[test]
fn closed_response_does_not_retry_or_retain() {
    let listener = listener();
    let address = listener.local_addr().unwrap();
    let (done_tx, done_rx) = mpsc::channel();
    let server = thread::spawn(move || {
        let mut stream = accept(&listener);
        read_request(&mut stream);
        drop(stream);
        done_rx.recv_timeout(BOUND * 3).unwrap();
        listener.set_nonblocking(true).unwrap();
        assert!(matches!(listener.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock));
    });
    let mut host = Host::new();
    assert_eq!(
        exchange(
            request(address, b"{}"),
            &mut host,
            &control(&AtomicBool::new(false)),
            retain
        ),
        Err(Error::Framing)
    );
    let writer = host.writer.lock().unwrap();
    assert!(writer.retained.is_empty());
    assert_eq!(
        writer
            .calls
            .iter()
            .filter(|p| **p == Phase::Connect)
            .count(),
        1
    );
    done_tx.send(()).unwrap();
    server.join().unwrap();
}

#[test]
fn trusted_request_header_and_endpoint_hygiene() {
    let address = "127.0.0.1:1234".parse().unwrap();
    for headers in [
        vec![("Host", "other")],
        vec![("X", "a\r\nb")],
        vec![("X", "1"), ("x", "2")],
        vec![("Transfer-Encoding", "chunked")],
        vec![("Bad Name", "x")],
    ] {
        assert!(matches!(
            Request::post(address, "/ok", &headers, b"{}"),
            Err(Error::InvalidRequest)
        ));
    }
    for path in [
        "http://other/",
        "//other/",
        "/x?query",
        "/x#fragment",
        "/x y",
        "/x\r\n",
    ] {
        assert!(Request::post(address, path, &[], b"").is_err());
    }
    assert!(Request::post("192.0.2.1:1234".parse().unwrap(), "/", &[], b"").is_err());
    assert!(Request::post(address, "/", &[], &vec![0; 1048577]).is_err());
}
