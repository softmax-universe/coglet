#[test]
fn guest_read_original_source_fields_are_checked_individually() {
    let (_dir, _setup, service, mut adapter) = read_fixture();
    adapter.pump_dispatch(0).unwrap();
    let locked = service.lock().unwrap();
    let original = &locked.state.runtime.reads.pending[&"a".repeat(32)];
    let request = original.request().unwrap();
    assert_eq!(
        locked
            .guest_read_failure(&adapter, original, &request, 0)
            .unwrap(),
        None
    );
    for pointer in [
        "/source/pin/surface",
        "/source/pin/coglet",
        "/source/pin/epoch",
        "/source/pin/revision",
        "/source/pin/operations",
        "/source/pin/resources",
        "/source/reads",
        "/source/expires",
        "/code_hash",
        "/manifest_hash",
        "/installed_revision",
    ] {
        let mut changed = json!(original);
        let field = changed.pointer_mut(pointer).unwrap();
        *field = match field {
            Value::Number(_) => json!(0),
            Value::Array(_) => json!([]),
            Value::String(text) if text.contains(':') => {
                let (prefix, _) = text.split_once(':').unwrap();
                json!(format!("{prefix}:{}", "f".repeat(64)))
            }
            Value::String(_) => json!("f".repeat(64)),
            _ => panic!("unexpected pin field"),
        };
        let changed = serde_json::from_value(changed).unwrap();
        assert_eq!(
            locked
                .guest_read_failure(&adapter, &changed, &request, 0)
                .unwrap(),
            Some("permission_denied"),
            "{pointer}",
        );
    }
}

#[test]
fn guest_read_private_archive_crosses_segment_and_replays_without_wal() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wal");
    let (setup, _, catalog) = fixture(false);
    let service = service(&path, &setup, catalog);
    let mut adapter = session(&service, 1);
    adapter.pump_dispatch(0).unwrap();
    adapter.pop().unwrap();

    let first = &setup["inputs"]["trace_id"];
    let second = json!("9".repeat(32));
    let (predecessor, successor) = {
        let mut locked = service.lock().unwrap();
        let denied = locked.export_guest_read_archive(first, &|owner, trace| {
            assert_eq!(owner, OWNER);
            assert_eq!(trace, first);
            Err("archive authorization refused".into())
        });
        assert_eq!(denied.unwrap_err(), "archive authorization refused");

        let change = json!({"actor":format!("hub:{}", "f".repeat(64)), "target":OWNER,
            "audit_id":"8".repeat(32),"ticket":null,"method":"manage.write",
            "path":"/data/segment","before":null,"after":"01"});
        locked
            .seal_guest_read_boundary(first, 0, &[change], &|_, _| Ok(()))
            .unwrap();
        locked.start_segment(&second).unwrap();
        assert!(locked.export_segment(first).is_err());
        assert!(locked.records().is_empty());
        assert_eq!(authorized_records(&locked, &setup).len(), 2);
        assert!(
            locked
                .guest_read_records(&second, &|owner, trace| {
                    assert_eq!(owner, OWNER);
                    assert_eq!(trace, &second);
                    Ok(())
                })
                .unwrap()
                .is_empty()
        );
        let predecessor = locked
            .export_guest_read_archive(first, &|_, _| Ok(()))
            .unwrap();
        let successor = locked
            .export_guest_read_archive(&second, &|_, _| Ok(()))
            .unwrap();
        (predecessor, successor)
    };
    drop(adapter);
    drop(service);
    std::fs::remove_file(path).unwrap();

    let decode = |bytes: &[u8]| -> Value {
        coglet_types::decode_profile(bytes)
            .unwrap()
            .deserialized()
            .unwrap()
    };
    let previous = decode(&predecessor);
    let next = decode(&successor);
    let id = "a".repeat(32);
    assert!(previous["final_read_attempts"][&id].is_object());
    assert_eq!(
        next["initial_read_attempts"],
        previous["final_read_attempts"]
    );
    assert_eq!(next["final_read_attempts"], next["initial_read_attempts"]);
    assert_eq!(next["initial_reads"], previous["final_reads"]);
    assert!(Runtime::import_trace_with_profile(&next, crate::ContractProfile::Surface02).is_err());

    let replay = |bytes: &[u8], pin: &str| {
        Runtime::replay_guest_read_archive(bytes, pin, crate::ContractProfile::Surface02)
    };
    let hashes = replay(&predecessor, &digest(&predecessor)).unwrap();
    assert_eq!(hashes.len(), 2);
    assert_eq!(
        hashes.last().unwrap(),
        previous["final_hash"].as_str().unwrap()
    );
    assert!(replay(&successor, &digest(&successor)).unwrap().is_empty());

    for (pointer, replacement) in [
        ("/final_read_attempts".to_owned(), json!({})),
        ("/contract_profile".to_owned(), json!("surface-0.1")),
        (
            format!("/initial_read_attempts/{id}/surface_at"),
            json!(1001),
        ),
        (format!("/final_read_attempts/{id}/sent_at"), json!(1)),
        (
            format!("/final_reads/pending/{id}/installed_revision"),
            json!("f".repeat(64)),
        ),
        ("/final_reads".to_owned(), json!({"ids":[],"pending":{}})),
    ] {
        let mut mutation = next.clone();
        *mutation.pointer_mut(&pointer).unwrap() = replacement;
        let bytes = cbor(&mutation).unwrap();
        assert!(replay(&bytes, &digest(&successor)).is_err(), "{pointer}");
        assert!(replay(&bytes, &digest(&bytes)).is_err(), "{pointer}");
    }
}

#[test]
fn guest_read_exact_inbox_bytes_drive_followup_and_independent_replay() {
    for snapshot in [9, 8] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wal");
        let (setup, _, catalog) = build_fixture(false, SURFACE, true);
        let service = service(&path, &setup, catalog);
        let mut adapter = session(&service, 1);
        adapter.pump_dispatch(0).unwrap();
        adapter.pop().unwrap();
        send(
            &mut adapter,
            "read_reply",
            json!({"correlation_id":"b".repeat(32),"ok":true,"value":{},"snapshot":snapshot}),
        );
        adapter.pump_dispatch(0).unwrap();
        let witness = adapter.pop();
        let (archive, hashes) = {
            let locked = service.lock().unwrap();
            let records = authorized_records(&locked, &setup);
            assert_eq!(records.len(), 2);
            if snapshot == 9 {
                let frame = witness.unwrap_or_else(|| {
                    panic!(
                        "missing witness; inbox {}, step {}",
                        json!(inbox(&locked)),
                        records[1]
                    )
                });
                let message: Value = coglet_types::decode_profile(&frame)
                    .unwrap()
                    .deserialized()
                    .unwrap();
                assert_eq!(message["type"], "read");
                assert_eq!(message["body"]["correlation_id"], "f".repeat(32));
                assert_eq!(records[1]["calls"][0]["result"], 0);
            } else {
                assert!(witness.is_none());
                assert_eq!(records[1]["calls"], json!([]));
            }
            let hashes = records
                .iter()
                .map(|r| r["output_hash"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>();
            let archive = locked
                .export_guest_read_archive(&setup["inputs"]["trace_id"], &|_, _| Ok(()))
                .unwrap();
            (archive, hashes)
        };
        drop(adapter);
        drop(service);
        std::fs::remove_file(path).unwrap();
        assert_eq!(
            Runtime::replay_guest_read_archive(
                &archive,
                &digest(&archive),
                crate::ContractProfile::Surface02
            )
            .unwrap(),
            hashes,
        );
    }
}
