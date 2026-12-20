#[test]
fn guest_read_native_limits_are_fixed_for_authenticated_replay() {
    let (setup, wasm, _) = fixture(false);
    let budgets = &setup["manifest"]["budgets"];
    for (runtime, stack) in [
        (16_777_216, 65_536),
        (8_388_608, 131_072),
        (8_388_608, 32_768),
    ] {
        assert!(NativeEngine::with_profile(wasm.clone(), budgets, runtime, stack, true).is_err());
    }
    NativeEngine::with_profile(wasm, budgets, 8_388_608, 65_536, true).unwrap();
}

#[test]
fn guest_read_public_records_and_seal_require_private_authorization() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wal");
    let (setup, _, catalog) = fixture(false);
    let service = service(&path, &setup, catalog.clone());
    let mut adapter = session(&service, 1);
    adapter.pump_dispatch(0).unwrap();
    adapter.pop().unwrap();
    reply(&mut adapter, json!({}));

    let trace = &setup["inputs"]["trace_id"];
    let archive = {
        let mut locked = service.lock().unwrap();
        assert!(locked.records().is_empty());
        assert_eq!(authorized_records(&locked, &setup).len(), 1);
        let refuse = |coglet: &Value, actual: &Value| {
            assert_eq!(coglet, OWNER);
            assert_eq!(actual, trace);
            Err("refused".into())
        };
        assert_eq!(
            locked.guest_read_records(trace, &refuse).unwrap_err(),
            "refused"
        );

        assert_eq!(inbox(&locked)[0]["event"]["payload"]["ok"], true);
        for (path, offset) in [
            ("@step/0", 0),
            ("@step/999", 0),
            ("/data/inbox.jsonl", 0),
            ("/data/inbox.jsonl", u64::MAX),
        ] {
            assert_eq!(
                locked.receiver_read(path, offset, 65536).unwrap_err(),
                "permission_denied"
            );
        }
        let changes = locked
            .state
            .staged_boundary
            .as_ref()
            .unwrap()
            .changes
            .clone();
        assert_eq!(changes[0]["method"], guest_read::REPLY);
        let mut runtime =
            Runtime::reconstruct(&setup, authorized_records(&locked, &setup)).unwrap();
        assert!(runtime.records().is_empty());
        assert_eq!(
            runtime.seal_boundary(trace, 0, &changes).unwrap_err(),
            "guest read archive is private"
        );
        assert_eq!(
            locked.seal_boundary(trace, 0, &[]).unwrap_err(),
            "guest read archive is private"
        );
        assert_eq!(
            locked
                .seal_guest_read_boundary(trace, 0, &[], &refuse)
                .unwrap_err(),
            "refused"
        );

        let sealed = locked
            .seal_guest_read_boundary(trace, 0, &[], &|coglet, actual| {
                assert_eq!(coglet, OWNER);
                assert_eq!(actual, trace);
                Ok(())
            })
            .unwrap();
        assert_eq!(sealed["boundary"], json!(changes));
        assert_eq!(authorized_records(&locked, &setup)[1], sealed);
        assert!(locked.records().is_empty());
        locked
            .export_guest_read_archive(trace, &|_, _| Ok(()))
            .unwrap()
    };
    drop(adapter);
    drop(service);

    let reopened = RuntimeService::open_with_catalog(&path, &setup, 8, catalog).unwrap();
    assert!(reopened.records().is_empty());
    assert_eq!(authorized_records(&reopened, &setup).len(), 2);
    assert_eq!(
        reopened
            .export_guest_read_archive(trace, &|_, _| Ok(()))
            .unwrap(),
        archive
    );
    let hashes = Runtime::replay_guest_read_archive(
        &archive,
        &digest(&archive),
        crate::ContractProfile::Surface02,
    )
    .unwrap();
    assert_eq!(hashes.len(), 2);
}

