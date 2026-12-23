//! Causal WAL/healthy-peer overlap, not a throughput or physical-device claim.
use super::*;
use crate::{SurfaceBinding, SurfaceSession};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc,
};
use std::time::Duration;

const SURFACE: &str = "surface:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const RETIRING: &str = "surface:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const WAIT: Duration = Duration::from_secs(10);
const BOOT: u64 = 40_000_000;

fn frame(kind: &str, body: Value) -> Vec<u8> {
    crate::cbor(&json!({"type":kind,"body":body})).unwrap()
}

fn exchange(peer: &mut UnixStream, clock: u64, id: &str) {
    let raw = frame(
        "health",
        json!({"state":"stopped","clock":clock,
        "pending":0,"correlation_id":id}),
    );
    peer.write_all(&(raw.len() as u32).to_be_bytes()).unwrap();
    peer.write_all(&raw).unwrap();
    // Periodic unsolicited health is not proof this particular input was accepted.
    loop {
        let mut header = [0; 4];
        peer.read_exact(&mut header).unwrap();
        let n = u32::from_be_bytes(header) as usize;
        assert!(n > 0 && n <= crate::surface::SURFACE_MAX_FRAME);
        let mut raw = vec![0; n];
        peer.read_exact(&mut raw).unwrap();
        let reply: Value = coglet_types::decode("surface-message", &raw)
            .unwrap()
            .deserialized()
            .unwrap();
        if reply["body"]["correlation_id"] == id {
            assert_eq!(reply["type"], "health");
            assert_eq!(reply["body"]["clock"], clock);
            break;
        }
    }
}

struct RecoveryEngine {
    inner: MockEngine,
    service: Arc<Mutex<RuntimeService>>,
    reached: mpsc::Sender<()>,
    release: Option<mpsc::Receiver<()>>,
    sync: bool,
}
impl Engine for RecoveryEngine {
    fn execute(&mut self, inputs: &Value, host: &mut StepHost) -> Result<EngineReport> {
        let result = self.inner.execute(inputs, host)?;
        // Arm only AFTER the actual entry fence and engine return. The barrier
        // is inside the real completion encode/fsync path, not a held mutex mock.
        let reached = self.reached.clone();
        let release = self.release.take().unwrap();
        let fired = AtomicBool::new(false);
        let hook = Box::new(move || {
            if fired.swap(true, Ordering::SeqCst) {
                return;
            }
            reached.send(()).unwrap();
            release
                .recv_timeout(WAIT)
                .expect("recovery release watchdog");
        });
        let mut service = self.service.lock().unwrap();
        if self.sync {
            service.store.during_sync = Some(hook);
        } else {
            service.store.during_encode = Some(hook);
        }
        Ok(result)
    }
}

// The socket and administrative threads may briefly own the service mutex even
// after a correlated reply. Observe state with a finite watchdog rather than
// requiring an uncontended scheduler instant; never wait for WAL completion.
fn observe_service(service: &Mutex<RuntimeService>) -> std::sync::MutexGuard<'_, RuntimeService> {
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        match service.try_lock() {
            Ok(locked) => return locked,
            Err(std::sync::TryLockError::Poisoned(error)) => panic!("{error}"),
            Err(std::sync::TryLockError::WouldBlock) => {
                assert!(
                    std::time::Instant::now() < deadline,
                    "service observation watchdog while WAL is stalled"
                );
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }
}

