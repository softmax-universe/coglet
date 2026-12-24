//! Socket pairs exercise only the connector core. These test peers are NOT
//! native signing/bearer authentication or production daemon attachment proofs.
use super::*;
use serde_json::{Value, json};
use std::sync::{
    Mutex,
    atomic::{AtomicU64, Ordering},
};

pub(crate) const S: &str =
    "surface:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
pub(crate) const C: &str =
    "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
pub(crate) const READ: &str = "44444444444444444444444444444444";
const WAIT: Duration = Duration::from_secs(4);

pub(crate) struct Fixture {
    dir: tempfile::TempDir,
    pub(crate) service: Arc<Mutex<crate::RuntimeService>>,
    clock: Arc<AtomicU64>,
    pub(crate) gate: Arc<OutputGate>,
}
impl Fixture {
    fn new() -> Self {
        Self::with_mcp(false)
    }
    pub(crate) fn with_mcp(mcp: bool) -> Self {
        Self::open(mcp, mcp, |_| {})
    }
    pub(crate) fn without_mcp_catalog() -> Self {
        Self::open(false, true, |_| {})
    }
    pub(crate) fn with_mcp_setup(adjust: impl FnOnce(&mut Value)) -> Self {
        Self::open(true, true, adjust)
    }
    fn open(mcp: bool, surface02: bool, adjust: impl FnOnce(&mut Value)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let cases: Value =
            serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
        let mut setup = cases
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "no-effects")
            .unwrap()["steps"][0]["send"]
            .clone();
        setup["manifest"]["id"] = json!(C);
        setup["supervisor_reads"] = json!([{"surface":S,"coglet":C,"operation":"expression.state","args":{},"correlation_id":READ,"timeout_us":1_000_000}]);
        if surface02 {
            setup["contract_profile"] = json!("surface-0.2");
        }
        adjust(&mut setup);
        let mut service = if mcp {
            setup["supervisor_reads"][0]["operation"] = json!("mcp.accounts");
            let raw = include_bytes!("../../../spec/catalogs/mcp.catalog.v1.json");
            let pin = include_str!("../../../spec/catalogs/mcp.catalog.v1.sha256");
            let catalog = crate::TrustedExtensionCatalog::from_pinned_bytes_with_profile(
                raw,
                pin.trim(),
                crate::ContractProfile::Surface02,
            )
            .unwrap();
            crate::RuntimeService::open_with_catalog(
                &dir.path().join("runtime.wal"),
                &setup,
                8,
                catalog,
            )
            .unwrap()
        } else {
            crate::RuntimeService::open(&dir.path().join("runtime.wal"), &setup, 8).unwrap()
        };
        let clock = Arc::new(AtomicU64::new(100));
        let sample = clock.clone();
        service.test_set_clock_sample(Arc::new(move || {
            Ok(("outbound-test-boot".into(), sample.load(Ordering::SeqCst)))
        }));
        let gate = OutputGate::new_closed();
        Self {
            dir,
            service: Arc::new(Mutex::new(service)),
            clock,
            gate,
        }
    }
    fn driver(
        &self,
        stream: UnixStream,
        uid: u32,
    ) -> Result<(OutboundAdapterSession, AdapterSessionStop)> {
        OutboundAdapterSession::from_authenticated_stream(
            stream,
            SurfaceBinding::new(S.into(), vec![C.into()]).unwrap(),
            self.service.clone(),
            uid,
            self.gate.clone(),
        )
    }
    fn start(&self, lifetime: Duration) -> Running {
        let (peer, stream) = UnixStream::pair().unwrap();
        peer.set_read_timeout(Some(WAIT)).unwrap();
        peer.set_write_timeout(Some(WAIT)).unwrap();
        let (driver, stop) = self.driver(stream, uid()).unwrap();
        Running {
            peer,
            stop: Some(stop),
            worker: Some(std::thread::spawn(move || driver.run_for(lifetime))),
        }
    }
    pub(crate) fn state(&self) -> Value {
        let _guard = self.service.lock().unwrap();
        let copy = self.dir.path().join("snapshot.wal");
        fs::copy(self.dir.path().join("runtime.wal"), &copy).unwrap();
        crate::DurableStore::open(&copy)
            .unwrap()
            .state()
            .unwrap()
            .clone()
    }
    fn disconnected(&self) {
        let sink = self.service.lock().unwrap().phase_sink().unwrap();
        let snap = sink.snapshot();
        assert_eq!(snap.entries[snap.count - 1].phase, Phase::DisconnectReturn);
    }
}
fn uid() -> u32 {
    // SAFETY: geteuid has no preconditions.
    unsafe { libc::geteuid() }
}
struct Running {
    peer: UnixStream,
    stop: Option<AdapterSessionStop>,
    worker: Option<std::thread::JoinHandle<Result<()>>>,
}
impl Running {
    fn send(&mut self, kind: &str, body: Value) {
        let raw = crate::cbor(&json!({"type":kind,"body":body})).unwrap();
        self.peer
            .write_all(&(raw.len() as u32).to_be_bytes())
            .unwrap();
        self.peer.write_all(&raw).unwrap();
    }
    fn recv(&mut self) -> Value {
        let mut header = [0; 4];
        self.peer.read_exact(&mut header).unwrap();
        let n = u32::from_be_bytes(header) as usize;
        assert!(n > 0 && n <= SURFACE_MAX_FRAME);
        let mut raw = vec![0; n];
        self.peer.read_exact(&mut raw).unwrap();
        coglet_types::decode("surface-message", &raw)
            .unwrap()
            .deserialized()
            .unwrap()
    }
    fn hello(&mut self) {
        self.send("hello", json!({"surface":S,"offer":{"versions":["0.1"]},"clock":1000,"correlation_id":"1".repeat(32)}));
        assert_eq!(self.recv()["type"], "hello_reply");
    }
    fn caps(&mut self) {
        self.send("capabilities", json!({"revision":1,"clock":1000,"entries":[{"name":"expression.control","events":[],"reads":["expression.state"],"actions":[],"exclusive":["display.face"],"schemas":{"expression.state":"https://coglet.dev/spec/messages/expression.schema.json#/$defs/expression-state"}}],"correlation_id":"2".repeat(32)}));
    }
    fn grants(&mut self, epoch: u64, entries: Value) {
        self.send(
            "grants",
            json!({"epoch":epoch,"entries":entries,"correlation_id":"3".repeat(32)}),
        );
    }
    fn grant_read(&mut self) {
        self.grants(1, json!([{"coglet":C,"operations":["expression.state"],"resources":["display.face"],"expires":2_000_000}]));
    }
    fn finish(&mut self) -> Result<()> {
        let result = self.worker.take().unwrap().join().unwrap();
        // The driver already returned. On Darwin a shutdown AF_UNIX socket
        // with a retained duplicate neither rejects every peer write nor
        // guarantees EOF after unread data. Release the supervisor's final
        // descriptor before observing peer EOF or joining a traffic sender.
        self.stop.take();
        result
    }
    fn eof(&mut self) {
        self.peer.shutdown(std::net::Shutdown::Write).unwrap();
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        self.stop.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[test]
fn outbound_hello_read_grant_reply_is_durable_then_eof_disconnects() {
    let f = Fixture::new();
    f.gate.enable().unwrap(); // Explicit test-only supervisor lease decision.
    let mut r = f.start(WAIT);
    r.hello();
    r.caps();
    r.grant_read();
    let read = r.recv();
    assert_eq!(read["type"], "read");
    assert_eq!(read["body"]["grant_epoch"], 1);
    assert_eq!(read["body"]["capability"], "expression.state");
    assert_eq!(read["body"]["correlation_id"], READ);
    assert_eq!(f.state()["supervisor_reads"][READ]["attempted"], true);
    let value = json!({"expression":"happy","intensity":500,"remaining_ms":0});
    r.send(
        "read_reply",
        json!({"correlation_id":READ,"ok":true,"snapshot":1000,"value":value}),
    );
    r.eof();
    r.finish().unwrap();
    f.disconnected();
    assert_eq!(
        f.state()["supervisor_reads"][READ]["response"]["value"],
        value
    );
}

// This peer is a closed synthetic MCP adapter, not the native helper or a live
// account. It exercises the actual product pin/0.2 negotiation and durable read.
#[test]
fn outbound_mcp02_product_pin_accounts_read_and_closed_result() {
    for malformed in [false, true] {
        let f = Fixture::with_mcp(true);
        f.gate.enable().unwrap();
        let mut r = f.start(WAIT);
        r.send("hello", json!({"surface":S,"offer":{"versions":["0.1","0.2"]},"clock":1000,"correlation_id":"1".repeat(32)}));
        let hello = r.recv();
        assert_eq!(hello["body"]["selection"]["version"], "0.2");
        r.send("capabilities", json!({"revision":1,"clock":1000,"entries":[{"name":"mcp.bridge","events":[],"reads":["mcp.accounts"],"actions":[],"exclusive":[],"schemas":{"mcp.accounts":"https://softmax.com/schemas/mcp/v1#mcp-accounts-result"}}],"correlation_id":"2".repeat(32)}));
        r.grants(
            1,
            json!([{"coglet":C,"operations":["mcp.accounts"],"resources":[],"expires":2_000_000}]),
        );
        let read = r.recv();
        assert_eq!(read["type"], "read");
        assert_eq!(read["body"]["capability"], "mcp.accounts");
        assert_eq!(read["body"]["grant_epoch"], 1);
        assert_eq!(f.state()["supervisor_reads"][READ]["attempted"], true);
        let value = if malformed {
            json!({"servers":[],"unreviewed":"denied"})
        } else {
            json!({"servers":[]})
        };
        r.send(
            "read_reply",
            json!({"correlation_id":READ,"ok":true,"snapshot":1000,"value":value}),
        );
        r.eof();
        let result = r.finish();
        let state = f.state();
        if malformed {
            assert!(result.is_err());
            assert!(state["supervisor_reads"][READ]["response"].is_null());
        } else {
            result.unwrap();
            assert_eq!(state["supervisor_reads"][READ]["response"]["value"], value);
        }
        f.disconnected();
    }
}

#[test]
fn outbound_wrong_uid_refuses_before_service_or_protocol_access() {
    let f = Fixture::new();
    let (mut peer, stream) = UnixStream::pair().unwrap();
    peer.set_read_timeout(Some(WAIT)).unwrap();
    let mut inspect = stream.try_clone().unwrap();
    inspect.set_read_timeout(Some(WAIT)).unwrap();
    peer.write_all(&[0, 0, 0, 7]).unwrap();
    // Holding this lock proves UID refusal does not touch the service.
    let _locked = f.service.lock().unwrap();
    assert!(
        matches!(f.driver(stream, uid().wrapping_add(1)), Err(e) if e == "unauthenticated peer UID")
    );
    let mut untouched = [0; 4];
    inspect.read_exact(&mut untouched).unwrap();
    assert_eq!(
        untouched,
        [0, 0, 0, 7],
        "UID refusal consumed protocol bytes"
    );
    drop(inspect);
    assert_eq!(peer.read(&mut [0]).unwrap(), 0);
}

#[test]
fn outbound_cancel_interrupts_partial_frame_and_disconnects() {
    let f = Fixture::new();
    f.gate.enable().unwrap();
    // The cancellation bound is shorter than the pump's three-second frame
    // timeout and the session lifetime, so neither can satisfy this test.
    let cancellation_bound = Duration::from_secs(2);
    let mut r = f.start(WAIT);
    r.hello();
    r.peer.write_all(&[0, 0]).unwrap();
    let cancelled_at = Instant::now();
    r.stop.as_ref().unwrap().cancel().unwrap();
    // run_for permits EOF or an I/O error on cancellation. On Darwin shutdown
    // can race set_read_timeout and yield EINVAL instead of EOF mid-frame.
    // Joining still propagates worker panics; assert the observable contract,
    // not a platform/scheduling-dependent error string.
    let _ = r.finish();
    assert!(
        cancelled_at.elapsed() < cancellation_bound,
        "cancellation did not interrupt I/O"
    );
    f.disconnected();
    assert_eq!(r.peer.read(&mut [0]).unwrap(), 0);
}

#[test]
fn outbound_dropping_stop_cancels_idle_session() {
    let f = Fixture::new();
    f.gate.enable().unwrap();
    let mut r = f.start(WAIT);
    r.hello();
    drop(r.stop.take());
    // Dropping the cancellation handle closes the duplicate socket while the
    // pump may be setting its read deadline. On Darwin this race can surface
    // EINVAL rather than EOF; cancellation still guarantees that the worker
    // joins and the durable disconnect is recorded.
    let _ = r.finish();
    f.disconnected();
    assert_eq!(r.peer.read(&mut [0]).unwrap(), 0);
}

#[test]
fn outbound_closed_or_revoked_gate_exposes_no_hello_bytes() {
    for revoke in [false, true] {
        let f = Fixture::new();
        if revoke {
            f.gate.enable().unwrap();
            f.gate.revoke().unwrap();
        }
        let mut r = f.start(WAIT);
        r.send("hello", json!({"surface":S,"offer":{"versions":["0.1"]},"clock":1000,"correlation_id":"1".repeat(32)}));
        assert_eq!(r.finish(), Err("unavailable: output lease closed".into()));
        assert_eq!(r.peer.read(&mut [0]).unwrap(), 0);
        f.disconnected();
    }
}

#[test]
fn outbound_malformed_or_truncated_frame_disconnects() {
    for bytes in [vec![0, 0, 0, 0], vec![0, 0, 0, 4, 1]] {
        let f = Fixture::new();
        f.gate.enable().unwrap();
        let mut r = f.start(WAIT);
        r.hello();
        r.peer.write_all(&bytes).unwrap();
        r.eof();
        assert!(r.finish().is_err());
        f.disconnected();
        assert_eq!(r.peer.read(&mut [0]).unwrap(), 0);
    }
}

#[test]
fn outbound_lifetime_expires_without_peer_eof_and_disconnects() {
    let f = Fixture::new();
    let started = Instant::now();
    let mut r = f.start(Duration::from_millis(100));
    assert!(r.finish().is_err());
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "total lifetime was not enforced"
    );
    f.disconnected();
    assert_eq!(r.peer.read(&mut [0]).unwrap(), 0);
}

#[test]
fn outbound_revoking_live_gate_prevents_subsequent_read_publication() {
    let f = Fixture::new();
    f.gate.enable().unwrap();
    let mut r = f.start(WAIT);
    r.hello();
    f.gate.revoke().unwrap();
    r.caps();
    r.grant_read();
    assert_eq!(r.finish(), Err("unavailable: output lease closed".into()));
    assert_eq!(r.peer.read(&mut [0]).unwrap(), 0);
    f.disconnected();
    assert!(f.state()["supervisor_reads"][READ]["response"].is_null());
}

#[test]
fn outbound_expired_grant_does_not_publish_supervisor_read() {
    let f = Fixture::new();
    f.gate.enable().unwrap();
    let mut r = f.start(WAIT);
    r.hello();
    r.caps();
    // Well-formed snapshot, but already expired at the mapped surface clock.
    r.grants(1, json!([{"coglet":C,"operations":["expression.state"],"resources":["display.face"],"expires":999}]));
    r.eof();
    assert_eq!(r.finish(), Err("fatal surface message".into()));
    let mut bytes = Vec::new();
    r.peer.read_to_end(&mut bytes).unwrap();
    assert!(bytes.is_empty());
    assert_eq!(f.state()["supervisor_reads"][READ]["attempted"], false);
    f.disconnected();
}

#[test]
fn outbound_pending_read_expiry_or_grant_revocation_discards_late_reply() {
    for expire in [true, false] {
        let f = Fixture::new();
        f.gate.enable().unwrap();
        let mut r = f.start(WAIT);
        r.hello();
        r.caps();
        r.grant_read();
        assert_eq!(r.recv()["type"], "read");
        if expire {
            // Exact original read deadline, without waiting or renewing it.
            f.clock.store(1_000_100, Ordering::SeqCst);
        } else {
            r.grants(2, json!([]));
        }
        r.send("read_reply", json!({"correlation_id":READ,"ok":true,"snapshot":1000,"value":{"expression":"happy","intensity":500,"remaining_ms":0}}));
        r.eof();
        r.finish().unwrap();
        let state = f.state();
        assert_eq!(state["supervisor_reads"][READ]["attempted"], true);
        assert!(state["supervisor_reads"][READ]["response"].is_null());
        f.disconnected();
    }
}

#[test]
fn outbound_zero_lifetime_refuses_and_closes_socket() {
    let f = Fixture::new();
    let (mut peer, stream) = UnixStream::pair().unwrap();
    let (driver, _stop) = f.driver(stream, uid()).unwrap();
    assert_eq!(
        driver.run_for(Duration::ZERO),
        Err("adapter session lifetime must be positive".into())
    );
    assert_eq!(peer.read(&mut [0]).unwrap(), 0);
}

#[test]
fn outbound_deadline_does_not_wait_for_stderr_lock() {
    let f = Fixture::new();
    let (mut peer, stream) = UnixStream::pair().unwrap();
    let (driver, _stop) = f.driver(stream, uid()).unwrap();
    let stderr = std::io::stderr();
    let held = stderr.lock();
    let (tx, rx) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        tx.send(driver.run_for(Duration::from_millis(100))).unwrap();
    });
    let result = rx.recv_timeout(Duration::from_secs(1));
    drop(held); // Always release before joining, even if the regression returns.
    worker.join().unwrap();
    assert!(result.unwrap().is_err());
    assert_eq!(peer.read(&mut [0]).unwrap(), 0);
    f.disconnected();
}

