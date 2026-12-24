//! Qualifies the bounded host-side CONNECT relay over real loopback sockets
//! and Unix socket pairs. Like `egress.rs`, this proves policy, audit and
//! limit behaviour; it cannot prove a guest has no NIC.
use coglet_worker_control::egress::*;
use coglet_worker_control::egress_proxy::*;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

type Guard = EgressGuard<MemoryAudit, TcpConnector>;

fn quick() -> ProxyLimits {
    ProxyLimits {
        max_request_bytes: 512,
        request_timeout: Duration::from_millis(300),
        idle_timeout: Duration::from_millis(300),
        max_duration: Duration::from_secs(10),
        max_bytes_per_direction: 1 << 20,
    }
}

/// Guard that allows `127.0.0.1:port` and may dial loopback.
fn open_guard(port: u16) -> Guard {
    EgressGuard::new(
        EgressPolicy::new().allow("127.0.0.1", port).unwrap(),
        MemoryAudit::default(),
        TcpConnector::new(Duration::from_secs(2)).allow_non_public(),
    )
}

/// Runs one connection on a thread; returns the worker end and the outcome.
fn serve<S: AuditSink + 'static>(
    guard: Arc<EgressGuard<S, TcpConnector>>,
    limits: ProxyLimits,
) -> (UnixStream, thread::JoinHandle<ProxyOutcome>) {
    let (host_end, worker_end) = UnixStream::pair().unwrap();
    let h = thread::spawn(move || serve_connection(&*guard, "w1", host_end, &limits));
    (worker_end, h)
}

fn status_line(s: &mut UnixStream) -> String {
    let mut out = Vec::new();
    let mut b = [0u8; 1];
    while !out.ends_with(b"\r\n\r\n") {
        if s.read(&mut b).unwrap() == 0 {
            break;
        }
        out.push(b[0]);
    }
    String::from_utf8_lossy(&out)
        .lines()
        .next()
        .unwrap_or_default()
        .to_string()
}

/// Echo server; also records everything it received.
fn echo() -> (u16, Arc<Mutex<Vec<u8>>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    thread::spawn(move || {
        if let Ok((mut s, _)) = l.accept() {
            let mut buf = [0u8; 1024];
            while let Ok(n) = s.read(&mut buf) {
                if n == 0 {
                    break;
                }
                log.lock().unwrap().extend_from_slice(&buf[..n]);
                if s.write_all(&buf[..n]).is_err() {
                    break;
                }
            }
        }
    });
    (port, seen)
}

/// Listener that counts accepted connections (to prove nothing was dialled).
fn counting_listener() -> (u16, Arc<AtomicUsize>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let n = Arc::new(AtomicUsize::new(0));
    let c = n.clone();
    thread::spawn(move || {
        for _ in l.incoming().flatten() {
            c.fetch_add(1, Ordering::SeqCst);
        }
    });
    (port, n)
}

#[test]
fn allowlisted_connect_tunnels_bytes_and_audits_allow() {
    let (port, seen) = echo();
    let guard = Arc::new(open_guard(port));
    let (mut w, h) = serve(guard.clone(), quick());
    // The head and the first payload bytes arrive in one write; none may be lost.
    w.write_all(
        format!(
            "CONNECT 127.0.0.1:{port} HTTP/1.1\r\nHost: x\r\nProxy-Authorization: Basic c2VjcmV0\r\n\r\nhello"
        )
        .as_bytes(),
    )
    .unwrap();
    // Exactly the status line and blank line: no framing headers on a tunnel.
    let established = b"HTTP/1.1 200 Connection Established\r\n\r\n";
    let mut reply = vec![0u8; established.len()];
    w.read_exact(&mut reply).unwrap();
    assert_eq!(reply, established);
    let mut got = [0u8; 5];
    w.read_exact(&mut got).unwrap();
    assert_eq!(&got, b"hello");
    w.shutdown(std::net::Shutdown::Write).unwrap();
    let ProxyOutcome::Tunnel(report) = h.join().unwrap() else {
        panic!("expected tunnel");
    };
    assert_eq!((report.to_destination, report.to_worker), (5, 5));
    assert_eq!(report.end, TunnelEnd::Closed);
    // Headers the worker sent never reach the destination.
    assert_eq!(seen.lock().unwrap().as_slice(), b"hello");
    let rec = guard.sink().records();
    assert_eq!(rec.len(), 1);
    assert_eq!(rec[0].outcome, Outcome::Allow);
}

