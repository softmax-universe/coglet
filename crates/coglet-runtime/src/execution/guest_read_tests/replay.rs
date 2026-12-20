#[test]
fn native_guest_read_commits_binding_once_and_replays_without_surface() {
    let dir = tempfile::tempdir().unwrap();
    let (setup, wasm, catalog) = fixture(false);
    let service = service(&dir.path().join("wal"), &setup, catalog);
    let mut session = session(&service, 1);
    session.pump_dispatch(0).unwrap();
    let queued_frame = hex::encode(session.front().unwrap());
    {
        let locked = service.lock().unwrap();
        assert_eq!(
            authorized_records(&locked, &setup)[0]["calls"][0]["result"],
            0
        );
        let saved = &locked.store.state().unwrap()["guest_read_attempts"]["a".repeat(32)];
        assert_eq!(saved["frame"], queued_frame);
        assert!(inbox(&locked).is_empty());
    }
    let frame = session.pop().unwrap();
    let message: Value = coglet_types::decode_profile(&frame)
        .unwrap()
        .deserialized()
        .unwrap();
    assert_eq!(message["body"]["coglet"], OWNER);
    assert_eq!(message["body"]["grant_epoch"], 1);
    reply(&mut session, json!({}));
    reply(&mut session, json!({}));
    {
        let locked = service.lock().unwrap();
        assert_eq!(inbox(&locked).len(), 1);
        assert_eq!(locked.queued(), 1);
    }
    session.pump_dispatch(0).unwrap();
    assert!(session.pop().is_none());
    let locked = service.lock().unwrap();
    assert_eq!(
        authorized_records(&locked, &setup)[1]["calls"][0]["result"],
        4
    );
    assert_eq!(
        authorized_records(&locked, &setup)[1]["events"][0]["kind"],
        "runtime.inbox"
    );
    assert_eq!(
        authorized_records(&locked, &setup)[1]["boundary"][0]["method"],
        guest_read::REPLY
    );
    let mut runtime = Runtime::from_fixture(&setup).unwrap();
    let mut engine =
        NativeEngine::with_profile(wasm, &setup["manifest"]["budgets"], 8_388_608, 65_536, true)
            .unwrap();
    let hashes = runtime
        .replay(authorized_records(&locked, &setup), &mut engine)
        .unwrap();
    assert_eq!(
        locked
            .replay_guest_read_segment(&setup["inputs"]["trace_id"])
            .unwrap(),
        hashes
    );

    assert_eq!(
        hashes.last().unwrap(),
        authorized_records(&locked, &setup)[1]["output_hash"]
            .as_str()
            .unwrap()
    );
}

#[test]
fn guest_read_segment_replay_refuses_detached_reservation_before_wamr() {
    use coglet_engine::{Engine as _, GuestMemory, Host, Limits, StepBudget, StepInput};
    use coglet_engine_wamr::{EntryError, Wamr};
    use std::time::{Duration, Instant};

    struct NoGuest;
    impl Host for NoGuest {
        fn call(
            &mut self,
            _: &str,
            _: &str,
            _: &[u64],
            _: &mut dyn GuestMemory,
            _: &mut StepBudget,
        ) -> coglet_engine::Result<u32> {
            panic!("the lock holder must refuse its own guest entry");
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let (mut setup, wasm, catalog) = fixture(true);
    setup["initial_timers"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"e".repeat(32),"at":1}));
    setup["initial_effect_ids"]["timers"]
        .as_array_mut()
        .unwrap()
        .push(json!("e".repeat(32)));
    let service = service(&dir.path().join("wal"), &setup, catalog);
    session(&service, 1).pump_dispatch(0).unwrap();
    let mut locked = service.lock().unwrap();
    let trace_id = &setup["inputs"]["trace_id"];
    let hashes = locked.replay_guest_read_segment(trace_id).unwrap();
    assert_eq!(hashes.len(), 1);
    let context = json!({"trace_id":trace_id,"logical_time":1,"seed":7,
        "budgets":setup["manifest"]["budgets"],"grants":[OP],"boundary":[]});
    let run = locked.prepare_detached(&context).unwrap().unwrap();
    assert!(locked.state.runtime.unresolved_attempt.is_none());

    let wamr = Wamr::interpreter().allow_read();
    let limits = Limits {
        compute_mode: coglet_engine_wamr::COMPUTE_MODE.into(),
        compute: 100_000,
        memory_pages: 2,
        host_bytes: 100_000,
        runtime_bytes: 8_388_608,
        stack_bytes: 65_536,
        deadline: Instant::now() + Duration::from_secs(5),
    };
    let module = wamr.load(&wasm, &limits).unwrap();
    let holder = wamr.instantiate(&module, limits).unwrap();
    let result = holder.handle_at_entry(
        StepInput {
            events: vec![0x80],
            step: 0,
            logical_time: 0,
            seed: 0,
        },
        &mut NoGuest,
        || {
            // This callback holds WAMR. Without the reservation guard, replay
            // reaches WAMR reentry and fails differently on this thread.
            assert_eq!(
                locked.replay_guest_read_segment(trace_id),
                Err("runtime execution already reserved".into())
            );
            Err("test lock holder finished")
        },
    );
    assert!(matches!(
        result,
        Err(EntryError::Refused("test lock holder finished"))
    ));
    drop(run);
    locked.detached_execution = false;
    assert_eq!(locked.replay_guest_read_segment(trace_id).unwrap(), hashes);
}

#[test]
fn guest_read_recovery_rejects_retained_frame_deadline_substitution() {
    let dir = tempfile::tempdir().unwrap();
    let (setup, _, catalog) = fixture(false);
    let service = service(&dir.path().join("wal"), &setup, catalog);
    let mut session = session(&service, 1);
    send(
        &mut session,
        "grants",
        json!({"epoch":2,"entries":[{"coglet":OWNER,"operations":[OP],
            "resources":["fixture.sensor_owner"],"expires":1_100}],
            "correlation_id":"4".repeat(32)}),
    );
    session.pump_dispatch(0).unwrap();
    let locked = service.lock().unwrap();
    let id = "a".repeat(32);
    let pending = &locked.state.runtime.reads.pending[&id];
    let original = &locked.state.guest_read_attempts[&id];
    original.validate(pending).unwrap();
    let raw = hex::decode(&original.frame).unwrap();
    let mut frame: Value = coglet_types::decode_profile(&raw)
        .unwrap()
        .deserialized()
        .unwrap();
    let deadline = frame["body"]["deadline"].as_u64().unwrap();
    assert_eq!(pending.request().unwrap().deadline, 500_000);
    assert_eq!(pending.source.expires, 100);
    assert_eq!(deadline, 1_100);
    frame["body"]["deadline"] = json!(deadline + 1);
    let mut changed = original.clone();
    changed.frame = hex::encode(cbor(&frame).unwrap());
    assert!(
        changed
            .validate(pending)
            .unwrap_err()
            .contains("binding mismatch")
    );
    let mut changed_mapping = original.clone();
    changed_mapping.surface_at += 1;
    assert!(changed_mapping.validate(pending).is_err());
    let mut elapsed = original.clone();
    elapsed.sent_at = pending
        .request()
        .unwrap()
        .deadline
        .min(pending.source.expires);
    assert!(elapsed.validate(pending).is_err());
}
