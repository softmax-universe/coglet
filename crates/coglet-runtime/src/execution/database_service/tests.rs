use super::*;

/// Unit-level journal fixture, not an engine/DB integration claim.
fn decision_with_staged(
    staged: bool,
) -> (tempfile::TempDir, DurableStore, StepId, Vec<u8>, Vec<u8>) {
    decision_fixture(staged, false)
}

/// `logging` makes the step append "hello" to /logs/stdout; the prepared
/// artifacts then carry the ordered stream exactly as `run_next_database`
/// builds them.
fn decision_fixture(
    staged: bool,
    logging: bool,
) -> (tempfile::TempDir, DurableStore, StepId, Vec<u8>, Vec<u8>) {
    let cases: Value =
        serde_json::from_str(include_str!("../../../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    let dir = tempfile::tempdir().unwrap();
    let mut service = RuntimeService::open(&dir.path().join("journal.wal"), &setup, 4).unwrap();
    service
        .enqueue(setup["inputs"]["events"][0].clone())
        .unwrap();
    if staged {
        let change = json!({"actor":format!("hub:{}", "a".repeat(64)),"audit_id":"0".repeat(32),"ticket":null,"method":"manage.write","target":setup["manifest"]["id"],"path":"/data/repeated","before":null,"after":null});
        let mut runtime = service.state.runtime.clone();
        runtime
            .apply_boundary_changes(std::slice::from_ref(&change))
            .unwrap();
        setup["inputs"]["boundary"] = json!([change.clone()]);
        service.state.staged_boundary = Some(StagedBoundary {
            changes: vec![change],
            runtime,
        });
    }
    let (inputs, events, mut next) = service.begin_attempt(&setup["inputs"]).unwrap().unwrap();
    struct Observation(bool);
    impl Engine for Observation {
        fn execute(&mut self, _: &Value, host: &mut StepHost) -> Result<EngineReport> {
            if self.0 {
                host.guest_write("/logs/stdout", b"hello")?;
            }
            Ok(EngineReport {
                usage: json!({"compute":0,"host_bytes":0,"memory_pages":0,"wall_time_us":0}),
                failure: None,
            })
        }
        fn database_observation(&mut self, _: bool) -> Result<Option<DatabaseObservation>> {
            Ok(Some(DatabaseObservation {
                calls: vec![],
                db_before: 0,
                db_after: 0,
                schema_version: 1,
                catalog_hash: "0".repeat(64),
            }))
        }
    }
    let mut engine = Observation(logging);
    let mut attempt = DurableAttempt {
        engine: &mut engine,
        store: &mut service.store,
        before: &service.state,
        work_origin: next.work_attempt_origin.clone(),
        entered: None,
        authorized: None,
    };
    let result = next.runtime.step(&inputs, &mut attempt).unwrap();
    RuntimeService::consume_attempt(&mut next, &events, &result, &service.state.runtime.files)
        .unwrap();
    let raw = hex::decode(result["record_raw"].as_str().unwrap()).unwrap();
    let logs = RuntimeService::take_step_logs(&mut next.runtime).unwrap();
    let mut prepared = serde_json::to_value(next).unwrap();
    if !logs.is_empty() {
        prepared["log_stream"] = Value::String(String::from_utf8(logs.bytes).unwrap());
    }
    let artifacts = cbor(&prepared).unwrap();
    let id = StepId {
        trace_id: inputs["trace_id"].as_str().unwrap().into(),
        coglet: inputs["coglet"].as_str().unwrap().into(),
        step: inputs["step"].as_u64().unwrap(),
    };
    (dir, service.store, id, raw, artifacts)
}

const HELLO_LINE: &[u8] =
    b"{\"file_offset\":0,\"hex\":\"68656c6c6f\",\"path\":\"/logs/stdout\"}\n";

#[test]
fn crash_publish_takes_ordered_logs_from_exact_artifacts_not_ambient_staging() {
    let (dir, store, id, record, artifacts) = decision_fixture(false, true);
    // The crash: every in-memory slot is gone; only the WAL fence and the
    // prepared artifacts (decision custody) survive.
    drop(store);
    let wal = dir.path().join("journal.wal");
    let mut store = DurableStore::open(&wal).unwrap();
    assert_eq!(store.log_highwater(), 0);
    WalJournal {
        store: &mut store,
        gate: None,
    }
    .publish_committed(&id, &record, &artifacts)
    .unwrap();
    assert_eq!(store.log_read(0, 1 << 20).unwrap(), HELLO_LINE);
    assert_eq!(
        store.database_artifacts_hash(0),
        Some(digest(&artifacts).as_str())
    );
    drop(store);
    let store = DurableStore::open(&wal).unwrap();
    assert_eq!(store.log_read(0, 1 << 20).unwrap(), HELLO_LINE);
}

#[test]
fn prepared_log_stream_must_byte_match_derived_output_or_nothing_publishes() {
    let (dir, store, id, record, artifacts) = decision_fixture(false, true);
    drop(store);
    let wal = dir.path().join("journal.wal");
    let mut store = DurableStore::open(&wal).unwrap();
    let before = std::fs::metadata(&wal).unwrap().len();
    let decoded: Value = coglet_types::decode_profile(&artifacts)
        .unwrap()
        .deserialized()
        .unwrap();
    let mut forged = |edit: &dyn Fn(&mut Value)| {
        let mut value = decoded.clone();
        edit(&mut value);
        WalJournal {
            store: &mut store,
            gate: None,
        }
        .publish_committed(&id, &record, &cbor(&value).unwrap())
        .unwrap_err()
    };
    // Same length, different bytes than the derived output holds.
    let error = forged(&|v| {
        let text = v["log_stream"]
            .as_str()
            .unwrap()
            .replace("68656c6c6f", "6a656c6c6f");
        v["log_stream"] = json!(text);
    });
    assert!(error.contains("does not account"), "{error}");
    // Growth with the stream dropped from the artifacts.
    let error = forged(&|v| {
        v.as_object_mut().unwrap().remove("log_stream");
    });
    assert!(error.contains("does not account"), "{error}");
    // A stream that is not canonical JSONL.
    let error = forged(&|v| v["log_stream"] = json!("{}\n"));
    assert!(!error.is_empty());
    let error = forged(&|v| v["log_stream"] = json!(""));
    assert!(error.contains("invalid prepared log stream"), "{error}");
    assert_eq!(std::fs::metadata(&wal).unwrap().len(), before);
    assert_eq!(store.records().len(), 0);
    assert_eq!(store.log_highwater(), 0);
    WalJournal {
        store: &mut store,
        gate: None,
    }
    .publish_committed(&id, &record, &artifacts)
    .unwrap();
    assert_eq!(store.log_read(0, 1 << 20).unwrap(), HELLO_LINE);
}

#[test]
fn committed_duplicate_requires_exact_artifacts_across_wal_reopen() {
    let (dir, mut store, id, record, artifacts) = decision_with_staged(false);
    {
        let mut journal = WalJournal {
            store: &mut store,
            gate: None,
        };
        journal.publish_committed(&id, &record, &artifacts).unwrap();
        journal.publish_committed(&id, &record, &artifacts).unwrap();
        let mut changed = artifacts.clone();
        changed.push(0);
        assert!(
            journal
                .publish_committed(&id, &record, &changed)
                .unwrap_err()
                .contains("conflicting")
        );
    }
    assert_eq!(store.records().len(), 1);
    assert_eq!(
        store.database_artifacts_hash(0),
        Some(digest(&artifacts).as_str())
    );
    drop(store);
    let mut store = DurableStore::open(&dir.path().join("journal.wal")).unwrap();
    let before = store.state().cloned();
    let mut journal = WalJournal {
        store: &mut store,
        gate: None,
    };
    journal.publish_committed(&id, &record, &artifacts).unwrap();
    let mut changed: Value = coglet_types::decode_profile(&artifacts)
        .unwrap()
        .deserialized()
        .unwrap();
    changed["surface_epochs"] = json!({"different":99});
    assert!(
        journal
            .publish_committed(&id, &record, &cbor(&changed).unwrap())
            .unwrap_err()
            .contains("conflicting")
    );
    assert_eq!(store.records().len(), 1);
    assert_eq!(store.state().cloned(), before);
}

#[test]
fn exact_fenced_staged_count_preserves_identical_post_fence_append() {
    let (dir, mut store, id, record, artifacts) = decision_with_staged(true);
    let mut current = store.state().unwrap().clone();
    assert_eq!(current["fenced_staged_prefix"], 1);
    let duplicate = current["staged_boundary"]["changes"][0].clone();
    current["staged_boundary"]["changes"]
        .as_array_mut()
        .unwrap()
        .push(duplicate.clone());
    store.commit(&current, None).unwrap();
    drop(store);
    let mut store = DurableStore::open(&dir.path().join("journal.wal")).unwrap();
    WalJournal {
        store: &mut store,
        gate: None,
    }
    .publish_committed(&id, &record, &artifacts)
    .unwrap();
    assert_eq!(
        store.state().unwrap()["staged_boundary"]["changes"],
        json!([duplicate])
    );
    assert!(store.state().unwrap().get("fenced_staged_prefix").is_none());
}

#[test]
fn recovery_abort_preserves_identical_post_fence_boundary() {
    let (dir, mut store, id, record, _) = decision_with_staged(true);
    let mut current = store.state().unwrap().clone();
    let duplicate = current["staged_boundary"]["changes"][0].clone();
    current["staged_boundary"]["changes"]
        .as_array_mut()
        .unwrap()
        .push(duplicate.clone());
    store.commit(&current, None).unwrap();
    drop(store);
    let mut store = DurableStore::open(&dir.path().join("journal.wal")).unwrap();
    let abort = coglet_db::recovery_abort_record(&record).unwrap();
    WalJournal {
        store: &mut store,
        gate: None,
    }
    .publish_abort(&id, &abort)
    .unwrap();
    assert_eq!(
        store.state().unwrap()["staged_boundary"]["changes"],
        json!([duplicate])
    );
    assert_eq!(store.records()[0]["failure"]["kind"], "db_recovery_abort");
}

#[test]
fn legacy_committed_frame_without_artifact_receipt_refuses_duplicate() {
    let (dir, mut store, id, record, artifacts) = decision_with_staged(false);
    store.commit_database(&json!({}), &record).unwrap();
    drop(store);
    let mut store = DurableStore::open(&dir.path().join("journal.wal")).unwrap();
    assert_eq!(store.database_artifacts_hash(0), None);
    assert!(
        WalJournal {
            store: &mut store,
            gate: None
        }
        .publish_committed(&id, &record, &artifacts)
        .unwrap_err()
        .contains("conflicting")
    );
    assert_eq!(store.records().len(), 1);
}

#[test]
fn missing_or_invalid_fenced_staged_receipt_refuses_publication() {
    for receipt in [None, Some(json!(2))] {
        let (_dir, mut store, id, record, artifacts) = decision_with_staged(true);
        let mut current = store.state().unwrap().clone();
        match receipt {
            Some(value) => current["fenced_staged_prefix"] = value,
            None => {
                current
                    .as_object_mut()
                    .unwrap()
                    .remove("fenced_staged_prefix");
            }
        }
        store.commit(&current, None).unwrap();
        assert!(
            WalJournal {
                store: &mut store,
                gate: None
            }
            .publish_committed(&id, &record, &artifacts)
            .unwrap_err()
            .contains("staged prefix")
        );
        assert!(store.records().is_empty());
        assert_eq!(store.state(), Some(&current));
    }
}

#[cfg(feature = "private-ownership-foundation")]
#[test]
fn committed_private_provenance_survives_without_restoring_prepared_authority() {
    // Journal metadata unit fixture; real admission/WAMR coverage lives in
    // private_store_database_tests. Later revocation must win over artifacts.
    let (_dir, mut store, id, record, artifacts) = decision_with_staged(false);
    let source = format!("surface:{}", "b".repeat(64));
    let mut prepared: Value = coglet_types::decode_profile(&artifacts)
        .unwrap()
        .deserialized()
        .unwrap();
    let provenance = json!({"sources":[{"source":source,"owner":id.coglet,
        "ownership_epoch":1,"kind":"media.intent"}],"tainted":false,"hashes":[]});
    prepared["private_step_provenance"] = json!({id.step.to_string():provenance});
    prepared["private_bindings"] = json!({source.clone():{"epoch":1,"export_revision":1,
        "role":{"role":"owner","kinds":["media.intent"],"actors":["alice"]}}});
    let mut current = store.state().unwrap().clone();
    current["private_bindings"] =
        json!({source:{"epoch":2,"export_revision":7,"role":{"role":"revoked"}}});
    store.commit(&current, None).unwrap();
    let artifacts = cbor(&prepared).unwrap();
    for _ in 0..2 {
        WalJournal {
            store: &mut store,
            gate: None,
        }
        .publish_committed(&id, &record, &artifacts)
        .unwrap();
        assert_eq!(
            store.state().unwrap()["private_bindings"],
            current["private_bindings"]
        );
        assert_eq!(
            store.state().unwrap()["private_step_provenance"][id.step.to_string()],
            provenance
        );
        assert_eq!(store.records().len(), 1);
    }
}

#[test]
fn committed_publication_preserves_surface_epochs_and_heard_pending() {
    let (_dir, mut store, id, record, artifacts) = decision_with_staged(false);
    let mut current = store.state().unwrap().clone();
    current["surface_epochs"] = json!({"surface:test":42});
    current["heard_pending"] = json!({"pending":{"surface":"surface:test","epoch":42,"item":"item","played":8,"stopped":false,"expires":1000}});
    store.commit(&current, None).unwrap();
    WalJournal {
        store: &mut store,
        gate: None,
    }
    .publish_committed(&id, &record, &artifacts)
    .unwrap();
    for field in ["surface_epochs", "heard_pending"] {
        assert_eq!(store.state().unwrap()[field], current[field]);
    }
}
