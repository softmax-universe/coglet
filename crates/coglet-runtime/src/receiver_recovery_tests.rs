//! Coordinator fault seams, separate from native-engine receiver qualification.
use super::*;

#[test]
fn unread_inbox_export_preserves_wake_custody_across_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.wal");
    let setup = setup();
    let mut original = service(&path, &setup, 8);
    let append = inbox(&setup, 1, 100);
    let id = append["correlation_id"].as_str().unwrap();
    original.receiver_admit(&append).unwrap();
    original.receiver_apply(id, &|| Ok(())).unwrap();
    assert_eq!(original.queued(), 1);
    let before_files = original.receiver_snapshot().files.clone();
    let line = original
        .receiver_read("/data/inbox.jsonl", 0, 65536)
        .unwrap();
    let trace_id = json!("5".repeat(32));
    let trace = original.export_trace(&trace_id, 20).unwrap();
    Runtime::import_trace(&trace).unwrap();
    assert_eq!(
        original.queued(),
        1,
        "export must not consume the unread wake"
    );
    assert_eq!(original.receiver_snapshot().files, before_files);
    drop(original);
    let mut reopened = RuntimeService::open(&path, &setup, 8)
        .expect("exported unread inbox must retain valid wake custody");
    assert_eq!(reopened.queued(), 1);
    assert_eq!(
        reopened.receiver_admit(&append).unwrap()["state"],
        "applied"
    );
    assert_eq!(
        reopened
            .receiver_read("/data/inbox.jsonl", 0, 65536)
            .unwrap(),
        line
    );
    assert_eq!(reopened.receiver_snapshot().files, before_files);
    assert_eq!(reopened.export_trace(&trace_id, 20).unwrap(), trace);
    drop(reopened);
    let again = RuntimeService::open(&path, &setup, 8).unwrap();
    assert_eq!(again.queued(), 1);
}

#[test]
fn staged_inbox_seal_queues_only_new_suffix_and_retains_order_fences() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.wal");
    let setup = setup();
    let mut original = service(&path, &setup, 8);
    let append = inbox(&setup, 1, 100);
    original.receiver_admit(&append).unwrap();
    original
        .receiver_apply(append["correlation_id"].as_str().unwrap(), &|| Ok(()))
        .unwrap();
    let files = &original.receiver_snapshot().files;
    let before = files.files()["/data/inbox.jsonl"].clone();
    let mut raw = hex::decode(&before).unwrap();
    let next_request = inbox(&setup, 2, 101);
    let mut message = next_request["params"]["message"].clone();
    message["index"] = json!(1);
    raw.extend(serde_json::to_vec(&message).unwrap());
    raw.push(b'\n');
    let suffix = json!({"actor":next_request["params"]["actor"],"ticket":null,
        "target":setup["manifest"]["id"],"audit_id":next_request["correlation_id"],
        "method":"hub.inbox","path":"/data/inbox.jsonl","before":before,"after":hex::encode(raw)});
    original
        .seal_boundary(&json!("5".repeat(32)), 20, &[suffix])
        .unwrap();
    assert_eq!(
        original.queued(),
        2,
        "one existing wake plus one new suffix wake"
    );
    let events: Vec<_> = original.state.router.events().cloned().collect();
    assert_eq!(events[0]["payload"]["index"], 0);
    assert_eq!(events[1]["payload"]["index"], 1);
    assert_ne!(events[0]["seq"], events[1]["seq"]);
    RuntimeService::validate_queued_wakes(&original.state).unwrap();
    let mut invalid = original.state.clone();
    invalid.router = crate::Router::new(8).unwrap();
    invalid.router.enqueue(events[1].clone()).unwrap();
    invalid.router.enqueue(events[0].clone()).unwrap();
    assert_eq!(
        RuntimeService::validate_queued_wakes(&invalid).unwrap_err(),
        "recovered inbox wake binding/order mismatch"
    );
    invalid.router = crate::Router::new(8).unwrap();
    invalid.router.enqueue(events[0].clone()).unwrap();
    assert_eq!(
        RuntimeService::validate_queued_wakes(&invalid).unwrap_err(),
        "recovered pending inbox wake missing from router"
    );
    drop(original);
    let reopened = RuntimeService::open(&path, &setup, 8).unwrap();
    assert_eq!(reopened.queued(), 2);
    assert_eq!(
        reopened.state.router.events().cloned().collect::<Vec<_>>(),
        events
    );
}