#[test]
fn non_allowlisted_destination_is_refused_without_dialling() {
    let (port, accepted) = counting_listener();
    let guard = Arc::new(open_guard(port ^ 1)); // different port: not allowlisted
    let (mut w, h) = serve(guard.clone(), quick());
    w.write_all(format!("CONNECT 127.0.0.1:{port} HTTP/1.1\r\n\r\n").as_bytes())
        .unwrap();
    assert_eq!(status_line(&mut w), "HTTP/1.1 403 Forbidden");
    assert_eq!(
        h.join().unwrap(),
        ProxyOutcome::Refused {
            status: 403,
            kind: RejectKind::NotAllowlisted
        }
    );
    thread::sleep(Duration::from_millis(50));
    assert_eq!(accepted.load(Ordering::SeqCst), 0);
    let rec = guard.sink().records();
    assert_eq!(rec.len(), 1);
    assert_eq!(rec[0].outcome, Outcome::Reject(RejectKind::NotAllowlisted));
}

#[test]
fn refusal_reply_never_echoes_internal_detail() {
    let guard = Arc::new(open_guard(1));
    let (mut w, h) = serve(guard, quick());
    w.write_all(b"CONNECT secret.internal:443 HTTP/1.1\r\n\r\n")
        .unwrap();
    let mut all = String::new();
    w.read_to_string(&mut all).unwrap();
    h.join().unwrap();
    assert!(all.starts_with("HTTP/1.1 403 Forbidden\r\n"));
    assert!(!all.contains("secret.internal") && !all.contains("allowlisted"));
}

#[test]
fn malformed_requests_are_refused_and_audited() {
    let cases: &[(&[u8], &str)] = &[
        (b"GET http://example.com/ HTTP/1.1\r\n\r\n", "method"),
        (b"CONNECT example.com HTTP/1.1\r\n\r\n", "no port"),
        (b"CONNECT example.com:99999 HTTP/1.1\r\n\r\n", "port range"),
        (b"CONNECT example.com:0 HTTP/1.1\r\n\r\n", "port zero"),
        (b"CONNECT ::1:443 HTTP/1.1\r\n\r\n", "bare v6"),
        (b"CONNECT example.com:443 HTTP/2\r\n\r\n", "version"),
        (b"CONNECT example.com:443\r\n\r\n", "no version"),
        (b"CONNECT bad host!:443 HTTP/1.1\r\n\r\n", "spaces"),
        (b"CONNECT \xff\xfe:443 HTTP/1.1\r\n\r\n", "binary"),
    ];
    for (req, label) in cases {
        let guard = Arc::new(open_guard(443));
        let (mut w, h) = serve(guard.clone(), quick());
        w.write_all(req).unwrap();
        let line = status_line(&mut w);
        assert_eq!(line, "HTTP/1.1 400 Bad Request", "{label}");
        let out = h.join().unwrap();
        assert!(
            matches!(
                out,
                ProxyOutcome::Refused {
                    status: 400,
                    kind: RejectKind::Malformed
                }
            ),
            "{label}: {out:?}"
        );
        let rec = guard.sink().records();
        assert_eq!(rec.len(), 1, "{label}");
        assert_eq!(rec[0].outcome, Outcome::Reject(RejectKind::Malformed));
        assert!(rec[0].target.is_ascii(), "{label}");
    }
}

