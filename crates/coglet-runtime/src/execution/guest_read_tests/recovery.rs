#[test]
fn native_guest_read_restart_terminalizes_uncertain_attempt_without_resampling() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wal");
    let (setup, _, catalog) = fixture(false);
    let original = service(&path, &setup, catalog.clone());
    let mut adapter = session(&original, 1);
    adapter.pump_dispatch(0).unwrap();
    assert!(adapter.pop().is_some());
    drop(adapter);
    drop(original);

    let reopened = service(&path, &setup, catalog);
    let mut adapter = session(&reopened, 2);
    adapter.pump_dispatch(0).unwrap();
    assert!(adapter.pop().is_none());
    let locked = reopened.lock().unwrap();
    assert_eq!(
        inbox(&locked)[0]["event"]["payload"]["error"]["code"],
        "unavailable"
    );
    assert!(locked.state.guest_read_attempts.is_empty());
}

/// Child process for the language-neutral conformance harness. The only
/// communication under test is the authenticated surface socket. Libtest's
/// own stdout is kept separate by the launcher.
#[cfg(target_os = "linux")]
#[test]
fn guest_read_conformance_peer() {
    let Some(socket) = std::env::var_os("COGLET_GUEST_READ_FIXTURE_SOCKET") else {
        return;
    };
    let socket = std::path::PathBuf::from(socket);
    let abort = std::env::var("COGLET_CONFORMANCE_CASE").unwrap() == "guest-read-abort";
    let (setup, _, catalog) = build_fixture(abort, SURFACE, true);
    let service = service(&socket.with_file_name("wal"), &setup, catalog);
    // SAFETY: geteuid has no preconditions.
    let listener = crate::socket::SurfaceListener::bind(
        &socket,
        unsafe { libc::geteuid() },
        SurfaceBinding::new(SURFACE.into(), vec![OWNER.into()]).unwrap(),
    )
    .unwrap()
    .with_service(service)
    .unwrap();
    listener.serve_one().unwrap();
}

#[test]
fn native_guest_read_refuses_surface_outside_original_source_set() {
    let dir = tempfile::tempdir().unwrap();
    let other = format!("surface:{}", "c".repeat(64));
    let (setup, _, catalog) = fixture_for_surface(false, &other);
    let service = service(&dir.path().join("wal"), &setup, catalog);
    let mut adapter = session(&service, 1);
    adapter.pump_dispatch(0).unwrap();
    assert!(adapter.pop().is_none());
    let locked = service.lock().unwrap();
    assert_eq!(
        authorized_records(&locked, &setup)[0]["calls"][0]["result"],
        2
    );
    assert!(locked.state.runtime.reads.is_empty());
}

#[test]
fn native_guest_read_pending_and_ids_survive_segment_cut_and_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wal");
    let (setup, _, catalog) = fixture(false);
    let original = service(&path, &setup, catalog.clone());
    let mut adapter = session(&original, 1);
    adapter.pump_dispatch(0).unwrap();
    adapter.pop().unwrap();
    let successor = json!("9".repeat(32));
    {
        let mut locked = original.lock().unwrap();
        let ordinary = json!({"actor":format!("hub:{}", "f".repeat(64)),
            "target":OWNER, "audit_id":"8".repeat(32), "ticket":null,
            "method":"manage.write","path":"/data/segment","before":null,"after":"01"});
        locked
            .seal_guest_read_boundary(&setup["inputs"]["trace_id"], 0, &[ordinary], &|_, _| Ok(()))
            .unwrap();
        locked.start_segment(&successor).unwrap();
        assert_eq!(locked.state.runtime.reads.ids.len(), 1);
        assert_eq!(locked.state.runtime.reads.pending.len(), 1);
        assert_eq!(locked.state.guest_read_attempts.len(), 1);
    }
    drop(adapter);
    drop(original);
    let mut successor_setup = setup.clone();
    successor_setup["inputs"]["trace_id"] = successor;
    let reopened = service(&path, &successor_setup, catalog);
    let mut adapter = session(&reopened, 2);
    adapter.pump_dispatch(0).unwrap();
    assert!(adapter.pop().is_none());
    let locked = reopened.lock().unwrap();
    assert_eq!(
        inbox(&locked)[0]["event"]["payload"]["error"]["code"],
        "unavailable"
    );
    assert!(locked.state.guest_read_attempts.is_empty());
    assert_eq!(locked.state.runtime.reads.ids.len(), 1);
}

