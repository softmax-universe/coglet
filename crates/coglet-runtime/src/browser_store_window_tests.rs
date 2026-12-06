//! Original physical socket Pending/fence mechanics, not enrollment or effects.
use super::*;
use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    task::Poll,
};
#[test]
fn browser_store_guard_reentered_after_pending_with_or_without_gate() {
    for gated in [true, false] {
        let mut f = Fixture::new();
        f.service.test_clock_sample = Some(std::sync::Arc::new(|| Ok(("socket".into(), 100))));
        f.service.supervised_now().unwrap();
        f.admit();
        f.service.test_clock_sample = Some(std::sync::Arc::new(|| Ok(("socket".into(), 220))));
        let mut attempt = f.dispatch("4", 120).unwrap();
        let gate = crate::OutputGate::new_closed();
        gate.enable().unwrap();
        let (mut stream, mut peer) = UnixStream::pair().unwrap();
        stream.set_nonblocking(true).unwrap();
        peer.set_nonblocking(true).unwrap();
        let mut filled = 0;
        for block in [&[0x5a; 4096][..], &[0x5a][..]] {
            loop {
                match stream.write(block) {
                    Ok(n) if n > 0 => filled += n,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                    result => panic!("socket fill: {result:?}"),
                }
            }
        }
        assert!(filled > 0);
        let mut inflight = None;
        let mut poisoned = false;
        for poll in 0..2 {
            let permit = f
                .service
                .browser_dispatch_write_permit(&f.registration, &f.router, &f.browser, &mut attempt)
                .unwrap();
            let mut writer = crate::socket::BrowserWorkSocketWriter::for_dispatch_test(
                &mut stream,
                &gate,
                &mut inflight,
                &mut poisoned,
                &attempt,
            );
            if !gated {
                writer = writer.without_gate_for_test();
            }
            let mut checked = false;
            let result = f
                .service
                .poll_browser_work_dispatch(
                    &f.registration,
                    &f.router,
                    &f.browser,
                    &mut attempt,
                    120,
                    |bytes| {
                        writer.poll_write(&permit, bytes, &mut || {
                            checked = true;
                            if poll == 0 {
                                Ok(())
                            } else {
                                Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
                            }
                        })
                    },
                )
                .unwrap();
            drop(writer);
            assert!(checked);
            let mut received = Vec::new();
            if poll == 0 {
                assert!(result.is_pending());
                assert_eq!(attempt.written, 0);
                assert!(!attempt.finished());
                assert_eq!(
                    peer.read_to_end(&mut received).unwrap_err().kind(),
                    std::io::ErrorKind::WouldBlock
                );
                assert_eq!(received, vec![0x5a; filled]);
            } else {
                assert!(matches!(result, Poll::Ready(Err(e))
                    if e.kind() == std::io::ErrorKind::PermissionDenied));
                assert!(attempt.finished() && poisoned);
                peer.read_to_end(&mut received).unwrap();
                assert!(received.is_empty());
            }
        }
    }
}