#[test]
fn bracketed_ipv6_literal_is_parsed_and_policy_checked() {
    let guard = Arc::new(open_guard(443));
    let (mut w, h) = serve(guard.clone(), quick());
    w.write_all(b"CONNECT [2001:db8::1]:443 HTTP/1.1\r\n\r\n")
        .unwrap();
    assert_eq!(status_line(&mut w), "HTTP/1.1 403 Forbidden");
    h.join().unwrap();
    assert_eq!(guard.sink().records()[0].target, "2001:db8::1:443");
}

#[test]
fn oversized_head_is_refused_at_the_limit() {
    let guard = Arc::new(open_guard(443));
    let (mut w, h) = serve(guard.clone(), quick());
    let mut req = b"CONNECT example.com:443 HTTP/1.1\r\nX: ".to_vec();
    req.extend(std::iter::repeat_n(b'a', 1000));
    let _ = w.write_all(&req);
    assert_eq!(status_line(&mut w), "HTTP/1.1 400 Bad Request");
    assert!(matches!(
        h.join().unwrap(),
        ProxyOutcome::Refused { status: 400, .. }
    ));
    assert_eq!(guard.sink().records().len(), 1);
}

#[test]
fn slow_request_head_times_out_with_a_refusal() {
    let guard = Arc::new(open_guard(443));
    let (mut w, h) = serve(guard.clone(), quick());
    w.write_all(b"CONNECT exam").unwrap(); // then stall
    let started = Instant::now();
    assert_eq!(status_line(&mut w), "HTTP/1.1 400 Bad Request");
    assert!(started.elapsed() < Duration::from_secs(3));
    h.join().unwrap();
    assert_eq!(guard.sink().records().len(), 1);
}

#[test]
fn worker_hanging_up_before_a_request_is_client_gone_and_unaudited() {
    let guard = Arc::new(open_guard(443));
    let (w, h) = serve(guard.clone(), quick());
    drop(w);
    assert_eq!(h.join().unwrap(), ProxyOutcome::ClientGone);
    assert!(guard.sink().records().is_empty());
}

#[test]
fn audit_failure_is_503_and_never_a_tunnel() {
    struct Dead;
    impl AuditSink for Dead {
        fn record(&self, _: &AuditRecord) -> Result<(), String> {
            Err("disk full".into())
        }
    }
    let (port, accepted) = counting_listener();
    let guard = Arc::new(EgressGuard::new(
        EgressPolicy::new().allow("127.0.0.1", port).unwrap(),
        Dead,
        TcpConnector::new(Duration::from_secs(2)).allow_non_public(),
    ));
    let (mut w, h) = serve(guard, quick());
    w.write_all(format!("CONNECT 127.0.0.1:{port} HTTP/1.1\r\n\r\n").as_bytes())
        .unwrap();
    assert_eq!(status_line(&mut w), "HTTP/1.1 503 Service Unavailable");
    assert_eq!(
        h.join().unwrap(),
        ProxyOutcome::Refused {
            status: 503,
            kind: RejectKind::AuditUnavailable
        }
    );
    thread::sleep(Duration::from_millis(50));
    assert_eq!(accepted.load(Ordering::SeqCst), 0);
}

#[test]
fn default_connector_refuses_allowlisted_loopback() {
    let (port, accepted) = counting_listener();
    let guard = Arc::new(EgressGuard::new(
        EgressPolicy::new().allow("127.0.0.1", port).unwrap(),
        MemoryAudit::default(),
        TcpConnector::new(Duration::from_secs(2)),
    ));
    let (mut w, h) = serve(guard, quick());
    w.write_all(format!("CONNECT 127.0.0.1:{port} HTTP/1.1\r\n\r\n").as_bytes())
        .unwrap();
    assert_eq!(status_line(&mut w), "HTTP/1.1 403 Forbidden");
    assert!(matches!(
        h.join().unwrap(),
        ProxyOutcome::Refused {
            kind: RejectKind::NonPublicAddress,
            ..
        }
    ));
    assert_eq!(accepted.load(Ordering::SeqCst), 0);
}