#[test]
fn native_guest_read_rejects_forged_generic_inbox_and_db_mix() {
    let (mut setup, _, _) = fixture(false);
    let mut runtime = Runtime::from_fixture(&setup).unwrap();
    let id = "e".repeat(32);
    let mut terminal = json!({"id":id,"index":0,"sender":OWNER,"event":{
        "source":OWNER,"kind":guest_read::REPLY,"seq":0,"logical_time":0,
        "correlation_id":"b".repeat(32),"payload":{"id":id,"ok":true,"snapshot":1,"value":{}}
    }});
    let line = format!("{terminal}\n");
    let change = json!({"actor":format!("hub:{}", "f".repeat(64)),"target":OWNER,
        "audit_id":id,"ticket":null,"method":"hub.inbox","path":"/data/inbox.jsonl",
        "before":null,"after":hex::encode(line)});
    let error = runtime
        .seal_boundary_inner(&setup["inputs"]["trace_id"], 0, &[change])
        .unwrap_err();
    assert!(error.contains("dedicated runtime boundary"));
    terminal["id"] = json!(guest_read::inbox_identity(&json!(OWNER), &id).unwrap());
    let mut imported = setup.clone();
    imported["initial_files"]["/data/inbox.jsonl"] = json!(hex::encode(format!("{terminal}\n")));
    assert!(
        Runtime::from_fixture(&imported)
            .err()
            .unwrap()
            .contains("tombstone")
    );
    imported["initial_reads"] = json!({"ids":[id],"pending":{}});
    Runtime::from_fixture(&imported).unwrap();
    imported.as_object_mut().unwrap().remove("initial_reads");
    imported["manifest"]
        .as_object_mut()
        .unwrap()
        .remove("execution_profile");
    imported["manifest"]["version"] = json!("1.0");
    assert!(
        Runtime::from_fixture(&imported)
            .err()
            .unwrap()
            .contains("tombstone")
    );
    setup["initial_db_revision"] = json!(0);
    assert!(Runtime::from_fixture(&setup).is_err());
}

#[test]
fn guest_read_transport_tombstone_exhaustion_terminalizes_without_resampling() {
    let (_dir, _setup, service, mut adapter) = read_fixture();
    // Exhaust the actual native API, consuming each result without evicting
    // any correlation tombstone. No test-only production limit override.
    for index in 0..4096 {
        let correlation = format!("{index:032x}");
        adapter
            .request_read(OWNER, OP, json!({}), &correlation, 500_000, 0)
            .unwrap();
        adapter.pop().unwrap();
        send(
            &mut adapter,
            "read_reply",
            json!({"correlation_id":correlation,"ok":true,"value":{},"snapshot":9}),
        );
        assert!(adapter.take_read_result(OWNER, 0).unwrap()["ok"] == true);
    }
    adapter.pump_dispatch(0).unwrap();
    assert!(adapter.pop().is_none());
    let locked = service.lock().unwrap();
    assert_eq!(inbox(&locked).len(), 1);
    assert_eq!(
        inbox(&locked)[0]["event"]["payload"],
        guest_read::failure(&json!("a".repeat(32)), "unavailable"),
    );
    assert!(locked.state.guest_read_attempts.is_empty());
    assert_eq!(locked.queued(), 1);
}