#[test]
fn outbound_pending_read_expiry_does_not_wait_for_stderr() {
    let f = Fixture::new();
    f.gate.enable().unwrap();
    let mut r = f.start(WAIT);
    r.hello();
    r.caps();
    r.grant_read();
    assert_eq!(r.recv()["type"], "read");
    let stderr = std::io::stderr();
    let held = stderr.lock();
    f.clock.store(1_000_100, Ordering::SeqCst);
    r.send(
        "health",
        json!({"state":"ready","pending":0,"clock":1_001_000,"correlation_id":"6".repeat(32)}),
    );
    let (tx, rx) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let reply = loop {
            let reply = r.recv();
            assert_eq!(reply["type"], "health");
            if reply["body"]["correlation_id"] == "6".repeat(32) {
                break reply;
            }
        };
        r.eof();
        let result = r.finish();
        tx.send((reply, result)).unwrap();
    });
    let completed = rx.recv_timeout(Duration::from_secs(1));
    drop(held);
    worker.join().unwrap();
    let (reply, result) = completed.unwrap();
    assert_eq!(reply["type"], "health");
    result.unwrap();
    assert!(f.state()["supervisor_reads"][READ]["response"].is_null());
    f.disconnected();
}

#[test]
fn outbound_continuous_valid_health_cannot_extend_total_lifetime() {
    let f = Fixture::new();
    f.gate.enable().unwrap();
    let started = Instant::now();
    let mut r = f.start(Duration::from_millis(300));
    r.hello();
    r.send(
        "health",
        json!({"state":"ready","pending":0,"clock":1000,"correlation_id":"6".repeat(32)}),
    );
    let health = r.recv();
    assert_eq!(health["type"], "health");
    assert_eq!(health["body"]["correlation_id"], "6".repeat(32));
    let mut sender = r.peer.try_clone().unwrap();
    let traffic = std::thread::spawn(move || {
        let raw = crate::cbor(&json!({"type":"health","body":{"state":"ready","pending":0,"clock":1000,"correlation_id":"5".repeat(32)}})).unwrap();
        coglet_types::decode("surface-message", &raw).unwrap();
        let frame = [&(raw.len() as u32).to_be_bytes()[..], &raw].concat();
        while sender.write_all(&frame).is_ok() {
            std::thread::sleep(Duration::from_millis(10));
        }
    });
    let error = r.finish().unwrap_err();
    assert!(
        error.contains("deadline") || error == "frame timeout",
        "{error}"
    );
    traffic.join().unwrap();
    assert!(
        started.elapsed() >= Duration::from_millis(250),
        "traffic rejected before lifetime"
    );
    assert!(started.elapsed() < Duration::from_secs(1));
    f.disconnected();
}