#[test]
fn failed_dial_is_502() {
    // Reserve then free a port so nothing listens on it.
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let guard = Arc::new(open_guard(port));
    let (mut w, h) = serve(guard.clone(), quick());
    w.write_all(format!("CONNECT 127.0.0.1:{port} HTTP/1.1\r\n\r\n").as_bytes())
        .unwrap();
    assert_eq!(status_line(&mut w), "HTTP/1.1 502 Bad Gateway");
    assert!(matches!(
        h.join().unwrap(),
        ProxyOutcome::Refused {
            status: 502,
            kind: RejectKind::DialFailed
        }
    ));
    let rec = guard.sink().records();
    assert_eq!(rec[1].outcome, Outcome::DialFailed);
}

/// Server that connects, sends `n` bytes, then waits for the peer to close.
fn firehose(n: usize) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    thread::spawn(move || {
        if let Ok((mut s, _)) = l.accept() {
            let chunk = vec![7u8; 4096];
            let mut left = n;
            while left > 0 {
                let k = left.min(chunk.len());
                if s.write_all(&chunk[..k]).is_err() {
                    return;
                }
                left -= k;
            }
            let mut sink = [0u8; 64];
            while s.read(&mut sink).map(|n| n > 0).unwrap_or(false) {}
        }
    });
    port
}

#[test]
fn byte_cap_closes_the_tunnel_and_drops_surplus() {
    let port = firehose(100_000);
    let guard = Arc::new(open_guard(port));
    let limits = ProxyLimits {
        max_bytes_per_direction: 1000,
        ..quick()
    };
    let (mut w, h) = serve(guard, limits);
    w.write_all(format!("CONNECT 127.0.0.1:{port} HTTP/1.1\r\n\r\n").as_bytes())
        .unwrap();
    assert_eq!(status_line(&mut w), "HTTP/1.1 200 Connection Established");
    let mut all = Vec::new();
    let _ = w.read_to_end(&mut all);
    let ProxyOutcome::Tunnel(r) = h.join().unwrap() else {
        panic!("expected tunnel");
    };
    assert_eq!(r.end, TunnelEnd::ByteCap);
    assert_eq!(r.to_worker, 1000);
    assert_eq!(all.len(), 1000);
}