#[test]
fn guest_read_replay_refuses_extra_materialized_wake_before_engine_entry() {
    let (mut setup, wasm, _) = fixture(false);
    let negative_id = "a".repeat(32);
    let positive_id = "e".repeat(32);
    let correlation = "b".repeat(32);
    let message = |index, id: &str, payload| {
        json!({
            "id":guest_read::inbox_identity(&json!(OWNER), id).unwrap(),
            "index":index,"sender":OWNER,"event":{
                "source":OWNER,"kind":guest_read::REPLY,"seq":index,"logical_time":0,
                "correlation_id":correlation,"payload":payload
            }
        })
    };
    let negative = message(
        0,
        &negative_id,
        json!({
            "id":negative_id,"ok":false,
            "error":{"code":"permission_denied","message":"Guest read unavailable","retryable":false}
        }),
    );
    let positive = message(
        1,
        &positive_id,
        json!({
            "id":positive_id,"ok":true,"snapshot":9,"value":{}
        }),
    );
    setup["initial_files"]["/data/inbox.jsonl"] =
        json!(hex::encode(format!("{negative}\n{positive}\n")));
    setup["initial_reads"] = json!({"ids":[negative_id,positive_id],"pending":{}});
    setup["initial_inbox_wakes"] = json!([0]);
    let mut inputs = setup["inputs"].clone();
    inputs["coglet"] = json!(OWNER);
    inputs["budgets"] = setup["manifest"]["budgets"].clone();
    inputs["events"] = json!([{
        "source":OWNER,"kind":"runtime.inbox","seq":2,"logical_time":0,
        "correlation_id":correlation,"payload":{"index":0,"id":negative["id"]}
    }]);
    inputs["grants"] = json!([]);
    inputs["read_context"] = json!({
        "profile":coglet_types::staged_read::PROFILE,
        "code_hash":digest(&wasm),
        "manifest_hash":digest(&cbor(&setup["manifest"]).unwrap()),
        "installed_revision":digest(b"unmanaged"),"sources":{}
    });
    let mut engine =
        NativeEngine::with_profile(wasm, &inputs["budgets"], 8_388_608, 65_536, true).unwrap();
    let mut control = Runtime::reconstruct(&setup, &[]).unwrap();
    let record = control.step(&inputs, &mut engine).unwrap()["journal"].clone();
    assert_eq!(record["status"], "committed");
    let records = [record];
    assert_eq!(
        Runtime::reconstruct(&setup, &[])
            .unwrap()
            .replay(&records, &mut engine)
            .unwrap()
            .len(),
        1
    );

    struct RefuseEntry;
    impl Engine for RefuseEntry {
        fn admit(&mut self, _: &Value, _: &StepHost) -> Result<()> {
            panic!("invalid wake ledger reached engine admission");
        }
        fn execute(&mut self, _: &Value, _: &mut StepHost) -> Result<EngineReport> {
            panic!("invalid wake ledger reached guest execution");
        }
    }
    // Same inbox bytes, pins, tree hashes and record checksum. The only
    // changed input is the reconstructed ledger of still-undelivered wakes.
    setup["initial_inbox_wakes"] = json!([0, 1]);
    let mut runtime = Runtime::reconstruct(&setup, &[]).unwrap();
    assert_eq!(
        runtime.replay(&records, &mut RefuseEntry).unwrap_err(),
        "empty guest read authority requires exactly one pending inbox wake"
    );
}

#[cfg(feature = "device")]
#[test]
fn guest_read_manage_step_fails_without_reserving_a_wake() {
    let dir = tempfile::tempdir().unwrap();
    let (mut setup, _, catalog) = fixture(false);
    setup["initial_files"]
        .as_object_mut()
        .unwrap()
        .retain(|path, _| !path.starts_with("/data/"));
    let service = service(&dir.path().join("wal"), &setup, catalog);
    let mut locked = service.lock().unwrap();
    locked
        .managed_install(&json!({"live_commit":"a".repeat(40)}), &"f".repeat(32))
        .unwrap();
    locked.managed_start().unwrap();
    let request = |method, id: &str| {
        json!({
            "method":method, "target":OWNER, "correlation_id":id,
            "timeout_ms":5000, "params":{}, "context":{"actor":format!("hub:{}", "1".repeat(64))}
        })
    };
    let pause = "1".repeat(32);
    locked
        .receiver_admit(&request("manage.pause", &pause))
        .unwrap();
    locked.receiver_apply(&pause, &|| Ok(())).unwrap();
    let step = "2".repeat(32);
    let request = request("manage.step", &step);
    assert_eq!(locked.receiver_admit(&request).unwrap()["state"], "queued");
    let seq = locked.state.runtime.next_source_seq;
    assert!(
        locked
            .receiver_prepare_native_step(&step, &json!([OP]), &|| Ok(()))
            .unwrap()
            .is_none()
    );
    let receipt = &locked.receiver_step_result(&step).unwrap()["receipt"];
    assert_eq!(receipt["state"], "failed");
    assert_eq!(receipt["error"]["code"], "unavailable");
    assert_eq!(locked.receiver_admit(&request).unwrap(), *receipt);
    assert_eq!(locked.receiver_pending_len(), 0);
    assert_eq!(locked.queued(), 0);
    assert_eq!(locked.state.runtime.next_source_seq, seq);
    assert!(locked.state.runtime.unresolved_attempt.is_none());
    assert!(!locked.detached_execution);
    assert!(locked.native.is_some());
}
