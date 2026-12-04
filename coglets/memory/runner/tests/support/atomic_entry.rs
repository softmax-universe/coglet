use super::*;
use coglet_memory_runner::{ActorWriteInput, preparation::Preparation};

fn plan(f: &Fixture, second_generation: u64) -> QueryPlan {
    let writes = [1, second_generation]
        .into_iter()
        .enumerate()
        .map(|(n, generation)| {
            let mut record = f.records[0].clone();
            record.id = format!("atomic-note-{n}");
            record.text = format!("synthetic atomic blue moon {n}");
            record.provenance.origin = Origin::Local;
            ActorWriteInput {
                write: LocalWriteInput {
                    id: if n == 0 {
                        "cd".repeat(16)
                    } else {
                        "ef".repeat(16)
                    },
                    record,
                    expected_revision: None,
                },
                grant_generation: generation,
            }
        })
        .collect();
    QueryPlan::prepare_actor(
        &f.template,
        &Index::build(1, f.records.clone()).unwrap(),
        &"ab".repeat(16),
        90,
        "blue moon",
        8,
        &digest(&f.wasm),
        writes,
    )
    .unwrap()
}

#[test]
fn compiled_actor_atomic_entry_rolls_back_batch_and_preserves_live_reopen_replay() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    for mode in ["second-denied", "second-audit", "seed-mismatch", "success"] {
        let f = Fixture::new();
        f.actor_seed();
        f.store()
            .memory_provision_grant(&f.write_grant(), Some(10))
            .unwrap();
        if mode == "second-audit" {
            f.db().execute_batch("CREATE TRIGGER fail_second BEFORE INSERT ON audit WHEN json_extract(NEW.record,'$.method')='memory.write.actor.admit' AND json_extract(NEW.record,'$.operation_id')='efefefefefefefefefefefefefefefef' BEGIN SELECT RAISE(ABORT,'injected second write failure'); END").unwrap();
        }
        let mut p = plan(&f, if mode == "second-denied" { 2 } else { 1 });
        if mode == "seed-mismatch" {
            let mut records = f.records.clone();
            records[0].text = "forged imported blue moon".into();
            p = QueryPlan::prepare_actor(
                &f.template,
                &Index::build(1, records).unwrap(),
                &"ab".repeat(16),
                90,
                "blue moon",
                8,
                &digest(&f.wasm),
                vec![],
            )
            .unwrap();
        }
        let result = Runner::create_actor_atomic(f.store(), &f.wal(), &f.w, p, || Some(11));
        if mode != "success" {
            assert!(result.is_err(), "{mode}");
            assert!(!f.wal().exists());
            for table in [
                "scoped_memory_writes",
                "scoped_memory_intents",
                "scoped_memory_capsule_commands_v1",
                "scoped_memory_capsule_prepared_v1",
                "scoped_memory_actor_sessions_v1",
                "scoped_memory_runtime",
            ] {
                assert_eq!(
                    f.db()
                        .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r
                            .get::<_, i64>(0))
                        .unwrap(),
                    0,
                    "{mode}: {table}"
                );
            }
            continue;
        }
        let (mut runner, preparation) = result.unwrap();
        assert_eq!(runner.write_receipts().len(), 2);
        let body: Value = serde_json::from_slice(preparation.bytes()).unwrap();
        let intent = serde_json::from_value(body["intent"].clone()).unwrap();
        let stored = f
            .store()
            .memory_capsule_read_prepared(&f.w, &intent, preparation.pin().configuration(), || {
                Some(11)
            })
            .unwrap();
        assert_eq!(stored.as_bytes(), preparation.bytes());
        let command = f
            .store()
            .memory_capsule_read(&f.w, &intent, || Some(11))
            .unwrap();
        let envelope: Value = serde_json::from_slice(command.as_bytes()).unwrap();
        assert_eq!(envelope["version"], 1);
        assert_ne!(
            envelope["original_finite_intent"]["command_digest"],
            body["intent"]["command_digest"]
        );
        assert_eq!(digest(command.as_bytes()), body["intent"]["command_digest"]);
        let output = runner.query_actor(&f.w, || Some(12)).unwrap();
        assert_eq!(output.len(), 3);
        assert_eq!(runner.query_actor(&f.w, || Some(13)).unwrap(), output);
        drop(runner);
        let before = std::fs::read(f.wal()).unwrap();
        let (p, receipts) = Preparation::decode(stored.as_bytes(), preparation.pin()).unwrap();
        let mut runner = Runner::reopen_actor(f.store(), &f.wal(), &f.w, p, || Some(15)).unwrap();
        assert_eq!(runner.write_receipts(), receipts);
        assert_eq!(runner.query_actor(&f.w, || Some(16)).unwrap(), output);
        assert_eq!(runner.query_actor(&f.w, || Some(17)).unwrap(), output);
        drop(runner);
        assert_eq!(std::fs::read(f.wal()).unwrap(), before);
        // Exact atomic-admission retry after completed reopen returns unchanged
        // receipts and never renews the ID or transitions/adopts WAL custody.
        let session_body: String = f
            .db()
            .query_row(
                "SELECT body FROM scoped_memory_actor_sessions_v1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let session_json: Value = serde_json::from_str(&session_body).unwrap();
        let session = serde_json::from_value(session_json["session"].clone()).unwrap();
        let writes: Vec<coglet_hub::memory_boundary::ActorWrite> = receipts
            .iter()
            .map(|r| coglet_hub::memory_boundary::ActorWrite {
                id: r.id.clone(),
                record: r.record.clone(),
                expected_revision: r.expected_revision,
                grant_generation: r.grant_generation,
            })
            .collect();
        let imported = vec![Record {
            id: f.records[0].id.clone(),
            revision: 1,
            source: f.source.clone(),
            text_digest: digest(f.records[0].text.as_bytes()),
        }];
        let dependencies: Vec<SourceBinding> =
            serde_json::from_value(envelope["dependencies"].clone()).unwrap();
        assert_eq!(
            f.store()
                .memory_actor_session_admit_records(
                    &f.w,
                    &intent,
                    &session,
                    command.as_bytes(),
                    &writes,
                    &imported,
                    &dependencies,
                    Some(18)
                )
                .unwrap(),
            receipts
        );
        assert_eq!(std::fs::read(f.wal()).unwrap(), before);
        let wal = DurableStore::open(&f.wal()).unwrap();
        assert_eq!(wal.records().len(), 1);
        let setup = wal.state().unwrap()["runtime"]["initial_setup"].clone();
        let mut replay = Runtime::from_fixture(&setup).unwrap();
        let mut engine = NativeEngine::new(
            f.wasm.clone(),
            &setup["manifest"]["budgets"],
            32000000,
            262144,
        )
        .unwrap();
        let hashes = replay.replay(wal.records(), &mut engine).unwrap();
        assert_eq!(
            hashes,
            vec![
                wal.records()[0]["output_hash"]
                    .as_str()
                    .unwrap()
                    .to_string()
            ]
        );
        drop(engine);
        drop(wal);
        // The original command expires at90 while BOTH scoped grants remain
        // live until100. Prove current Query and Write authority independently
        // so this negative isolates the old command deadline, not grant expiry.
        f.store()
            .memory_append_dependencies(&f.w, &Purpose::Query, &[], Some(95))
            .unwrap();
        // Dependency observation is Query-only. Original actor-write receipt
        // retries independently recheck the current Write grant instead.
        for (write, receipt) in writes.iter().zip(&receipts) {
            assert_eq!(
                f.store()
                    .memory_actor_write_admit(&f.w, write, Some(95))
                    .unwrap(),
                *receipt
            );
        }
        let (p, _) = Preparation::decode(stored.as_bytes(), preparation.pin()).unwrap();
        assert!(Runner::reopen_actor(f.store(), &f.wal(), &f.w, p, || Some(95)).is_err());
        assert_eq!(std::fs::read(f.wal()).unwrap(), before);
    }
}