#[test]
fn outbound_fragmented_frame_retains_three_second_whole_frame_deadline() {
    let f = Fixture::new();
    f.gate.enable().unwrap();
    let started = Instant::now();
    let mut r = f.start(Duration::from_secs(10));
    r.peer.write_all(&[0]).unwrap();
    let mut sender = r.peer.try_clone().unwrap();
    let traffic = std::thread::spawn(move || {
        // A new byte does not reset the original whole-frame deadline.
        for byte in [0, 1, 0, 0xa0] {
            std::thread::sleep(Duration::from_millis(800));
            if sender.write_all(&[byte]).is_err() {
                break;
            }
        }
    });
    assert_eq!(r.finish(), Err("adapter session deadline expired".into()));
    traffic.join().unwrap();
    assert!(started.elapsed() < Duration::from_secs(5));
    f.disconnected();
}

#[test]
fn outbound_expiry_after_slow_service_clock_cannot_publish_hello() {
    let f = Fixture::new();
    f.gate.enable().unwrap();
    let mut r = f.start(Duration::from_millis(300));
    // Arrange a finite service delay after driver creation, before receiving
    // hello. Regardless of which clock sample runs first, it returns expired.
    f.service
        .lock()
        .unwrap()
        .test_set_clock_sample(Arc::new(|| {
            std::thread::sleep(Duration::from_millis(400));
            Ok(("outbound-test-boot".into(), 100))
        }));
    r.send("hello", json!({"surface":S,"offer":{"versions":["0.1"]},"clock":1000,"correlation_id":"1".repeat(32)}));
    assert!(r.finish().is_err());
    let mut bytes = Vec::new();
    // Closing the final driver descriptor with an unread hello can reset the
    // peer. read_to_end preserves any reply bytes read before that reset.
    if let Err(error) = r.peer.read_to_end(&mut bytes) {
        assert_eq!(error.kind(), std::io::ErrorKind::ConnectionReset, "{error}");
    }
    assert!(bytes.is_empty(), "expired service work published hello");
    f.disconnected();
}