pub(super) fn prepared(service: &mut RuntimeService, setup: &Value) -> Value {
    let pause = request(setup, "manage.pause", 50, json!({}));
    service.receiver_admit(&pause).unwrap();
    service
        .receiver_apply(pause["correlation_id"].as_str().unwrap(), &|| Ok(()))
        .unwrap();
    let step = request(setup, "manage.step", 51, json!({}));
    service.receiver_admit(&step).unwrap();
    let mut next = service.state.clone();
    next.receiver.active_step = Some(step["correlation_id"].as_str().unwrap().into());
    let seq = next.runtime.next_source_seq;
    next.runtime.next_source_seq += 1;
    next.router
        .enqueue(
            json!({"source":setup["manifest"]["id"],"kind":"runtime.manage_step","seq":seq,
        "logical_time":0,"payload":{},"correlation_id":step["correlation_id"]}),
        )
        .unwrap();
    service.commit_receiver(next).unwrap();
    step
}

#[cfg(feature = "native-engine")]
#[test]
fn detached_receiver_code_pending_blocks_prepare_and_live_entry_across_reopen() {
    struct NoEntry;
    impl Engine for NoEntry {
        fn execute(&mut self, _: &Value, _: &mut StepHost) -> Result<EngineReport> {
            panic!("code admission must fence guest entry")
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.wal");
    let setup = setup();
    let mut original = service(&path, &setup, 8);
    prepared(&mut original, &setup);
    original.manage_executing = true;
    original.fence_code(true).unwrap();
    assert_eq!(
        original.prepare_detached(&setup["inputs"]).err().unwrap(),
        "installed code application pending"
    );
    assert!(!original.detached_execution);
    original.fence_code(false).unwrap();
    let run = original
        .prepare_detached(&setup["inputs"])
        .unwrap()
        .unwrap();
    // SQL push admission can arrive while native admission owns the engine but
    // has not yet persisted the unresolved-attempt WAL fence.
    original.fence_code(true).unwrap();
    let shared = std::sync::Arc::new(std::sync::Mutex::new(original));
    assert_eq!(
        RuntimeService::execute_detached(&shared, run, &mut NoEntry, &|f| f(), &|_, _| panic!(
            "pending code must refuse before live gate"
        ))
        .unwrap_err(),
        "installed code application pending"
    );
    let locked = shared.lock().unwrap();
    assert!(locked.state.runtime.unresolved_attempt.is_none());
    assert!(locked.records().is_empty());
    assert!(locked.detached_execution);
    drop(locked);
    drop(shared);
    let mut reopened = RuntimeService::open(&path, &setup, 8).unwrap();
    assert!(reopened.code_pending());
    assert_eq!(
        reopened.prepare_detached(&setup["inputs"]).err().unwrap(),
        "installed code application pending"
    );
    assert_eq!(reopened.queued(), 1);
}

#[cfg(feature = "native-engine")]
#[test]
fn detached_preguest_boundary_change_refuses_without_guest_and_preserves_publication() {
    struct NoEntry;
    impl Engine for NoEntry {
        fn execute(&mut self, _: &Value, _: &mut StepHost) -> Result<EngineReport> {
            panic!("changed boundary must refuse BEFORE guest entry")
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.wal");
    let setup = setup();
    let mut original = service(&path, &setup, 8);
    prepared(&mut original, &setup);
    original.manage_executing = true;
    let run = original
        .prepare_detached(&setup["inputs"])
        .unwrap()
        .unwrap();
    // Models a real separately staged terminal adapter inbox publication
    // between unlocked native admission and its preguest WAL fence.
    let mut changed = original.state.clone();
    RuntimeService::receiver_stage(&mut changed, &inbox(&setup, 90, 900)).unwrap();
    original.commit_receiver(changed).unwrap();
    let shared = std::sync::Arc::new(std::sync::Mutex::new(original));
    let error =
        RuntimeService::execute_detached(&shared, run, &mut NoEntry, &|f| f(), &|_, _| Ok(()))
            .unwrap_err();
    assert_eq!(error, "detached attempt reservation changed");
    let mut locked = shared.lock().unwrap();
    assert!(locked.state.runtime.unresolved_attempt.is_none());
    assert!(locked.records().is_empty());
    assert!(
        locked.detached_execution,
        "caller retains engine/reservation custody until atomic restore"
    );
    assert_eq!(
        locked.state.staged_boundary.as_ref().unwrap().changes.len(),
        1
    );
    locked.detached_execution = false;
    locked.manage_executing = false;
    drop(locked);
    drop(shared);
    let reopened = RuntimeService::open(&path, &setup, 8).unwrap();
    assert_eq!(
        crate::boundary::inbox_with_profile(
            &reopened.receiver_snapshot().files,
            reopened.contract_profile()
        )
        .unwrap()
        .len(),
        1
    );
    assert_eq!(
        reopened.queued(),
        2,
        "old selected wake and separately committed new wake survive"
    );
}

#[cfg(feature = "native-engine")]
#[test]
fn detached_live_gate_refuses_before_fence_and_custody_is_released_only_by_caller() {
    struct NoEntry;
    impl Engine for NoEntry {
        fn execute(&mut self, _: &Value, _: &mut StepHost) -> Result<EngineReport> {
            panic!("fresh authority refused");
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let setup = setup();
    let mut original = service(&dir.path().join("state.wal"), &setup, 8);
    prepared(&mut original, &setup);
    original.manage_executing = true;
    let run = original
        .prepare_detached(&setup["inputs"])
        .unwrap()
        .unwrap();
    let shared = std::sync::Arc::new(std::sync::Mutex::new(original));
    let called = std::cell::Cell::new(false);
    assert_eq!(
        RuntimeService::execute_detached(&shared, run, &mut NoEntry, &|f| f(), &|locked, _| {
            assert!(locked.detached_execution);
            called.set(true);
            Err("permission_denied".into())
        })
        .unwrap_err(),
        "permission_denied"
    );
    assert!(called.get());
    let mut locked = shared.lock().unwrap();
    assert!(locked.state.runtime.unresolved_attempt.is_none());
    assert!(locked.detached_execution);
    assert!(locked.receiver_pending().is_none());
    assert!(
        locked.prepare_detached(&setup["inputs"]).is_err(),
        "no second attempt before original caller's atomic restore"
    );
    assert!(locked.records().is_empty());
}

#[test]
fn prepared_step_revocation_and_cancel_retire_source_reservations_atomically() {
    for cancel in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.wal");
        let setup = setup();
        let mut original = service(&path, &setup, 8);
        let step = prepared(&mut original, &setup);
        drop(original);
        let mut reopened = RuntimeService::open(&path, &setup, 8).unwrap();
        let id = step["correlation_id"].as_str().unwrap();
        if cancel {
            reopened
                .receiver_cancel(id, step["context"]["actor"].as_str().unwrap(), None)
                .unwrap();
        } else {
            reopened
                .receiver_apply(id, &|| Err("permission_denied".into()))
                .unwrap();
        }
        assert!(reopened.state.receiver.active_step.is_none());
        assert_eq!(reopened.state.receiver.retired_wakes.len(), 1);
        assert_eq!(reopened.queued(), 0);
        drop(reopened);
        let reopened = RuntimeService::open(&path, &setup, 8).unwrap();
        assert_eq!(reopened.receiver_pending_len(), 0);
        assert_eq!(reopened.state.runtime.next_source_seq, 1);
        assert_eq!(
            reopened.state.receiver.operations[id].receipt["state"],
            if cancel { "cancelled" } else { "failed" }
        );
    }
}

#[cfg(feature = "native-engine")]
#[test]
fn integration_live_and_full_recovery_audit_use_pre_step_snapshot() {
    struct Lost;
    impl Engine for Lost {
        fn execute(&mut self, _: &Value, _: &mut StepHost) -> Result<EngineReport> {
            Err("observation withheld".into())
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let setup = setup();
    let mut original = service(&dir.path().join("prestate.wal"), &setup, 8);
    let step = prepared(&mut original, &setup);
    let before = original.state.runtime.files.tree_hash().unwrap();
    let mut inputs = setup["inputs"].clone();
    inputs["events"] = json!([original.state.router.events().next().unwrap().clone()]);
    original.manage_executing = true;
    assert!(original.run_next(&inputs, &mut Lost).is_err());
    let mut observer = original.state.runtime.clone();
    observer.unresolved_attempt = None;
    let mut script = setup["guest_script"].clone();
    script["writes"] = json!({"/data/integration-prestate":hex::encode("changed")});
    let record = observer
        .step(&inputs, &mut MockEngine::new(script))
        .unwrap()["journal"]
        .clone();
    let after = observer.files.tree_hash().unwrap();
    assert_ne!(before, after, "a no-op cannot detect successor-as-prestate");
    let full =
        RuntimeService::reconcile_attempt(&original.state, original.records(), &record).unwrap();
    assert_eq!(original.state.runtime.files.tree_hash().unwrap(), before);
    assert!(original.state.runtime.unresolved_attempt.is_some());
    original.recover_detached_attempt(&record).unwrap();
    let live = &original.state;
    assert_eq!(
        serde_json::to_value(live).unwrap(),
        serde_json::to_value(&full).unwrap()
    );
    for next in [live, &full] {
        let audit = next.receiver.audit.last().unwrap();
        assert_eq!(audit["operation_id"], step["correlation_id"]);
        assert_eq!(audit["before_hash"], before);
        assert_eq!(audit["after_hash"], after);
    }
}

#[test]
fn manage_step_audit_keeps_tree_identity_on_completion_and_recovery() {
    struct Lost;
    impl Engine for Lost {
        fn execute(&mut self, _: &Value, _: &mut StepHost) -> Result<EngineReport> {
            Err("observation withheld".into())
        }
    }
    for recover in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.wal");
        let setup = setup();
        let mut original = service(&path, &setup, 8);
        let step = prepared(&mut original, &setup);
        let before = original.state.runtime.files.tree_hash().unwrap();
        let mut observer = original.state.runtime.clone();
        let event = original.state.router.events().next().unwrap().clone();
        let mut inputs = setup["inputs"].clone();
        inputs["events"] = json!([event]);
        original.manage_executing = true;
        let record = if recover {
            assert!(original.run_next(&inputs, &mut Lost).is_err());
            drop(original);
            original = RuntimeService::open(&path, &setup, 8).unwrap();
            let observed = observer
                .step(&inputs, &mut MockEngine::new(setup["guest_script"].clone()))
                .unwrap();
            original.recover_attempt(&observed["journal"]).unwrap();
            observed["journal"].clone()
        } else {
            original
                .run_next(&inputs, &mut MockEngine::new(setup["guest_script"].clone()))
                .unwrap()
                .unwrap()["journal"]
                .clone()
        };
        let after = original.state.runtime.files.tree_hash().unwrap();
        assert_eq!(record["before_hash"], before);
        assert_eq!(record["output_hash"], after);
        let audit = original.state.receiver.audit.last().unwrap();
        assert_eq!(audit["operation_id"], step["correlation_id"]);
        assert_eq!(audit["before_hash"], before);
        assert_eq!(audit["after_hash"], after);
        assert_eq!(audit["outcome"], "applied");
        drop(original);
        let reopened = RuntimeService::open(&path, &setup, 8).unwrap();
        assert_eq!(
            reopened.state.receiver.audit.last().unwrap()["after_hash"],
            after
        );
        assert_eq!(reopened.records()[0]["output_hash"], record["output_hash"]);
    }
}

#[test]
fn unresolved_step_cannot_cancel_and_reconciliation_finishes_original_receipt() {
    struct Lost;
    impl Engine for Lost {
        fn execute(&mut self, _: &Value, _: &mut StepHost) -> Result<EngineReport> {
            Err("original worker observation withheld".into())
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.wal");
    let setup = setup();
    let mut original = service(&path, &setup, 8);
    let step = prepared(&mut original, &setup);
    let mut observer = original.state.runtime.clone();
    let event = original.state.router.events().next().unwrap().clone();
    let mut inputs = setup["inputs"].clone();
    inputs["events"] = json!([event]);
    original.manage_executing = true;
    assert!(original.run_next(&inputs, &mut Lost).is_err());
    original.manage_executing = false;
    let id = step["correlation_id"].as_str().unwrap();
    drop(original);
    let mut reopened = RuntimeService::open(&path, &setup, 8).unwrap();
    let stop_id = "ab".repeat(16);
    let intent = "cd".repeat(32);
    let scope = crate::execution::managed::ReceiptScope {
        actor: step["context"]["actor"].as_str().unwrap().into(),
        ticket: None,
        method: "hub.stop".into(),
    };
    assert_eq!(
        reopened
            .managed_operation(&stop_id, &intent, false, 0, &scope)
            .unwrap()["state"],
        "queued"
    );
    drop(reopened);
    let mut reopened = RuntimeService::open(&path, &setup, 8).unwrap();
    assert!(!reopened.managed_running());
    assert_eq!(
        reopened
            .managed_operation_receipt(&stop_id, &intent)
            .unwrap()
            .unwrap()["state"],
        "queued"
    );
    assert_eq!(
        reopened
            .receiver_cancel(id, step["context"]["actor"].as_str().unwrap(), None)
            .unwrap_err(),
        "conflict"
    );
    assert_eq!(
        reopened
            .receiver_apply(id, &|| Err("permission_denied".into()))
            .unwrap_err(),
        "unavailable"
    );
    let observed = observer
        .step(&inputs, &mut MockEngine::new(setup["guest_script"].clone()))
        .unwrap();
    reopened.recover_attempt(&observed["journal"]).unwrap();
    assert_eq!(
        reopened
            .managed_operation_receipt(&stop_id, &intent)
            .unwrap()
            .unwrap()["state"],
        "applied"
    );
    assert!(reopened.state.receiver.active_step.is_none());
    assert_eq!(reopened.receiver_pending_len(), 0);
    assert_eq!(reopened.receiver_admit(&step).unwrap()["state"], "applied");
    let response = reopened.receiver_step_result(id).unwrap();
    drop(reopened);
    let reopened = RuntimeService::open(&path, &setup, 8).unwrap();
    assert_eq!(reopened.records().len(), 1);
    assert_eq!(reopened.receiver_step_result(id).unwrap(), response);
    assert_eq!(reopened.queued(), 0);
}
#[cfg(feature = "native-engine")]
#[test]
fn database_receiver_pending_code_stays_queued_across_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.wal");
    let setup = setup();
    let mut original = service(&path, &setup, 8);
    let step = prepared(&mut original, &setup);
    let id = step["correlation_id"].as_str().unwrap();
    original.manage_executing = false;
    original.fence_code(true).unwrap();
    let schedule = crate::NativeSchedule {
        trace_id: "5".repeat(32),
        seed: 1,
        runtime_bytes: 8_388_608,
        stack_bytes: 65_536,
    };
    assert!(
        original
            .receiver_prepare_database_step(id, &schedule, &[], &|| Ok(()))
            .unwrap()
            .is_none()
    );
    assert_eq!(original.receiver_admit(&step).unwrap()["state"], "queued");
    assert!(original.records().is_empty());
    drop(original);
    let mut reopened = RuntimeService::open(&path, &setup, 8).unwrap();
    assert!(reopened.code_pending());
    assert!(
        reopened
            .receiver_prepare_database_step(id, &schedule, &[], &|| Ok(()))
            .unwrap()
            .is_none()
    );
    assert_eq!(reopened.receiver_admit(&step).unwrap()["state"], "queued");
    reopened.fence_code(false).unwrap();
    assert!(
        reopened
            .receiver_prepare_database_step(id, &schedule, &[], &|| Ok(()))
            .unwrap()
            .is_some()
    );
    assert!(
        reopened.records().is_empty(),
        "preparation never executes a guest"
    );
}

#[cfg(feature = "native-engine")]
#[test]
fn database_receiver_preentry_denial_retires_original_and_unblocks_next() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.wal");
    let setup = setup();
    let mut original = service(&path, &setup, 8);
    let step = prepared(&mut original, &setup);
    let id = step["correlation_id"].as_str().unwrap();
    original.manage_executing = false;
    let pause = request(&setup, "manage.pause", 52, json!({}));
    original.receiver_admit(&pause).unwrap();
    original.receiver_database_denied(id).unwrap();
    assert_eq!(original.receiver_admit(&step).unwrap()["state"], "failed");
    assert_eq!(
        original.receiver_admit(&step).unwrap()["error"]["code"],
        "permission_denied"
    );
    assert_eq!(original.receiver_pending().unwrap(), pause);
    assert!(
        original.records().is_empty(),
        "no guest entry on revoked admission"
    );
    drop(original);
    let mut reopened = RuntimeService::open(&path, &setup, 8).unwrap();
    reopened
        .receiver_apply(pause["correlation_id"].as_str().unwrap(), &|| Ok(()))
        .unwrap();
    assert_eq!(reopened.receiver_admit(&pause).unwrap()["state"], "applied");
    assert!(reopened.receiver_pending().is_none());
    assert!(reopened.records().is_empty());
}
#[cfg(feature = "native-engine")]
#[test]
fn database_receiver_incompatible_entry_authority_refuses_without_stranding_queue() {
    struct SeparateAuthority;
    impl crate::RuntimeEntryAuthority for SeparateAuthority {
        fn with_current(&self, _: &str, _: &mut crate::RuntimeEntryApply<'_>) -> Result<()> {
            panic!("receiver must not bypass or invoke the separately bound provider");
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.wal");
    let setup = setup();
    let mut original = service(&path, &setup, 8);
    let step = prepared(&mut original, &setup);
    let id = step["correlation_id"].as_str().unwrap();
    original.manage_executing = false;
    original
        .bind_entry_authority(std::sync::Arc::new(SeparateAuthority))
        .unwrap();
    let pause = request(&setup, "manage.pause", 52, json!({}));
    original.receiver_admit(&pause).unwrap();
    let schedule = crate::NativeSchedule {
        trace_id: "5".repeat(32),
        seed: 1,
        runtime_bytes: 8_388_608,
        stack_bytes: 65_536,
    };
    assert!(
        original
            .receiver_prepare_database_step(id, &schedule, &[], &|| Ok(()))
            .is_err()
    );
    assert_eq!(original.receiver_admit(&step).unwrap()["state"], "failed");
    assert_eq!(original.receiver_pending().unwrap(), pause);
    original
        .receiver_apply(pause["correlation_id"].as_str().unwrap(), &|| Ok(()))
        .unwrap();
    assert!(original.records().is_empty());
    assert!(
        original.entry_authority.is_some(),
        "refusal must not remove provider"
    );
}
