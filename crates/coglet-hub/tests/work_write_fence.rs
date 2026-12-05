//! Actual Unix write/backpressure custody with a synthetic gate. This does not
//! qualify installed private authority, receiver admission or provider execution.
#![cfg(unix)]
use coglet_hub::{Error, work_service::Link};
use serde_json::{Value, json};
use std::{
    io::Read,
    os::{fd::AsRawFd, unix::net::UnixStream},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    time::Duration,
};

fn message() -> Value {
    json!({"type":"event","body":{"source":format!("surface:{}", "ab".repeat(32)),
        "kind":"intent.report","seq":1,"logical_time":100,
        "payload":{"text":"x".repeat(256*1024)},"correlation_id":"cd".repeat(16)}})
}

fn pair() -> (UnixStream, UnixStream) {
    let (sender, receiver) = UnixStream::pair().unwrap();
    let size: libc::c_int = 4096;
    // SAFETY: a live socket FD, a valid c_int value/length; narrows only this
    // disposable test socket's send capacity before the first byte is written.
    assert_eq!(
        unsafe {
            libc::setsockopt(
                sender.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_SNDBUF,
                (&size as *const libc::c_int).cast(),
                std::mem::size_of_val(&size) as libc::socklen_t,
            )
        },
        0
    );
    receiver
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    (sender, receiver)
}

#[test]
fn real_pending_wake_rechecks_guard_and_shuts_down_partial_frame_on_refusal() {
    for revoke in [false, true] {
        let (sender, mut receiver) = pair();
        let allowed = Arc::new(AtomicBool::new(true));
        let written = Arc::new(AtomicUsize::new(0));
        let polls = Arc::new(AtomicUsize::new(0));
        let (pending_tx, pending_rx) = mpsc::sync_channel(1);
        let frame = message();
        let expected = frame.clone();
        let (permit, bytes, count) = (allowed.clone(), written.clone(), polls.clone());
        let task = std::thread::spawn(move || {
            let mut link = Link::new(sender).unwrap();
            let result = link.send_guarded(&frame, |poll| {
                if !permit.load(Ordering::SeqCst) {
                    return Err(Error::Denied);
                }
                count.fetch_add(1, Ordering::SeqCst);
                let result = poll();
                match &result {
                    Ok(n) => {
                        bytes.fetch_add(*n, Ordering::SeqCst);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        let _ = pending_tx.try_send(());
                    }
                    _ => {}
                }
                Ok(result)
            });
            (link, result)
        });
        // No reader runs until a real write syscall has returned WouldBlock.
        pending_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let before = written.load(Ordering::SeqCst);
        let poll_count = polls.load(Ordering::SeqCst);
        assert!(before > 0 && before < coglet_proto::wire::encode(&expected).unwrap().len());
        allowed.store(!revoke, Ordering::SeqCst);
        if revoke {
            // Drain existing peer-buffered bytes to wake POLLOUT. No authority
            // lock spans that wait; the subsequent syscall must never happen.
            let mut received = Vec::new();
            receiver.read_to_end(&mut received).unwrap();
            let (mut link, result) = task.join().unwrap();
            assert!(matches!(result, Err(Error::Denied)), "{result:?}");
            assert_eq!(written.load(Ordering::SeqCst), before);
            assert_eq!(polls.load(Ordering::SeqCst), poll_count);
            assert_eq!(
                received.len(),
                before,
                "only already-buffered prefix remains"
            );
            assert!(
                link.send(&expected).is_err(),
                "partial stream cannot be reused"
            );
        } else {
            let mut head = [0; 4];
            receiver.read_exact(&mut head).unwrap();
            let mut raw = vec![0; u32::from_be_bytes(head) as usize];
            receiver.read_exact(&mut raw).unwrap();
            assert_eq!(coglet_proto::wire::decode(&raw).unwrap(), expected);
            let (_link, result) = task.join().unwrap();
            result.unwrap();
            assert!(polls.load(Ordering::SeqCst) > poll_count);
            assert_eq!(written.load(Ordering::SeqCst), raw.len() + 4);
        }
    }
}

#[test]
fn refusal_before_first_write_discloses_nothing_and_cannot_be_retried_on_same_connection() {
    let (sender, mut receiver) = pair();
    let mut link = Link::new(sender).unwrap();
    let result = link.send_guarded(&message(), |_poll| Err(Error::Denied));
    assert!(matches!(result, Err(Error::Denied)));
    assert_eq!(receiver.read(&mut [0; 1]).unwrap(), 0);
    assert!(link.send(&message()).is_err());
}

#[test]
fn writer_queueing_consumes_absolute_frame_budget_before_actual_write() {
    let (sender, mut receiver) = pair();
    let mut link = Link::new(sender)
        .unwrap()
        .with_frame_budget(Duration::from_millis(10));
    let mut gates = 0;
    let result = link.send_guarded(&message(), |poll| {
        gates += 1;
        // Synthetic writer queue, not a scheduler/authority qualification.
        std::thread::sleep(Duration::from_millis(20));
        Ok(poll())
    });
    assert!(matches!(result, Err(Error::DeadlineExceeded)), "{result:?}");
    assert_eq!(gates, 1);
    assert_eq!(receiver.read(&mut [0; 1]).unwrap(), 0);
}