#[test]
fn outbound_delayed_pump_with_queued_hello_cannot_publish_after_expiry() {
    let f = Fixture::new();
    f.gate.enable().unwrap();
    let (mut peer, mut stream) = UnixStream::pair().unwrap();
    let hello = crate::cbor(&json!({"type":"hello","body":{"surface":S,"offer":{"versions":["0.1"]},"clock":1000,"correlation_id":"1".repeat(32)}})).unwrap();
    peer.write_all(&(hello.len() as u32).to_be_bytes()).unwrap();
    peer.write_all(&hello).unwrap();
    let mut session = SurfaceSession::with_service(
        SurfaceBinding::new(S.into(), vec![C.into()]).unwrap(),
        f.service.clone(),
    )
    .unwrap();
    let delayed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let witness = delayed.clone();
    // A loaded hosted runner can take longer than a tiny lifetime just to read
    // the hello, which expires the session before the pump runs. Use a margin
    // that is generous for that, and make the hook sleep past the deadline.
    let lifetime = Instant::now() + Duration::from_millis(1500);
    session.test_set_pump_hook(Box::new(move |session, _| {
        if session.front().is_some() {
            witness.store(true, Ordering::SeqCst);
            std::thread::sleep(
                lifetime.saturating_duration_since(Instant::now()) + Duration::from_millis(100),
            );
        }
    }));
    std::thread::sleep(Duration::from_millis(1600)); // forced reproduction
    let result = serve_session_until(
        &mut stream,
        &mut session,
        Instant::now(),
        Some(Publication::Managed(&f.gate)),
        Some(lifetime),
        &mut |_, _| {},
    );
    assert!(result.is_err());
    assert!(
        delayed.load(Ordering::SeqCst),
        "never stalled with queued response"
    );
    assert!(
        session.front().is_some(),
        "expired pump drained queued response"
    );
    peer.set_nonblocking(true).unwrap();
    assert_eq!(
        peer.read(&mut [0]).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    session.disconnect();
}

#[test]
fn outbound_expired_flush_retains_queued_response_without_publication() {
    let f = Fixture::new();
    f.gate.enable().unwrap();
    let (mut peer, mut stream) = UnixStream::pair().unwrap();
    let mut session = SurfaceSession::with_service(
        SurfaceBinding::new(S.into(), vec![C.into()]).unwrap(),
        f.service.clone(),
    )
    .unwrap();
    let hello = crate::cbor(&json!({"type":"hello","body":{"surface":S,"offer":{"versions":["0.1"]},"clock":1000,"correlation_id":"1".repeat(32)}})).unwrap();
    assert_eq!(session.send(&hello, 100), 0);
    assert!(
        session.front().is_some(),
        "positive queued response before expiry"
    );
    let expired = Instant::now();
    assert_eq!(
        flush_until(
            &mut stream,
            &mut session,
            Some(Publication::Managed(&f.gate)),
            Some(expired)
        ),
        Err("adapter session deadline expired".into())
    );
    assert!(
        session.front().is_some(),
        "expired flush drained pending response"
    );
    peer.set_nonblocking(true).unwrap();
    assert_eq!(
        peer.read(&mut [0]).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    // Positive control: identical response and gate publish before the deadline.
    flush_until(
        &mut stream,
        &mut session,
        Some(Publication::Managed(&f.gate)),
        Some(Instant::now() + WAIT),
    )
    .unwrap();
    assert!(session.front().is_none());
    assert!(peer.read(&mut [0]).unwrap() > 0);
    session.disconnect();
}

#[test]
fn outbound_drop_before_run_closes_socket_without_creating_session() {
    let f = Fixture::new();
    let (mut peer, stream) = UnixStream::pair().unwrap();
    let (driver, _stop) = f.driver(stream, uid()).unwrap();
    drop(driver);
    assert_eq!(peer.read(&mut [0]).unwrap(), 0);
}