fn healthy_peer_during_recovery(sync: bool) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("health.wal");
    let setup = fixture();
    let mut service = RuntimeService::open(&path, &setup, 32).unwrap();
    let sample = Arc::new(AtomicU64::new(BOOT));
    let clock = sample.clone();
    service.test_set_clock_sample(Arc::new(move || {
        Ok(("detached-health-boot".into(), clock.load(Ordering::SeqCst)))
    }));
    assert_eq!(service.supervised_now().unwrap(), 0);
    service
        .enqueue(setup["inputs"]["events"][0].clone())
        .unwrap();
    let run = service.prepare_detached(&setup["inputs"]).unwrap().unwrap();
    // Persist an independently owned pending heard barrier. Its teardown races
    // the worker's completion, not the batch's original entry reservation.
    service.state.surface_epochs.insert(RETIRING.into(), 1);
    service.state.heard_pending.insert(
        "e".repeat(32),
        crate::execution::live_heard::HeardObservation {
            surface: RETIRING.into(),
            epoch: 1,
            item: "d".repeat(32),
            played: 0,
            stopped: false,
            expires: 60_000_000,
            provenance: None,
        },
    );
    service
        .store
        .commit(&serde_json::to_value(&service.state).unwrap(), None)
        .unwrap();
    let shared = Arc::new(Mutex::new(service));
    let mut retiring = SurfaceSession::with_service(
        SurfaceBinding::new(
            RETIRING.into(),
            vec![setup["manifest"]["id"].as_str().unwrap().into()],
        )
        .unwrap(),
        shared.clone(),
    )
    .unwrap();
    let mut session = SurfaceSession::with_service(
        SurfaceBinding::new(
            SURFACE.into(),
            vec![setup["manifest"]["id"].as_str().unwrap().into()],
        )
        .unwrap(),
        shared.clone(),
    )
    .unwrap();
    sample.store(BOOT + 100, Ordering::SeqCst);
    assert_eq!(
        session.send(
            &frame(
                "hello",
                json!({"surface":SURFACE,
        "offer":{"versions":["0.1"]},"clock":100,"correlation_id":"1".repeat(32)})
            ),
            100
        ),
        0
    );
    session.pop().unwrap();
    let (mut peer, mut stream) = UnixStream::pair().unwrap();
    peer.set_read_timeout(Some(WAIT)).unwrap();
    peer.set_write_timeout(Some(WAIT)).unwrap();
    let (reached, observed) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let engine_service = shared.clone();
    let worker_service = shared.clone();
    let script = setup["guest_script"].clone();
    let worker = std::thread::spawn(move || {
        RuntimeService::execute_detached(
            &worker_service,
            run,
            &mut RecoveryEngine {
                inner: MockEngine::new(script),
                service: engine_service,
                reached,
                release: Some(resume),
                sync,
            },
            &|f| f(),
            &|_, _| Ok(()),
        )
    });
    // Dropping this sender on a failed assertion also releases the finite gate.
    observed
        .recv_timeout(WAIT)
        .expect("completion reached WAL barrier");
    let (waiting, waited) = mpsc::channel();
    let (written, completed) = mpsc::channel();
    let administrative = shared.clone();
    let mut event = setup["inputs"]["events"][0].clone();
    event["seq"] = json!(1);
    let admin = std::thread::spawn(move || {
        let mut locked = RuntimeService::lock_committed_observed(&administrative, || {
            waiting.send(()).unwrap();
        })
        .unwrap();
        // Derive from the installed result, never the pre-recovery snapshot.
        assert_eq!(locked.records().len(), 1);
        assert!(locked.state.runtime.unresolved_attempt.is_none());
        locked.enqueue(event).unwrap();
        written.send(()).unwrap();
    });
    waited
        .recv_timeout(WAIT)
        .expect("admin reached writer wait");
    retiring.disconnect();
    assert!(
        observe_service(&shared)
            .pending_surface_purges
            .contains(&(RETIRING.into(), 1, false))
    );
    let server = std::thread::spawn(move || {
        let result = crate::socket::serve_prepared_test_session(&mut stream, &mut session);
        (result, session.test_last_received())
    });
    for i in 1..=12u64 {
        let now = 100 + i * 500_000;
        sample.store(BOOT + now, Ordering::SeqCst);
        exchange(&mut peer, now, &format!("{i:032x}"));
        // This is accepted input and a correlated reply WHILE WAL is stalled,
        // across six logical seconds, not bytes merely accumulating in a FIFO.
        assert!(observe_service(&shared).recovery_in_progress());
    }
    {
        let mut locked = observe_service(&shared);
        assert!(locked.state.runtime.unresolved_attempt.is_some());
        assert_eq!(locked.records().len(), 0);
        let before = serde_json::to_value(&locked.state).unwrap();
        let mut event = setup["inputs"]["events"][0].clone();
        event["seq"] = json!(1);
        assert_eq!(locked.enqueue(event).unwrap_err(), "WAL commit in progress");
        assert_eq!(serde_json::to_value(&locked.state).unwrap(), before);
    }
    // A second open must still be excluded by the ORIGINAL exclusive flock.
    assert!(
        crate::DurableStore::open_completed(&path)
            .err()
            .unwrap()
            .starts_with("WAL already owned:")
    );
    release.send(()).unwrap();
    worker.join().unwrap().unwrap();
    completed
        .recv_timeout(WAIT)
        .expect("admin resumed after WAL recovery");
    admin.join().unwrap();
    {
        let locked = shared.lock().unwrap();
        assert!(!locked.recovery_in_progress());
        assert_eq!(locked.records().len(), 1);
        assert_eq!(locked.queued(), 1);
        assert!(locked.state.runtime.unresolved_attempt.is_none());
        assert!(locked.state.heard_pending.is_empty());
        assert!(locked.pending_surface_purges.is_empty());
    }
    sample.store(BOOT + 6_500_100, Ordering::SeqCst);
    exchange(&mut peer, 6_500_100, &"f".repeat(32));
    // The unchanged exact three-second inactivity boundary still closes a
    // silent peer. Completion of local WAL work never counts as peer activity.
    sample.store(BOOT + 9_500_100, Ordering::SeqCst);
    let (result, last) = server.join().unwrap();
    assert_eq!(result.unwrap_err(), "surface inactivity timeout");
    assert_eq!(last, 6_500_100);
    drop(shared);
    drop(retiring);
    let recovered = RuntimeService::open(&path, &setup, 32).unwrap();
    assert_eq!(recovered.records().len(), 1);
    assert_eq!(recovered.queued(), 1);
    assert!(recovered.state.runtime.unresolved_attempt.is_none());
    assert!(recovered.state.heard_pending.is_empty());
}

