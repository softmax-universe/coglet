//! Component proof of actual signed SQLite authority bounds at the native
//! physical writer. Initial-ABI runtime + explicit ephemeral fixture identities;
//! NOT installed orchestration, browser enrollment or provider acceptance.
//! These tests exercise a guard, never a native execution callback.
use super::*;
use coglet_proto::authority::{Authority, Grant, Scope};
use std::{
    io::Read,
    os::unix::net::UnixStream,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    task::Poll,
};

#[test]
fn browser_store_guard_reentered_after_pending_with_or_without_gate() {
    use std::io::Write;
    for gated in [true, false] {
        let mut f = Fixture::new();
        let kernel = Arc::new(AtomicU64::new(100));
        let sample = kernel.clone();
        f.service.test_clock_sample = Some(Arc::new(move || {
            Ok(("socket-fixture".into(), sample.load(Ordering::SeqCst)))
        }));
        f.service.supervised_now().unwrap();
        f.admit();
        kernel.store(220, Ordering::SeqCst);
        let mut attempt = f.dispatch("4", 120).unwrap();
        let gate = crate::OutputGate::new_closed();
        gate.enable().unwrap();
        let (mut stream, mut peer) = UnixStream::pair().unwrap();
        stream.set_nonblocking(true).unwrap();
        peer.set_nonblocking(true).unwrap();
        // Fill the REAL original socket until it is non-writable. Do not fake
        // Pending or copy action bytes into another executor/connection.
        let mut filled = 0;
        loop {
            match stream.write(&[0x5a; 4096]) {
                Ok(n) if n > 0 => filled += n,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                result => panic!("unexpected socket fill: {result:?}"),
            }
        }
        // Some native sockets refuse a large write while a shorter frame still
        // fits. Exhaust one-byte writes too, so Pending is not size-assumed.
        loop {
            match stream.write(&[0x5a]) {
                Ok(1) => filled += 1,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                result => panic!("unexpected final socket fill: {result:?}"),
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
            let mut recheck = || {
                checked = true;
                if poll == 0 {
                    Ok(())
                } else {
                    Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "fixture Store window revoked between Pending polls",
                    ))
                }
            };
            let result = f
                .service
                .poll_browser_work_dispatch(
                    &f.registration,
                    &f.router,
                    &f.browser,
                    &mut attempt,
                    120,
                    |bytes| writer.poll_write(&permit, bytes, &mut recheck),
                )
                .unwrap();
            drop(writer);
            assert!(checked, "gated={gated}, poll={poll}");
            if poll == 0 {
                assert!(matches!(result, Poll::Pending));
                assert_eq!(attempt.written, 0);
                assert!(!attempt.finished());
                let mut bytes = Vec::new();
                assert_eq!(
                    peer.read_to_end(&mut bytes).unwrap_err().kind(),
                    std::io::ErrorKind::WouldBlock
                );
                assert_eq!(bytes, vec![0x5a; filled]);
            } else {
                assert!(
                    matches!(result, Poll::Ready(Err(e)) if e.kind() == std::io::ErrorKind::PermissionDenied)
                );
                assert!(attempt.finished());
                assert!(poisoned);
                let mut bytes = Vec::new();
                peer.read_to_end(&mut bytes).unwrap();
                assert!(
                    bytes.is_empty(),
                    "no action bytes after Pending fence, gated={gated}"
                );
            }
        }
    }
}

