//! Predecessor ledger decoding controls. These seed the actual old serialized
//! shape, never rewrite original requests or assert new admission of old names.
use super::*;

#[test]
fn predecessor_unknown_step_retains_original_attempt_and_audit_hashes() {
    struct Lost;
    impl Engine for Lost {
        fn execute(&mut self, _: &Value, _: &mut StepHost) -> Result<EngineReport> {
            Err("original observation withheld".into())
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.wal");
    let setup = setup();
    let mut original = service(&path, &setup, 8);
    let step = recovery::prepared(&mut original, &setup);
    let id = step["correlation_id"].as_str().unwrap().to_owned();
    let mut next = original.state.clone();
    let saved = next.receiver.operations.get_mut(&id).unwrap();
    saved.request["method"] = json!("debug.step");
    saved.scope = receiver_scope(&saved.request);
    saved.intent = receiver_intent(&saved.request).unwrap();
    let request = saved.request.clone();
    let mut queue = next
        .router
        .entries()
        .map(|(n, e)| (*n, e.clone()))
        .collect::<Vec<_>>();
    for (_, event) in &mut queue {
        if event["correlation_id"] == id {
            event["kind"] = json!("runtime.debug_step");
        }
    }
    let mut router = serde_json::to_value(&next.router).unwrap();
    router["queue"] = json!(queue);
    next.router = serde_json::from_value(router).unwrap();
    original.commit_receiver(next).unwrap();
    let mut inputs = setup["inputs"].clone();
    inputs["events"] = json!([original.state.router.events().next().unwrap().clone()]);
    let mut observer = original.state.runtime.clone();
    let before = digest(&cbor(&json!(observer.files.files())).unwrap());
    original.manage_executing = true;
    assert!(original.run_next(&inputs, &mut Lost).is_err());
    drop(original);
    let mut recovered = RuntimeService::open(&path, &setup, 8).unwrap();
    assert!(recovered.receiver_pending().is_none());
    assert_eq!(
        recovered
            .receiver_apply(&id, &|| panic!("no authority reentry for unresolved guest"))
            .unwrap_err(),
        "unavailable"
    );
    let record = observer
        .step(&inputs, &mut MockEngine::new(setup["guest_script"].clone()))
        .unwrap()["journal"]
        .clone();
    recovered.recover_attempt(&record).unwrap();
    assert_eq!(recovered.state.receiver.operations[&id].request, request);
    assert_eq!(
        recovered.state.receiver.operations[&id].receipt["state"],
        "applied"
    );
    let audit = recovered.state.receiver.audit.last().unwrap();
    assert_eq!(audit["method"], "debug.step");
    assert_eq!(audit["before_hash"], before);
    assert_eq!(
        audit["after_hash"],
        digest(&cbor(&json!(observer.files.files())).unwrap())
    );
    drop(recovered);
    let recovered = RuntimeService::open(&path, &setup, 8).unwrap();
    assert_eq!(recovered.records(), &[record]);
    assert_eq!(recovered.state.receiver.operations[&id].request, request);
}

#[test]
fn predecessor_receiver_ledgers_reopen_without_rebinding_or_guest_reentry() {
    for method in ["debug.write", "debug.step"] {
        for queued in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("state.wal");
            let setup = setup();
            let mut original = service(&path, &setup, 8);
            let mut req = if method == "debug.write" {
                let mut req = write(&original, &setup, 91, "old queued bytes");
                req["method"] = json!(method);
                req
            } else {
                request(&setup, method, 91, json!({}))
            };
            if method == "debug.write" {
                req["params"]["expected_hash"] = json!(digest(
                    &cbor(&json!(original.receiver_snapshot().files.files())).unwrap()
                ));
            }
            let id = req["correlation_id"].as_str().unwrap().to_owned();
            let scope = receiver_scope(&req);
            let intent = receiver_intent(&req).unwrap();
            let receipt = mutation_receipt(
                &id,
                if queued { "queued" } else { "applied" },
                (!queued).then_some(0),
                None,
            );
            let mut next = original.state.clone();
            next.receiver.operations.insert(
                id.clone(),
                ReceiverOperation {
                    request: req.clone(),
                    intent: intent.clone(),
                    scope: scope.clone(),
                    receipt: receipt.clone(),
                    response: (!queued && method == "debug.step")
                        .then(|| json!({"step":0,"receipt":receipt})),
                },
            );
            if queued {
                next.receiver.pending.push(id.clone());
                if method == "debug.step" {
                    next.receiver.active_step = Some(id.clone());
                    next.runtime.next_source_seq += 1;
                    next.router.enqueue(json!({"source":setup["manifest"]["id"],"kind":"runtime.debug_step","seq":0,
                        "logical_time":0,"payload":{},"correlation_id":id})).unwrap();
                }
            }
            original.commit_receiver(next).unwrap();
            drop(original);
            let mut recovered = RuntimeService::open(&path, &setup, 8).unwrap();
            assert_eq!(recovered.state.receiver.operations[&id].request, req);
            assert_eq!(recovered.state.receiver.operations[&id].scope, scope);
            assert_eq!(recovered.state.receiver.operations[&id].intent, intent);
            assert_eq!(recovered.state.receiver.operations[&id].receipt, receipt);
            assert_eq!(
                recovered.receiver_admit(&req).unwrap_err(),
                "invalid_argument"
            );
            if queued {
                recovered.receiver_apply(&id, &|| Ok(())).unwrap();
                assert_eq!(
                    recovered.state.receiver.operations[&id].receipt["error"]["code"],
                    "permission_denied"
                );
                assert!(recovered.state.receiver.pending.is_empty());
                assert!(recovered.state.router.is_empty());
                assert!(recovered.receiver_read("/data/note.txt", 0, 64).is_err());
                assert_eq!(recovered.state.receiver.operations[&id].request, req);
            }
            assert!(recovered.records().is_empty());
            drop(recovered);
            let recovered = RuntimeService::open(&path, &setup, 8).unwrap();
            assert_eq!(recovered.state.receiver.operations[&id].request, req);
            assert_eq!(recovered.state.receiver.operations[&id].intent, intent);
            if method == "debug.step" && queued {
                assert_eq!(
                    recovered.state.receiver.retired_wakes[0]["kind"],
                    "runtime.debug_step"
                );
            }
        }
    }
}
