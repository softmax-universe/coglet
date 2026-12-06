//! Physical Store guard callback must run before any original socket bytes.
use super::*;
#[test]
fn browser_store_guard_precedes_physical_write() {
    use std::{
        io::Read,
        os::unix::net::UnixStream,
        task::Poll,
        time::{Duration, Instant},
    };
    {
        let gate = crate::OutputGate::new_closed();
        gate.enable().unwrap();
        let (mut stream, mut peer) = UnixStream::pair().unwrap();
        stream.set_nonblocking(true).unwrap();
        peer.set_nonblocking(true).unwrap();
        let mut called = false;
        let result = gate.poll_browser_dispatch_write(
            &mut stream,
            b"private",
            Instant::now() + Duration::from_secs(1),
            None,
            &mut || {
                called = true;
                Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
            },
        );
        assert!(called && matches!(result, Poll::Ready(Err(_))));
        let mut byte = [0];
        assert_eq!(
            peer.read(&mut byte).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}