#[test]
fn healthy_socket_progresses_while_detached_wal_encode_is_stalled() {
    healthy_peer_during_recovery(false);
}

#[test]
fn healthy_socket_progresses_while_detached_wal_fsync_is_stalled() {
    healthy_peer_during_recovery(true);
}

#[test]
fn busy_control_fences_publication_without_renewing_original_receive_budget() {
    let dir = tempfile::tempdir().unwrap();
    let setup = fixture();
    let service = Arc::new(Mutex::new(
        RuntimeService::open(&dir.path().join("control.wal"), &setup, 32).unwrap(),
    ));
    let binding = SurfaceBinding::new(
        SURFACE.into(),
        vec![setup["manifest"]["id"].as_str().unwrap().into()],
    )
    .unwrap();
    let mut session = SurfaceSession::with_service(binding, service.clone()).unwrap();
    let hello = frame(
        "hello",
        json!({"surface":SURFACE,"offer":{"versions":["0.1"]},
        "clock":100,"correlation_id":"1".repeat(32)}),
    );
    assert_eq!(session.send(&hello, 100), 0);
    let gate = service.lock().unwrap().surface_commit_gate.clone();
    let held = gate.lock().unwrap();
    let kill = frame(
        "kill",
        json!({"reason":"operator","correlation_id":"2".repeat(32)}),
    );
    assert_eq!(session.send(&kill, 200), 1);
    assert_eq!(session.test_last_received(), 100);
    assert!(
        session.front().is_none(),
        "even prequeued publication is fenced"
    );
    assert!(
        session
            .check_reconciliation_binding(setup["manifest"]["id"].as_str().unwrap(), 200)
            .is_err()
    );
    session.pump_dispatch(200).unwrap();
    // Health can be admitted, but cannot clear a pending control publication cut.
    let health = frame(
        "health",
        json!({"state":"stopped","clock":300,"pending":0,
        "correlation_id":"3".repeat(32)}),
    );
    assert_eq!(session.send(&health, 300), 0);
    assert!(session.front().is_none());
    drop(held);
    assert_eq!(session.send(&kill, 400), 0);
    assert!(
        session
            .check_reconciliation_binding(setup["manifest"]["id"].as_str().unwrap(), 400)
            .is_ok()
    );
    // Reconciliation liveness is not action authority: the accepted kill clears grants.
    session.tick(3_000_400);
    assert!(session.is_closed());
}