#[test]
fn browser_store_windows_checked_after_physical_wait() {
    // Independent current DB grant, scope and signed delegation for BOTH sides.
    for side in 0..2 {
        for bound in 0..3 {
            for mode in ["live", "expiry", "missing", "rollback"] {
                let dir = tempfile::tempdir().unwrap();
                let path = dir.path().join("authority.sqlite");
                drop(Authority::open(&path).unwrap());
                let mut db = rusqlite::Connection::open(&path).unwrap();
                let hub = iroh::SecretKey::from_bytes(&[92; 32]).public();
                let device = iroh::SecretKey::from_bytes(&[93; 32]).public();
                db.execute("INSERT INTO proto_peers VALUES(?1)", [hub.to_string()])
                    .unwrap();
                let mut identities = Vec::new();
                for index in 0..2 {
                    // Explicit fixture keys, never deployment credentials.
                    let owner = iroh::SecretKey::from_bytes(&[94 + index as u8; 32]);
                    let target = format!("coglet:{}", owner.public());
                    let scope = Scope {
                        actor: target.clone(),
                        ticket: None,
                    };
                    let grant = Grant {
                        method: "hub.start".into(),
                        target: Some(target.clone()),
                        expires: u64::MAX,
                        generation: 7,
                    };
                    let mut expires = [1000; 3];
                    if index == side {
                        expires[bound] = 100;
                    }
                    let statement = json!({"purpose":"delegation","coglet":target,
                        "hub":hub.to_string(),"device":device.to_string(),"generation":13,
                        "expires":expires[2],"methods":["hub.start"]});
                    let sig = owner
                        .sign(&coglet_proto::signing::preimage("delegation", &statement).unwrap());
                    let signed = json!({"statement":statement,"signer":owner.public().to_string(),"signature":hex::encode(sig.to_bytes())});
                    db.execute(
                        "INSERT INTO proto_grants VALUES(?1,'hub.start',?2,?3,'7')",
                        rusqlite::params![hub.to_string(), target, expires[0].to_string()],
                    )
                    .unwrap();
                    db.execute(
                        "INSERT INTO proto_scopes VALUES(?1,?2,'','hub.start',?2,?3,'7')",
                        rusqlite::params![hub.to_string(), target, expires[1].to_string()],
                    )
                    .unwrap();
                    db.execute(
                        "INSERT INTO proto_delegations VALUES(?1,?2,'delegation',?3,'13',?4,1)",
                        rusqlite::params![
                            hub.to_string(),
                            target,
                            device.to_string(),
                            signed.to_string()
                        ],
                    )
                    .unwrap();
                    identities.push((target, scope, grant));
                }
                let tx = db
                    .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                    .unwrap();
                let windows: Vec<_> = identities
                    .iter()
                    .map(|(target, scope, grant)| {
                        Authority::authorize_runtime_window_in(
                            &tx,
                            hub,
                            device,
                            target,
                            scope,
                            grant,
                            13,
                            Some(50),
                        )
                        .unwrap()
                    })
                    .collect();
                let mut f = Fixture::new();
                let kernel = Arc::new(AtomicU64::new(100));
                let sample = kernel.clone();
                f.service.test_clock_sample = Some(Arc::new(move || {
                    Ok(("socket-fixture".into(), sample.load(Ordering::SeqCst)))
                }));
                f.service.supervised_now().unwrap();
                f.admit();
                kernel.store(220, Ordering::SeqCst);
                let mut attempt = f.dispatch("4", 120).unwrap();
                let permit = f
                    .service
                    .browser_dispatch_write_permit(
                        &f.registration,
                        &f.router,
                        &f.browser,
                        &mut attempt,
                    )
                    .unwrap();
                let gate = crate::OutputGate::new_closed();
                gate.enable().unwrap();
                let (mut stream, mut peer) = UnixStream::pair().unwrap();
                stream.set_nonblocking(true).unwrap();
                let unix = Arc::new(AtomicU64::new(50));
                let (started, entered) = std::sync::mpsc::channel();
                let (locked, held) = std::sync::mpsc::channel();
                let other = gate.clone();
                let sample = unix.clone();
                let holder = std::thread::spawn(move || {
                    let _guard = other.hold_browser_publication_for_test();
                    locked.send(()).unwrap();
                    entered
                        .recv_timeout(std::time::Duration::from_secs(2))
                        .unwrap();
                    sample.store(
                        match mode {
                            "live" => 99,
                            "expiry" => 100,
                            "missing" => u64::MAX,
                            _ => 49,
                        },
                        Ordering::SeqCst,
                    );
                });
                held.recv_timeout(std::time::Duration::from_secs(2))
                    .unwrap();
                let mut inflight = None;
                let mut poisoned = false;
                let mut writer = crate::socket::BrowserWorkSocketWriter::for_dispatch_test(
                    &mut stream,
                    &gate,
                    &mut inflight,
                    &mut poisoned,
                    &attempt,
                );
                let mut checks = 0;
                let mut recheck = || {
                    checks += 1;
                    let time = match unix.load(Ordering::SeqCst) {
                        u64::MAX => None,
                        time => Some(time),
                    };
                    if windows.iter().any(|w| w.check_at(time).is_err()) {
                        Err(std::io::Error::new(
                            std::io::ErrorKind::PermissionDenied,
                            "fixture Store window fenced",
                        ))
                    } else {
                        Ok(())
                    }
                };
                let result = f
                    .service
                    .poll_browser_work_dispatch(
                        &f.registration,
                        &f.router,
                        &f.browser,
                        &mut attempt,
                        120,
                        |bytes| {
                            started.send(()).unwrap();
                            writer.poll_write(&permit, bytes, &mut recheck)
                        },
                    )
                    .unwrap();
                holder.join().unwrap();
                drop(writer);
                drop(stream);
                assert_eq!(checks, 1);
                let mut received = Vec::new();
                peer.read_to_end(&mut received).unwrap();
                if mode == "live" {
                    assert!(
                        matches!(result, Poll::Ready(Ok(true))),
                        "side={side}, bound={bound}"
                    );
                    assert_eq!(received, attempt.bytes);
                } else {
                    assert!(
                        matches!(result, Poll::Ready(Err(e)) if e.kind() == std::io::ErrorKind::PermissionDenied),
                        "side={side}, bound={bound}, mode={mode}"
                    );
                    assert!(
                        received.is_empty(),
                        "side={side}, bound={bound}, mode={mode}"
                    );
                    assert!(poisoned);
                }
                assert!(gate.is_open());
            }
        }
    }
}