#[test]
fn guest_read_expiry_and_revoke_during_release_encoding_sanitize_candidate() {
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    for revoke in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (setup, _, catalog) = fixture(false);
        let service = service(&dir.path().join("wal"), &setup, catalog);
        let gate = crate::OutputGate::new_closed();
        gate.enable().unwrap();
        let mut adapter = session(&service, 1).with_output_gate(gate.clone());
        adapter.pump_dispatch(0).unwrap();
        adapter.pop().unwrap();

        let clock = Arc::new(AtomicU64::new(0));
        let calls = Arc::new(AtomicUsize::new(0));
        {
            let mut locked = service.lock().unwrap();
            let sample = clock.clone();
            locked.test_clock_sample = Some(Arc::new(move || {
                Ok(("guest-read-test".into(), sample.load(Ordering::SeqCst)))
            }));
            let calls = calls.clone();
            locked.store.during_encode = Some(Box::new(move || {
                // First encoding persists private preparation. The second
                // prepares the exact terminal frame, before release custody.
                if calls.fetch_add(1, Ordering::SeqCst) == 1 {
                    if revoke {
                        gate.revoke().unwrap();
                    } else {
                        clock.store(500_000, Ordering::SeqCst);
                    }
                }
            }));
        }
        reply(&mut adapter, json!({}));
        let locked = service.lock().unwrap();
        assert!(calls.load(Ordering::SeqCst) >= 3);
        let messages = inbox(&locked);
        assert_eq!(messages.len(), 1);
        assert_eq!(
            messages[0]["event"]["payload"],
            guest_read::failure(
                &json!("a".repeat(32)),
                if revoke {
                    "permission_denied"
                } else {
                    "deadline_exceeded"
                },
            )
        );
        assert_eq!(locked.queued(), 1);
        assert!(locked.state.guest_read_attempts.is_empty());
        assert!(locked.state.guest_read_preparations.is_empty());
    }
}

#[test]
fn guest_read_crash_after_prepare_recovers_only_uncertain_terminal() {
    const CHILD_WAL: &str = "COGLET_GUEST_READ_PREPARE_CRASH_WAL";
    let (setup, _, catalog) = fixture(false);
    if let Some(path) = std::env::var_os(CHILD_WAL) {
        let service = service(Path::new(&path), &setup, catalog);
        let mut adapter = session(&service, 1);
        adapter.pump_dispatch(0).unwrap();
        adapter.pop().unwrap();
        let encodes = std::sync::atomic::AtomicUsize::new(0);
        service.lock().unwrap().store.during_encode = Some(Box::new(move || {
            if encodes.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 1 {
                std::process::exit(71);
            }
        }));
        reply(&mut adapter, json!({}));
        panic!("release encode was never reached");
    }

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wal");
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "execution::guest_read_tests::guest_read_crash_after_prepare_recovers_only_uncertain_terminal",
        ])
        .env(CHILD_WAL, &path)
        .output()
        .unwrap();
    assert_eq!(status.status.code(), Some(71), "{status:?}");
    {
        let wal = DurableStore::open(&path).unwrap();
        let saved = wal.state().unwrap();
        let id = "a".repeat(32);
        assert_eq!(saved["guest_read_preparations"][&id]["snapshot"], 9);
        assert!(saved["guest_read_attempts"][&id].is_object());
        assert!(saved["staged_boundary"].is_null());
        assert_eq!(wal.records().len(), 1);
    }
    let reopened = service(&path, &setup, catalog);
    let mut adapter = session(&reopened, 2);
    adapter.pump_dispatch(0).unwrap();
    assert!(adapter.pop().is_none());
    let locked = reopened.lock().unwrap();
    let messages = inbox(&locked);
    assert_eq!(messages.len(), 1);
    assert_eq!(
        messages[0]["event"]["payload"],
        guest_read::failure(&json!("a".repeat(32)), "unavailable"),
    );
    assert!(locked.state.guest_read_attempts.is_empty());
    assert!(locked.state.guest_read_preparations.is_empty());
    assert_eq!(
        authorized_records(&locked, &setup)[1]["events"][0]["kind"],
        "runtime.inbox"
    );
}