#[test]
fn idle_tunnel_is_closed() {
    let (port, _) = counting_listener(); // accepts, never speaks
    let guard = Arc::new(open_guard(port));
    let limits = ProxyLimits {
        idle_timeout: Duration::from_millis(150),
        ..quick()
    };
    let (mut w, h) = serve(guard, limits);
    w.write_all(format!("CONNECT 127.0.0.1:{port} HTTP/1.1\r\n\r\n").as_bytes())
        .unwrap();
    assert_eq!(status_line(&mut w), "HTTP/1.1 200 Connection Established");
    let started = Instant::now();
    let ProxyOutcome::Tunnel(r) = h.join().unwrap() else {
        panic!("expected tunnel");
    };
    assert_eq!(r.end, TunnelEnd::Idle);
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[test]
fn activity_in_one_direction_keeps_the_tunnel_alive_until_the_deadline() {
    let (port, _) = echo();
    let guard = Arc::new(open_guard(port));
    let limits = ProxyLimits {
        idle_timeout: Duration::from_millis(200),
        max_duration: Duration::from_millis(700),
        ..quick()
    };
    let (mut w, h) = serve(guard, limits);
    w.write_all(format!("CONNECT 127.0.0.1:{port} HTTP/1.1\r\n\r\n").as_bytes())
        .unwrap();
    assert_eq!(status_line(&mut w), "HTTP/1.1 200 Connection Established");
    let started = Instant::now();
    let mut b = [0u8; 1];
    // Keep traffic flowing (well inside the idle limit) until the host closes.
    let mut rounds = 0;
    while w.write_all(b"x").is_ok() && w.read_exact(&mut b).is_ok() {
        rounds += 1;
        assert!(started.elapsed() < Duration::from_secs(3), "never closed");
        thread::sleep(Duration::from_millis(80));
    }
    assert!(rounds >= 4, "traffic outlived the idle limit: {rounds}");
    let ProxyOutcome::Tunnel(r) = h.join().unwrap() else {
        panic!("expected tunnel");
    };
    assert_eq!(r.end, TunnelEnd::Deadline);
    assert!(started.elapsed() >= Duration::from_millis(600));
}

#[test]
fn zero_limits_do_nothing() {
    let guard = Arc::new(open_guard(443));
    for bad in [
        ProxyLimits {
            max_request_bytes: 0,
            ..quick()
        },
        ProxyLimits {
            request_timeout: Duration::ZERO,
            ..quick()
        },
        ProxyLimits {
            idle_timeout: Duration::ZERO,
            ..quick()
        },
        ProxyLimits {
            max_duration: Duration::ZERO,
            ..quick()
        },
        ProxyLimits {
            max_bytes_per_direction: 0,
            ..quick()
        },
    ] {
        let (w, h) = serve(guard.clone(), bad);
        assert_eq!(h.join().unwrap(), ProxyOutcome::InvalidLimits);
        drop(w);
    }
    assert!(guard.sink().records().is_empty());
}

#[test]
fn works_over_loopback_tcp_worker_channel() {
    let (port, _) = echo();
    let guard = Arc::new(open_guard(port));
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let front = l.local_addr().unwrap().port();
    let g = guard.clone();
    let h = thread::spawn(move || {
        let (s, _) = l.accept().unwrap();
        serve_connection(&*g, "tcp", s, &quick())
    });
    let mut w = TcpStream::connect(("127.0.0.1", front)).unwrap();
    w.write_all(format!("CONNECT 127.0.0.1:{port} HTTP/1.0\r\n\r\nping").as_bytes())
        .unwrap();
    let mut buf = vec![0u8; 64];
    let mut got = Vec::new();
    while !got.ends_with(b"ping") {
        let n = w.read(&mut buf).unwrap();
        assert!(n > 0);
        got.extend_from_slice(&buf[..n]);
    }
    assert!(String::from_utf8_lossy(&got).starts_with("HTTP/1.1 200 "));
    w.shutdown(std::net::Shutdown::Write).unwrap();
    assert!(matches!(h.join().unwrap(), ProxyOutcome::Tunnel(_)));
}

#[test]
fn stalled_reader_cannot_stretch_the_tunnel_past_idle() {
    // Destination sends a lot; the worker never reads, so the relay's write
    // to the worker blocks and must end by idle timeout, not hang.
    let port = firehose(64 * 1024 * 1024);
    let guard = Arc::new(open_guard(port));
    let limits = ProxyLimits {
        idle_timeout: Duration::from_millis(200),
        ..quick()
    };
    let (mut w, h) = serve(guard, limits);
    w.write_all(format!("CONNECT 127.0.0.1:{port} HTTP/1.1\r\n\r\n").as_bytes())
        .unwrap();
    assert_eq!(status_line(&mut w), "HTTP/1.1 200 Connection Established");
    let started = Instant::now();
    let ProxyOutcome::Tunnel(r) = h.join().unwrap() else {
        panic!("expected tunnel");
    };
    assert_eq!(r.end, TunnelEnd::Idle);
    assert!(started.elapsed() < Duration::from_secs(5));
    // Partly written chunks are counted too.
    let mut delivered = Vec::new();
    w.read_to_end(&mut delivered).unwrap();
    assert_eq!(r.to_worker, delivered.len() as u64);
}

#[test]
fn refused_request_text_never_reaches_the_audit_record() {
    for req in [
        "GET http://u:hunter2@example.com/?t=hunter2 HTTP/1.1",
        "CONNECT u:hunter2@example.com:443 HTTP/1.1",
        "CONNECT hunter2@example.com:443 HTTP/1.1",
        "CONNECT example.com/?token=hunter2:443 HTTP/1.1",
        "CONNECT example.com?token=hunter2:443 HTTP/1.1",
        "CONNECT [a/token=hunter2]:443 HTTP/1.1",
        &format!("CONNECT hunter2{}:443 HTTP/1.1", ".a".repeat(130)),
        &format!("CONNECT hunter2{}:443 HTTP/1.1", "a".repeat(60)),
    ] {
        let guard = Arc::new(open_guard(443));
        let (mut w, h) = serve(guard.clone(), quick());
        w.write_all(format!("{req}\r\n\r\n").as_bytes()).unwrap();
        assert_eq!(status_line(&mut w), "HTTP/1.1 400 Bad Request", "{req}");
        h.join().unwrap();
        let rec = guard.sink().records();
        assert_eq!(rec.len(), 1, "{req}");
        assert!(!format!("{rec:?}").contains("hunter2"), "{rec:?}");
    }
}

#[test]
fn blocked_write_cannot_outlive_the_deadline() {
    let port = firehose(64 * 1024 * 1024);
    let guard = Arc::new(open_guard(port));
    let limits = ProxyLimits {
        idle_timeout: Duration::from_secs(20),
        max_duration: Duration::from_millis(500),
        ..quick()
    };
    let (mut w, h) = serve(guard, limits);
    let started = Instant::now();
    w.write_all(format!("CONNECT 127.0.0.1:{port} HTTP/1.1\r\n\r\n").as_bytes())
        .unwrap();
    assert_eq!(status_line(&mut w), "HTTP/1.1 200 Connection Established");
    let ProxyOutcome::Tunnel(r) = h.join().unwrap() else {
        panic!("expected tunnel");
    };
    assert_eq!(r.end, TunnelEnd::Deadline);
    assert!(started.elapsed() < Duration::from_secs(5));
    drop(w);
}

// macOS refuses `set_read_timeout` once a socket is shut down both ways, even
// with bytes still queued. The next two tests cover each direction of that.

#[test]
fn response_is_delivered_whole_after_both_sides_finish() {
    const LEN: usize = 100_000;
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    thread::spawn(move || {
        let (mut s, _) = l.accept().unwrap();
        // Answer only after the worker's half-close arrives, then close.
        let mut request = Vec::new();
        s.read_to_end(&mut request).unwrap();
        s.write_all(&vec![7u8; LEN]).unwrap();
    });
    let guard = Arc::new(open_guard(port));
    let limits = ProxyLimits {
        idle_timeout: Duration::from_secs(5),
        ..quick()
    };
    let (mut w, h) = serve(guard, limits);
    w.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    w.write_all(format!("CONNECT 127.0.0.1:{port} HTTP/1.1\r\n\r\n").as_bytes())
        .unwrap();
    assert_eq!(status_line(&mut w), "HTTP/1.1 200 Connection Established");
    w.shutdown(std::net::Shutdown::Write).unwrap();
    let mut got = 0;
    let mut buf = [0u8; 4096];
    loop {
        thread::sleep(Duration::from_millis(5)); // a slow reader
        match w.read(&mut buf).unwrap() {
            0 => break,
            n => got += n,
        }
    }
    let ProxyOutcome::Tunnel(r) = h.join().unwrap() else {
        panic!("expected tunnel");
    };
    assert_eq!((got, r.to_worker), (LEN, LEN as u64));
    assert_eq!(r.end, TunnelEnd::Closed);
}

#[test]
fn final_request_bytes_survive_the_worker_closing() {
    const LEN: usize = 100_000;
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let destination = thread::spawn(move || {
        let (mut s, _) = l.accept().unwrap();
        let mut request = Vec::new();
        s.read_to_end(&mut request).unwrap();
        request.len()
    });
    let guard = Arc::new(open_guard(port));
    let (mut w, h) = serve(guard, quick());
    w.write_all(format!("CONNECT 127.0.0.1:{port} HTTP/1.1\r\n\r\n").as_bytes())
        .unwrap();
    assert_eq!(status_line(&mut w), "HTTP/1.1 200 Connection Established");
    w.write_all(&vec![7u8; LEN]).unwrap();
    drop(w);
    let ProxyOutcome::Tunnel(r) = h.join().unwrap() else {
        panic!("expected tunnel");
    };
    assert_eq!(r.to_destination, LEN as u64);
    assert_eq!(destination.join().unwrap(), LEN);
}

#[test]
fn idle_limit_counts_from_the_last_byte_in_either_direction() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    thread::spawn(move || {
        let (mut s, _) = l.accept().unwrap();
        let mut request = Vec::new();
        s.read_to_end(&mut request).unwrap();
        thread::sleep(Duration::from_secs(10)); // stay open and silent
    });
    let guard = Arc::new(open_guard(port));
    let limits = ProxyLimits {
        idle_timeout: Duration::from_secs(2),
        ..quick()
    };
    let (mut w, h) = serve(guard, limits);
    w.write_all(format!("CONNECT 127.0.0.1:{port} HTTP/1.1\r\n\r\n").as_bytes())
        .unwrap();
    assert_eq!(status_line(&mut w), "HTTP/1.1 200 Connection Established");
    // One late byte, then only the destination -> worker pump is left waiting.
    thread::sleep(Duration::from_millis(1200));
    let last_byte = Instant::now();
    w.write_all(b"x").unwrap();
    w.shutdown(std::net::Shutdown::Write).unwrap();
    let ProxyOutcome::Tunnel(r) = h.join().unwrap() else {
        panic!("expected tunnel");
    };
    let waited = last_byte.elapsed();
    assert_eq!(r.end, TunnelEnd::Idle);
    assert!(waited >= Duration::from_millis(1900), "{waited:?}");
    assert!(waited < Duration::from_millis(2500), "{waited:?}");
}

