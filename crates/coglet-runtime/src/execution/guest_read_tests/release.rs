#[test]
fn native_guest_read_abort_does_not_reserve_or_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let (setup, _, catalog) = fixture(true);
    let service = service(&dir.path().join("wal"), &setup, catalog);
    let mut session = session(&service, 1);
    session.pump_dispatch(0).unwrap();
    assert!(session.pop().is_none());
    let locked = service.lock().unwrap();
    assert_eq!(authorized_records(&locked, &setup)[0]["status"], "aborted");
    assert_eq!(
        authorized_records(&locked, &setup)[0]["calls"][0]["result"],
        0
    );
    assert!(locked.state.runtime.reads.is_empty());
    assert!(locked.state.guest_read_attempts.is_empty());
}

#[test]
fn native_guest_read_catalog_failure_and_epoch_cut_discard_private_reply() {
    for revoke in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (setup, _, catalog) = fixture(false);
        let service = service(&dir.path().join("wal"), &setup, catalog);
        let mut session = session(&service, 1);
        session.pump_dispatch(0).unwrap();
        session.pop().unwrap();
        if revoke {
            grant(&mut session, 2, json!([]));
        }
        reply(
            &mut session,
            json!({"secret":"schema-invalid-private-data"}),
        );
        session.pump_dispatch(0).unwrap();
        let messages = inbox(&service.lock().unwrap());
        assert_eq!(messages.len(), 1);
        let event = &messages[0]["event"];
        assert_eq!(event["kind"], guest_read::REPLY);
        assert_eq!(
            event["payload"]["error"]["code"],
            if revoke {
                "permission_denied"
            } else {
                "invalid_argument"
            }
        );
        assert!(
            !json!(messages)
                .to_string()
                .contains("schema-invalid-private-data")
        );
    }
}

#[test]
fn guest_read_final_send_refuses_epoch_cut_after_dequeue() {
    use std::io::Read;
    use std::os::unix::net::UnixStream;

    for cut in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (setup, _, catalog) = fixture(false);
        let service = service(&dir.path().join("wal"), &setup, catalog);
        let adapter = session(&service, 1);
        let gate = crate::OutputGate::new_closed();
        gate.enable().unwrap();
        let mut adapter = adapter.with_output_gate(gate.clone());
        adapter.pump_dispatch(0).unwrap();
        let frame = adapter.pop().unwrap();
        {
            let mut locked = service.lock().unwrap();
            let original = &locked.state.guest_read_attempts[&"a".repeat(32)];
            assert_eq!(hex::decode(&original.frame).unwrap(), frame);
            if cut {
                locked.record_surface_epoch(SURFACE, 2).unwrap();
                assert_eq!(locked.surface_epoch(SURFACE), 2);
            }
        }
        let (mut writer, mut peer) = UnixStream::pair().unwrap();
        crate::socket::write_dequeued_frame(&mut writer, &adapter, Some(&gate), &frame).unwrap();
        assert!(gate.is_open());
        drop(writer);
        let mut bytes = Vec::new();
        peer.read_to_end(&mut bytes).unwrap();
        if cut {
            assert!(bytes.is_empty());
        } else {
            assert_eq!(&bytes[..4], &(frame.len() as u32).to_be_bytes());
            assert_eq!(&bytes[4..], frame);
        }
    }
}

#[test]
fn guest_read_c_abi_copy_holds_coordinator_and_refuses_prior_eligibility_after_cut() {
    use std::sync::atomic::{AtomicBool, Ordering};

    for cut in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (setup, _, catalog) = fixture(false);
        let service = service(&dir.path().join("wal"), &setup, catalog);
        let mut adapter = session(&service, 1);
        adapter.pump_dispatch(0).unwrap();
        let expected = adapter.front().unwrap().to_vec();
        if cut {
            service
                .lock()
                .unwrap()
                .record_surface_epoch(SURFACE, 2)
                .unwrap();
        }
        let copied = Arc::new(AtomicBool::new(false));
        let observed = copied.clone();
        let coordinator = service.clone();
        let mut link = crate::ffi::CogletSurfaceLink::for_read_copy_test(
            adapter,
            Box::new(move || {
                assert!(matches!(
                    coordinator.try_lock(),
                    Err(std::sync::TryLockError::WouldBlock)
                ));
                observed.store(true, Ordering::SeqCst);
            }),
        );
        let mut output = vec![0xcc; expected.len()];
        let mut n = usize::MAX;
        let status = unsafe {
            crate::ffi::coglet_surface_recv(&mut link, output.as_mut_ptr(), output.len(), &mut n)
        };
        if cut {
            assert_eq!(status, 1);
            assert_eq!(n, 0);
            assert_eq!(output, vec![0xcc; expected.len()]);
            assert!(!copied.load(Ordering::SeqCst));
        } else {
            assert_eq!(status, 0);
            assert_eq!(n, expected.len());
            assert_eq!(output, expected);
            assert!(copied.load(Ordering::SeqCst));
        }
    }
}

#[test]
fn guest_read_c_abi_post_copy_cut_preserves_next_unpublished_frame() {
    let (_dir, _setup, service, mut adapter) = read_fixture();
    adapter.pump_dispatch(0).unwrap();
    let expected = adapter.front().unwrap().to_vec();
    let correlation = "7".repeat(32);
    send(
        &mut adapter,
        "health",
        json!({"state":"ready","clock":1000,"pending":0,"correlation_id":correlation}),
    );
    let mut link = crate::ffi::CogletSurfaceLink::for_read_copy_test(adapter, Box::new(|| {}));
    let coordinator = service.clone();
    link.after_read_copy_test(Box::new(move || {
        coordinator
            .lock()
            .unwrap()
            .record_surface_epoch(SURFACE, 2)
            .unwrap();
    }));
    let mut output = vec![0xcc; expected.len()];
    let mut n = usize::MAX;
    let status = unsafe {
        crate::ffi::coglet_surface_recv(&mut link, output.as_mut_ptr(), output.len(), &mut n)
    };
    assert_eq!(status, 0);
    assert_eq!(output, expected);
    let mut output = vec![0; 4096];
    let status = unsafe {
        crate::ffi::coglet_surface_recv(&mut link, output.as_mut_ptr(), output.len(), &mut n)
    };
    assert_eq!(status, 0);
    let next: Value = coglet_types::decode_profile(&output[..n])
        .unwrap()
        .deserialized()
        .unwrap();
    assert_eq!(next["type"], "health");
    assert_eq!(next["body"]["correlation_id"], correlation);
}
