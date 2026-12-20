//! The Store guard is evaluated AFTER actual physical publication exclusion.
#[test]
fn browser_store_guard_precedes_physical_write() {
    use std::{
        io::Read,
        os::unix::net::UnixStream,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        task::Poll,
        time::{Duration, Instant},
    };
    let gate = crate::OutputGate::new_closed();
    gate.enable().unwrap();
    let (mut stream, mut peer) = UnixStream::pair().unwrap();
    stream.set_nonblocking(true).unwrap();
    peer.set_nonblocking(true).unwrap();
    let held = gate.hold_browser_publication_for_test();
    let current = Arc::new(AtomicBool::new(true));
    let sample = current.clone();
    let other = gate.clone();
    let (started, entered) = std::sync::mpsc::channel();
    let writer = std::thread::spawn(move || {
        started.send(()).unwrap();
        other.poll_browser_dispatch_write(
            &mut stream,
            b"private",
            Instant::now() + Duration::from_secs(5),
            None,
            &mut || {
                assert!(
                    !sample.load(Ordering::SeqCst),
                    "must resample after gate wait"
                );
                Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
            },
        )
    });
    entered.recv_timeout(Duration::from_secs(1)).unwrap();
    current.store(false, Ordering::SeqCst);
    drop(held);
    assert!(matches!(writer.join().unwrap(), Poll::Ready(Err(_))));
    let mut received = Vec::new();
    peer.read_to_end(&mut received).unwrap();
    assert!(received.is_empty());
}