#[test]
fn truncated_head_is_refused_and_audited() {
    for half_close in [true, false] {
        let guard = Arc::new(open_guard(443));
        let (mut w, host_end) = UnixStream::pair().unwrap();
        w.write_all(b"GET http://example.com/ HTTP/1.1\r\n")
            .unwrap();
        // Hang up before the relay runs, either the sending side only or both.
        let w = if half_close {
            w.shutdown(std::net::Shutdown::Write).unwrap();
            Some(w)
        } else {
            drop(w);
            None
        };
        let out = serve_connection(&*guard, "w1", host_end, &quick());
        assert_eq!(
            out,
            ProxyOutcome::Refused {
                status: 400,
                kind: RejectKind::Malformed
            }
        );
        if let Some(mut w) = w {
            assert_eq!(status_line(&mut w), "HTTP/1.1 400 Bad Request");
        }
        assert_eq!(guard.sink().records().len(), 1);
    }
}

#[test]
fn blocked_write_is_not_idle_while_the_other_direction_moves() {
    let port = firehose(64 * 1024 * 1024);
    let guard = Arc::new(open_guard(port));
    let limits = ProxyLimits {
        idle_timeout: Duration::from_millis(300),
        max_duration: Duration::from_millis(1200),
        ..quick()
    };
    let (mut w, h) = serve(guard, limits);
    w.write_all(format!("CONNECT 127.0.0.1:{port} HTTP/1.1\r\n\r\n").as_bytes())
        .unwrap();
    assert_eq!(status_line(&mut w), "HTTP/1.1 200 Connection Established");
    // Never read, but keep sending.
    while !h.is_finished() && w.write_all(b"x").is_ok() {
        thread::sleep(Duration::from_millis(50));
    }
    let ProxyOutcome::Tunnel(r) = h.join().unwrap() else {
        panic!("expected tunnel");
    };
    assert_eq!(r.end, TunnelEnd::Deadline);
}
