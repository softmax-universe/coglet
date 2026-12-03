//! Persistent actor commands: later write/query batches on the SAME exact target
//! custody, executed by the real compiled guest (one runtime epoch per batch).
use super::*;
use coglet_hub::memory_boundary::{ActorWrite, Intent, RuntimePin};
use coglet_memory_runner::{ActorWriteInput, ContinuationRequest};
use std::path::Path;

fn hex32(prefix: &str) -> String {
    prefix.repeat(16)
}

impl Fixture {
    fn reopen0(&self, generation: u64, t: u64) -> anyhow::Result<Runner> {
        Runner::reopen_actor(
            self.store(),
            &self.wal(),
            &self.w,
            self.actor_plan(generation),
            move || Some(t),
        )
    }
    fn epoch_wal(&self, n: u64) -> PathBuf {
        self.root.path().join(format!("runtime.e{n}.wal"))
    }
    fn note(&self, id: &str, revision: u64, text: &str) -> IndexedRecord {
        let mut r = self.records[0].clone();
        r.id = id.into();
        r.revision = revision;
        r.text = text.into();
        r.provenance.origin = Origin::Local;
        r
    }
    fn awrite(
        &self,
        op: &str,
        record: IndexedRecord,
        expected: Option<u64>,
        generation: u64,
    ) -> ActorWriteInput {
        ActorWriteInput {
            write: LocalWriteInput {
                id: hex32(op),
                record,
                expected_revision: expected,
            },
            grant_generation: generation,
        }
    }
    fn creq(&self, id: &str, query: &str, writes: Vec<ActorWriteInput>) -> ContinuationRequest {
        ContinuationRequest {
            id: hex32(id),
            deadline_unix_s: 90,
            query: query.into(),
            limit: 8,
            writes,
        }
    }
    /// Epoch 1: update the epoch-0 note (CAS revision 1 -> 2) and add a new note.
    fn req1(&self) -> ContinuationRequest {
        self.creq(
            "a1",
            "blue",
            vec![
                self.awrite(
                    "c1",
                    self.note("actor-note", 2, "synthetic actor blue moon note updated"),
                    Some(1),
                    1,
                ),
                self.awrite(
                    "c2",
                    self.note("actor-note-2", 1, "synthetic second note blue lagoon"),
                    None,
                    1,
                ),
            ],
        )
    }
    /// Epoch 2: query only; must see state persisted by the guest across epochs.
    fn req2(&self) -> ContinuationRequest {
        self.creq("a2", "lagoon", vec![])
    }
    fn actor_epoch0_done(&self) -> Runner {
        self.actor_seed();
        self.store()
            .memory_provision_grant(&self.write_grant(), Some(10))
            .unwrap();
        let mut r = self.actor_create().unwrap();
        r.query_actor(&self.w, || Some(12)).unwrap();
        r
    }
    fn replay_all(&self, wal: PathBuf, expect_records: usize) {
        let store = DurableStore::open(&wal).unwrap();
        let records = store.records().to_vec();
        let setup = store.state().unwrap()["runtime"]["initial_setup"].clone();
        drop(store);
        assert_eq!(records.len(), expect_records);
        assert!(records[0]["usage"]["compute"].as_u64().unwrap() > 0);
        assert!(records[0]["calls"].as_array().unwrap().is_empty());
        let mut replay = Runtime::from_fixture(&setup).unwrap();
        let mut engine = NativeEngine::new(
            self.wasm.clone(),
            &setup["manifest"]["budgets"],
            32000000,
            262144,
        )
        .unwrap();
        let hashes = replay.replay(&records, &mut engine).unwrap();
        assert_eq!(hashes[0], records[0]["output_hash"]);
    }
}
fn ids(v: &[coglet_memory_runner::LocalRecord]) -> Vec<(String, u64)> {
    v.iter().map(|r| (r.id.clone(), r.revision)).collect()
}

#[test]
fn compiled_actor_persistent_commands_share_custody_reopen_and_replay() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    let r0 = f.actor_epoch0_done();
    assert_eq!(r0.epoch(), 0);
    assert_eq!(r0.write_receipts().len(), 1);
    let receipt0 = r0.write_receipts()[0].clone();
    assert_eq!(receipt0.id, hex32("cd"));

    // Batch 2: CAS update of the old note + a brand-new note, then a query.
    let mut r1 = r0
        .continue_actor(&f.epoch_wal(1), &f.w, f.req1(), || Some(20))
        .unwrap();
    assert_eq!(r1.epoch(), 1);
    let receipts1 = r1.write_receipts().to_vec();
    assert_eq!(
        receipts1.iter().map(|r| r.id.clone()).collect::<Vec<_>>(),
        vec![hex32("c1"), hex32("c2")]
    );
    assert!(receipts1.iter().all(|r| r.grant_generation == 1));
    let result1 = r1.query_actor(&f.w, || Some(21)).unwrap();
    assert_eq!(
        ids(&result1),
        vec![
            ("actor-note".into(), 2),
            ("actor-note-2".into(), 1),
            ("authorized".into(), 1)
        ]
    );
    assert_eq!(result1[0].text, "synthetic actor blue moon note updated");
    // Retry never executes the guest again.
    assert_eq!(r1.query_actor(&f.w, || Some(22)).unwrap(), result1);

    // Batch 3: query-only. The compiled guest's own persisted index answers.
    let mut r2 = r1
        .continue_actor(&f.epoch_wal(2), &f.w, f.req2(), || Some(30))
        .unwrap();
    assert!(r2.write_receipts().is_empty());
    let result2 = r2.query_actor(&f.w, || Some(31)).unwrap();
    assert_eq!(ids(&result2), vec![("actor-note-2".into(), 1)]);
    drop(r2);

    // One target, three completed custody chains, original IDs retained once.
    let db = f.db();
    assert_eq!(count(&db, "SELECT count(*) FROM scoped_memory_runtime"), 4);
    assert_eq!(count(&db, "SELECT count(*) FROM scoped_memory_epochs"), 8);
    assert_eq!(count(&db, "SELECT count(*) FROM scoped_memory_writes"), 3);
    assert_eq!(count(&db, INTENTS), 3);
    drop(db);

    // Full restart: reopen each epoch from its own WAL with the same requests.
    let wals: Vec<Vec<u8>> = [f.wal(), f.epoch_wal(1), f.epoch_wal(2)]
        .iter()
        .map(|p| std::fs::read(p).unwrap())
        .collect();
    let re0 = f.reopen0(1, 39).unwrap();
    assert_eq!(re0.write_receipts()[0], receipt0);
    let mut re1 = re0
        .reopen_continuation(&f.epoch_wal(1), &f.w, f.req1(), || Some(40))
        .unwrap();
    assert_eq!(re1.write_receipts(), &receipts1[..]);
    assert_eq!(re1.query_actor(&f.w, || Some(41)).unwrap(), result1);
    let mut re2 = re1
        .reopen_continuation(&f.epoch_wal(2), &f.w, f.req2(), || Some(42))
        .unwrap();
    assert_eq!(re2.query_actor(&f.w, || Some(43)).unwrap(), result2);
    drop(re2);
    for (p, before) in [f.wal(), f.epoch_wal(1), f.epoch_wal(2)].iter().zip(wals) {
        assert_eq!(&before, &std::fs::read(p).unwrap(), "reopen re-executed");
    }
    // Epoch custody rows are append-only (UPDATE/DELETE/REPLACE all refuse).
    let db = f.db();
    assert!(
        db.execute("UPDATE scoped_memory_epochs SET body='x'", [])
            .is_err()
    );
    assert!(db.execute("DELETE FROM scoped_memory_epochs", []).is_err());
    assert!(
        db.execute(
            "INSERT OR REPLACE INTO scoped_memory_epochs SELECT * FROM scoped_memory_epochs LIMIT 1",
            []
        )
        .is_err()
    );
    drop(db);
    // Independent compiled replay of every epoch.
    f.replay_all(f.wal(), 1);
    f.replay_all(f.epoch_wal(1), 1);
    f.replay_all(f.epoch_wal(2), 1);
}

#[test]
fn compiled_actor_continuation_batch_and_epoch_reserve_rollback_together() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    let r0 = f.actor_epoch0_done();
    drop(r0);
    let baseline = |sql: &str| count(&f.db(), sql);
    let records = baseline("SELECT count(*) FROM scoped_memory_records");
    let writes = baseline("SELECT count(*) FROM scoped_memory_writes");
    // A valid first write followed by a denied sibling must roll back the first.
    let mut bad = f.req1();
    bad.writes[1].grant_generation = 2;
    assert!(
        f.reopen0(1, 19)
            .unwrap()
            .continue_actor(&f.epoch_wal(1), &f.w, bad, || Some(20))
            .is_err()
    );
    assert_eq!(
        baseline("SELECT count(*) FROM scoped_memory_records"),
        records
    );
    assert_eq!(
        baseline("SELECT count(*) FROM scoped_memory_writes"),
        writes
    );
    assert!(!f.epoch_wal(1).exists());
    // Failure at the LAST audit (reserve), after both writes, is also atomic.
    f.db().execute_batch("CREATE TRIGGER fail_epoch BEFORE INSERT ON audit WHEN json_extract(NEW.record,'$.method')='memory.epoch.custody' AND json_extract(NEW.record,'$.boundary')=0 BEGIN SELECT RAISE(ABORT,'injected epoch audit failure'); END").unwrap();
    assert!(
        f.reopen0(1, 21)
            .unwrap()
            .continue_actor(&f.epoch_wal(1), &f.w, f.req1(), || Some(22))
            .is_err()
    );
    assert_eq!(
        baseline("SELECT count(*) FROM scoped_memory_records"),
        records
    );
    assert_eq!(
        baseline("SELECT count(*) FROM scoped_memory_writes"),
        writes
    );
    assert_eq!(baseline("SELECT count(*) FROM scoped_memory_epochs"), 0);
    f.db().execute_batch("DROP TRIGGER fail_epoch").unwrap();
    // Same original IDs succeed after repair; no failed sibling burned its CAS.
    let mut r1 = f
        .reopen0(1, 23)
        .unwrap()
        .continue_actor(&f.epoch_wal(1), &f.w, f.req1(), || Some(24))
        .unwrap();
    r1.query_actor(&f.w, || Some(25)).unwrap();
    drop(r1);
    let after_records = baseline("SELECT count(*) FROM scoped_memory_records");
    let after_writes = baseline("SELECT count(*) FROM scoped_memory_writes");
    // A historical parent must not poison current metadata before reserve fails.
    let fork = f.creq(
        "f1",
        "blue",
        vec![f.awrite("f2", f.note("fork-note", 1, "blue fork"), None, 1)],
    );
    assert!(
        f.reopen0(1, 26)
            .unwrap()
            .continue_actor(&f.epoch_wal(2), &f.w, fork, || Some(27))
            .is_err()
    );
    assert_eq!(
        baseline("SELECT count(*) FROM scoped_memory_records"),
        after_records
    );
    assert_eq!(
        baseline("SELECT count(*) FROM scoped_memory_writes"),
        after_writes
    );
    assert_eq!(baseline("SELECT count(*) FROM scoped_memory_epochs"), 4);
    assert!(!f.epoch_wal(2).exists());
}

fn retained_rows(f: &Fixture, table: &str) -> Vec<String> {
    f.db()
        .prepare(&format!("SELECT body FROM {table} ORDER BY body"))
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

fn check_reservation_read_only(f: &Fixture) {
    let db = f.db();
    let body: Value = serde_json::from_str(&retained_rows(f, "scoped_memory_epochs")[0]).unwrap();
    let original: Value = serde_json::from_str(body["original"].as_str().unwrap()).unwrap();
    let intent: Intent = serde_json::from_value(original["intent"].clone()).unwrap();
    let parent: RuntimePin = serde_json::from_value(body["parent"].clone()).unwrap();
    let pin: RuntimePin = serde_json::from_value(body["pin"].clone()).unwrap();
    let writes: Vec<ActorWrite> = f
        .req1()
        .writes
        .into_iter()
        .map(|write| ActorWrite {
            id: write.write.id,
            record: Record {
                id: write.write.record.id,
                revision: write.write.record.revision,
                source: f.source.clone(),
                text_digest: digest(write.write.record.text.as_bytes()),
            },
            expected_revision: write.write.expected_revision,
            grant_generation: write.grant_generation,
        })
        .collect();
    let location = body["wal_location"].as_str().unwrap();
    let audit_before = count(&db, "SELECT count(*) FROM audit");
    let high = || {
        db.query_row("SELECT high FROM scoped_memory_clock", [], |row| {
            row.get::<_, String>(0)
        })
        .unwrap()
    };
    let high_before = high();
    let mut store = f.store();
    let receipts = store
        .memory_actor_epoch_verify_reservation(
            &f.w,
            &intent,
            1,
            &parent,
            &pin,
            &writes,
            location,
            Some(21),
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        receipts
            .receipts()
            .iter()
            .map(|r| &r.id)
            .collect::<Vec<_>>(),
        writes.iter().map(|w| &w.id).collect::<Vec<_>>()
    );
    assert!(
        store
            .memory_actor_epoch_verify_reservation(
                &f.w,
                &intent,
                1,
                &parent,
                &pin,
                &writes[..1],
                location,
                Some(21)
            )
            .is_err()
    );
    let mut changed = pin.clone();
    changed.trace = digest(b"wrong initial trace");
    assert!(
        store
            .memory_actor_epoch_verify_reservation(
                &f.w,
                &intent,
                1,
                &parent,
                &changed,
                &writes,
                location,
                Some(21)
            )
            .is_err()
    );
    assert!(
        store
            .memory_epoch_installed(&f.w, &intent, 1, &parent, &pin, Some(21))
            .is_err(),
        "generic Query-only installation bypassed the receipt fence"
    );
    assert_eq!(count(&db, "SELECT count(*) FROM audit"), audit_before);
    assert_eq!(count(&db, "SELECT count(*) FROM scoped_memory_epochs"), 1);
    assert_eq!(high(), high_before);
}

fn reserved_wal_missing(f: &Fixture, r0: Runner) -> PathBuf {
    let dir = f.root.path().join("missing");
    let wal = dir.join("runtime.e1.wal");
    let error = r0
        .continue_actor(&wal, &f.w, f.req1(), || Some(20))
        .err()
        .expect("WAL creation must fail after reserve");
    assert!(error.to_string().contains("runtime refused"), "{error}");
    std::fs::create_dir(dir).unwrap();
    assert_eq!(
        count(&f.db(), "SELECT count(*) FROM scoped_memory_epochs"),
        1
    );
    wal
}

fn check_recovered_epoch(f: &Fixture, wal: &Path, mut runner: Runner) {
    assert_eq!(runner.epoch(), 1);
    assert_eq!(runner.write_receipts().len(), 2);
    let retained = retained_rows(f, "scoped_memory_writes");
    for receipt in runner.write_receipts() {
        assert_eq!(receipt.admitted_unix_s, 20);
        assert_eq!(
            retained
                .iter()
                .filter(|body| {
                    serde_json::from_str::<Value>(body).unwrap()["receipt"] == json!(receipt)
                })
                .count(),
            1
        );
    }
    assert_eq!(
        count(&f.db(), "SELECT count(*) FROM scoped_memory_epochs"),
        2
    );
    assert_eq!(runner.query_actor(&f.w, || Some(25)).unwrap().len(), 3);
    drop(runner);
    f.replay_all(wal.into(), 1);
    let db = f.db();
    let rows = db
        .prepare("SELECT epoch,sequence FROM scoped_memory_epochs ORDER BY epoch,sequence")
        .unwrap()
        .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(rows, [(1, 0), (1, 1), (1, 2), (1, 3)]);
}

#[test]
fn compiled_actor_recovers_missing_reserved_wal() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    for reopen in [false, true] {
        let f = Fixture::new();
        let r0 = f.actor_epoch0_done();
        let writes = retained_rows(&f, "scoped_memory_writes");
        let records = retained_rows(&f, "scoped_memory_records");
        let wal = reserved_wal_missing(&f, r0);
        check_reservation_read_only(&f);
        let reserved = retained_rows(&f, "scoped_memory_writes");
        let revisions = retained_rows(&f, "scoped_memory_records");
        assert_eq!(reserved.len(), writes.len() + 2);
        assert_eq!(revisions.len(), records.len() + 2);

        // Write IDs affect the initial inbox/configuration, but changing one
        // leaves the command digest and the rest of the Query intent identical.
        let mut changed = f.req1();
        changed.writes[0].write.id = hex32("ee");
        assert!(
            f.reopen0(1, 21)
                .unwrap()
                .reopen_continuation(&wal, &f.w, changed, || Some(22))
                .is_err()
        );
        assert!(!wal.exists());
        assert_eq!(
            count(&f.db(), "SELECT count(*) FROM scoped_memory_epochs"),
            1
        );

        let r0 = f.reopen0(1, 23).unwrap();
        let recovered = if reopen {
            r0.reopen_continuation(&wal, &f.w, f.req1(), || Some(24))
        } else {
            r0.continue_actor(&wal, &f.w, f.req1(), || Some(24))
        }
        .unwrap();
        check_recovered_epoch(&f, &wal, recovered);
        assert_eq!(retained_rows(&f, "scoped_memory_writes"), reserved);
        assert_eq!(retained_rows(&f, "scoped_memory_records"), revisions);
        assert_eq!(count(&f.db(), INTENTS), 2);
    }
}

fn reserved_pristine_wal(f: &Fixture) -> (PathBuf, Vec<u8>) {
    let r0 = f.actor_epoch0_done();
    let wal = f.epoch_wal(1);
    let db = f.db();
    db.execute_batch(
        "CREATE TRIGGER fail_install BEFORE INSERT ON audit
         WHEN json_extract(NEW.record,'$.method')='memory.epoch.custody'
         AND json_extract(NEW.record,'$.boundary')=1
         BEGIN SELECT RAISE(ABORT,'injected installation audit failure'); END",
    )
    .unwrap();
    assert!(
        r0.continue_actor(&wal, &f.w, f.req1(), || Some(20))
            .is_err()
    );
    let before = std::fs::read(&wal).unwrap();
    assert!(!before.is_empty());
    assert_eq!(count(&db, "SELECT count(*) FROM scoped_memory_epochs"), 1);
    db.execute_batch("DROP TRIGGER fail_install").unwrap();
    (wal, before)
}

#[test]
fn compiled_actor_recovers_pristine_reserved_wal_without_rewriting() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    let (wal, before) = reserved_pristine_wal(&f);
    let writes = retained_rows(&f, "scoped_memory_writes");
    let revisions = retained_rows(&f, "scoped_memory_records");

    // Exercise strict parsing at the retained path, not just the location fence.
    let empty = f.root.path().join("empty");
    std::fs::write(&empty, []).unwrap();
    let torn = f.root.path().join("torn");
    std::fs::write(&torn, [before.as_slice(), &[0, 0]].concat()).unwrap();
    let advanced = f.root.path().join("advanced");
    std::fs::write(&advanced, &before).unwrap();
    // Simulate post-guest bytes at sequence 0 by directly driving the test
    // copy of the WAL. No Store installation or begin row exists for it.
    let setup = {
        let store = DurableStore::open(&advanced).unwrap();
        store.state().unwrap()["runtime"]["initial_setup"].clone()
    };
    let budgets = &setup["manifest"]["budgets"];
    let mut service = coglet_runtime::RuntimeService::open(&advanced, &setup, 16).unwrap();
    let mut engine = NativeEngine::new(f.wasm.clone(), budgets, 32000000, 262144).unwrap();
    let context = json!({"trace_id":f.req1().id,"coglet":f.w.target,"step":0,"logical_time":10,
        "seed":7,"previous":null,"engine":f.template["inputs"]["engine"],"budgets":budgets,
        "grants":[],"events":[],"boundary":[]});
    let result = service.run_next(&context, &mut engine).unwrap().unwrap();
    assert_eq!(result["journal"]["status"], "committed");
    drop(service);
    for invalid in [empty, torn, advanced] {
        let bytes = std::fs::read(&invalid).unwrap();
        std::fs::write(&wal, &bytes).unwrap();
        assert!(
            f.reopen0(1, 22)
                .unwrap()
                .reopen_continuation(&wal, &f.w, f.req1(), || Some(22))
                .is_err(),
            "{invalid:?}"
        );
        assert_eq!(std::fs::read(&wal).unwrap(), bytes);
        assert_eq!(
            count(&f.db(), "SELECT count(*) FROM scoped_memory_epochs"),
            1
        );
        let alternate = f.root.path().join("alternate.wal");
        assert!(
            f.reopen0(1, 22)
                .unwrap()
                .continue_actor(&alternate, &f.w, f.req1(), || Some(22))
                .is_err()
        );
        assert!(!alternate.exists());
        assert_eq!(std::fs::read(&wal).unwrap(), bytes);
    }
    std::fs::write(&wal, &before).unwrap();

    #[cfg(unix)]
    let retry_path = {
        let alias = f.root.path().join("parent-alias");
        std::os::unix::fs::symlink(f.root.path(), &alias).unwrap();
        let leaf_alias = f.root.path().join("leaf-alias");
        std::os::unix::fs::symlink(&wal, &leaf_alias).unwrap();
        assert!(
            f.reopen0(1, 23)
                .unwrap()
                .reopen_continuation(&leaf_alias, &f.w, f.req1(), || Some(23))
                .is_err()
        );
        alias.join(wal.file_name().unwrap())
    };
    #[cfg(not(unix))]
    let retry_path = wal.clone();
    let recovered = f
        .reopen0(1, 23)
        .unwrap()
        .reopen_continuation(&retry_path, &f.w, f.req1(), || Some(24))
        .unwrap();
    assert_eq!(std::fs::read(&wal).unwrap(), before);
    check_recovered_epoch(&f, &wal, recovered);
    assert_eq!(retained_rows(&f, "scoped_memory_writes"), writes);
    assert_eq!(retained_rows(&f, "scoped_memory_records"), revisions);
    assert_eq!(count(&f.db(), INTENTS), 2);
}

#[test]
fn compiled_actor_strict_open_keeps_lock_and_refuses_tail_after_initial_validation() {
    use std::io::Write;

    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    let (wal, before) = reserved_pristine_wal(&f);
    let wal = wal.canonicalize().unwrap();
    let setup =
        DurableStore::open(&wal).unwrap().state().unwrap()["runtime"]["initial_setup"].clone();
    let check = |_: &Value| {
        // The validator runs while the same inode is locked. Deliberately
        // ignore the advisory lock to inject a partial header at this boundary.
        assert!(
            DurableStore::open(&wal)
                .err()
                .unwrap()
                .contains("already owned")
        );
        std::fs::OpenOptions::new()
            .append(true)
            .open(&wal)
            .unwrap()
            .write_all(&[0, 0])
            .unwrap();
        Ok(())
    };
    let error = coglet_runtime::RuntimeService::open_strict(&wal, &setup, 16, false, Some(&check))
        .err()
        .unwrap();
    assert!(error.contains("torn WAL"), "{error}");
    assert_eq!(
        std::fs::read(&wal).unwrap(),
        [before.as_slice(), &[0, 0]].concat()
    );
    assert_eq!(
        count(&f.db(), "SELECT count(*) FROM scoped_memory_epochs"),
        1
    );
}

#[test]
fn compiled_actor_install_refuses_decreasing_clock_and_rechecks_write_authority() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    let (wal, before) = reserved_pristine_wal(&f);
    let clock_calls = std::cell::Cell::new(0);
    let error = f
        .reopen0(1, 21)
        .unwrap()
        .reopen_continuation(&wal, &f.w, f.req1(), || {
            let call = clock_calls.get();
            clock_calls.set(call + 1);
            Some([21, 21, 25, 22][call])
        })
        .err()
        .unwrap();
    assert_eq!(clock_calls.get(), 4);
    assert!(matches!(
        error.downcast_ref::<coglet_hub::Error>(),
        Some(coglet_hub::Error::Denied)
    ));
    assert_eq!(std::fs::read(&wal).unwrap(), before);
    assert_eq!(
        count(&f.db(), "SELECT count(*) FROM scoped_memory_epochs"),
        1
    );

    clock_calls.set(0);
    let error = f
        .reopen0(1, 23)
        .unwrap()
        .reopen_continuation(&wal, &f.w, f.req1(), || {
            let call = clock_calls.get();
            clock_calls.set(call + 1);
            if call == 3 {
                assert!(
                    DurableStore::open(&wal)
                        .err()
                        .unwrap()
                        .contains("already owned")
                );
                f.store()
                    .memory_revoke_grant(&f.write_grant(), 2, Some(24))
                    .unwrap();
            }
            Some(24)
        })
        .err()
        .unwrap();
    assert_eq!(clock_calls.get(), 4);
    assert!(matches!(
        error.downcast_ref::<coglet_hub::Error>(),
        Some(coglet_hub::Error::Denied)
    ));
    assert_eq!(std::fs::read(&wal).unwrap(), before);
    assert_eq!(
        count(&f.db(), "SELECT count(*) FROM scoped_memory_epochs"),
        1
    );
}

#[cfg(unix)]
#[test]
fn compiled_actor_install_refuses_path_substitution_after_strict_open() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    let (wal, before) = reserved_pristine_wal(&f);
    let moved = f.root.path().join("original.wal");
    let clock_calls = std::cell::Cell::new(0);
    let error = f
        .reopen0(1, 21)
        .unwrap()
        .reopen_continuation(&wal, &f.w, f.req1(), || {
            let call = clock_calls.get();
            clock_calls.set(call + 1);
            if call == 3 {
                std::fs::rename(&wal, &moved).unwrap();
                assert!(
                    DurableStore::open(&moved)
                        .err()
                        .unwrap()
                        .contains("already owned")
                );
                std::fs::write(&wal, &before).unwrap();
            }
            Some(22)
        })
        .err()
        .unwrap();
    assert_eq!(clock_calls.get(), 4);
    assert!(
        error
            .to_string()
            .contains("no longer names the locked file"),
        "{error}"
    );
    assert_eq!(std::fs::read(&moved).unwrap(), before);
    assert_eq!(std::fs::read(&wal).unwrap(), before);
    assert_eq!(
        count(&f.db(), "SELECT count(*) FROM scoped_memory_epochs"),
        1
    );
}

#[test]
fn compiled_actor_reserved_wal_requires_current_source_and_write_authority() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    for expire in [false, true] {
        let f = Fixture::new();
        if expire {
            let mut source_grant = f.access.clone();
            source_grant.generation = 2;
            source_grant.expires_unix_s = 22;
            f.store()
                .memory_provision_grant(&source_grant, Some(10))
                .unwrap();
        }
        let r0 = f.actor_epoch0_done();
        let wal = reserved_wal_missing(&f, r0);
        let r0 = f.reopen0(1, 21).unwrap();
        let writes = retained_rows(&f, "scoped_memory_writes");
        if !expire {
            f.store()
                .memory_revoke_grant(&f.write_grant(), 2, Some(21))
                .unwrap();
            let mut replacement = f.write_grant();
            replacement.generation = 3;
            f.store()
                .memory_provision_grant(&replacement, Some(21))
                .unwrap();
        }
        // The parent check still has live Query authority. Expiry is
        // observed when checking the continuation itself.
        let time = std::cell::Cell::new(21);
        assert!(
            r0.reopen_continuation(&wal, &f.w, f.req1(), || Some(time.replace(22)))
                .is_err()
        );
        assert!(!wal.exists());
        assert_eq!(
            count(&f.db(), "SELECT count(*) FROM scoped_memory_epochs"),
            1
        );
        assert_eq!(retained_rows(&f, "scoped_memory_writes"), writes);
    }
}

#[test]
fn compiled_actor_continuation_with_uncertain_attempt_stays_fenced() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    let wal = f.epoch_wal(1);
    let mut r1 = f
        .actor_epoch0_done()
        .continue_actor(&wal, &f.w, f.req1(), || Some(20))
        .unwrap();
    f.db()
        .execute_batch(
            "CREATE TRIGGER fail_epoch_complete BEFORE INSERT ON audit
         WHEN json_extract(NEW.record,'$.method')='memory.epoch.custody'
         AND json_extract(NEW.record,'$.boundary')=3
         BEGIN SELECT RAISE(ABORT,'injected epoch completion failure'); END",
        )
        .unwrap();
    assert!(r1.query_actor(&f.w, || Some(21)).is_err());
    drop(r1);
    let db = f.db();
    db.execute_batch("DROP TRIGGER fail_epoch_complete")
        .unwrap();
    assert_eq!(count(&db, "SELECT count(*) FROM scoped_memory_epochs"), 3);
    assert_eq!(DurableStore::open(&wal).unwrap().records().len(), 1);
    let before = std::fs::read(&wal).unwrap();
    let error = f
        .reopen0(1, 22)
        .unwrap()
        .reopen_continuation(&wal, &f.w, f.req1(), || Some(23))
        .err()
        .expect("attempt without Store completion must deny reopen");
    assert!(matches!(
        error.downcast_ref::<coglet_hub::Error>(),
        Some(coglet_hub::Error::Denied)
    ));
    assert_eq!(std::fs::read(&wal).unwrap(), before);
}

#[test]
fn compiled_actor_continuation_refuses_unauthorized_or_inconsistent_batches() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    f.actor_seed();
    f.store()
        .memory_provision_grant(&f.write_grant(), Some(10))
        .unwrap();
    // An unqueried (incomplete) epoch cannot be continued.
    let r = f.actor_create().unwrap();
    assert!(
        r.continue_actor(&f.epoch_wal(1), &f.w, f.req1(), || Some(13))
            .is_err()
    );
    assert!(!f.epoch_wal(1).exists());
    let mut r = f.reopen0(1, 16).unwrap();
    r.query_actor(&f.w, || Some(17)).unwrap();
    drop(r);

    // Direct Store: the ordinary admission still refuses once custody exists.
    let direct = ActorWrite {
        id: hex32("d1"),
        record: Record {
            id: "direct".into(),
            revision: 1,
            source: f.source.clone(),
            text_digest: digest(b"x"),
        },
        expected_revision: None,
        grant_generation: 1,
    };
    assert!(
        f.store()
            .memory_actor_write_admit(&f.w, &direct, Some(18))
            .is_err()
    );

    // Direct Store epoch custody: wrong parent pin, skipped epoch and epoch 0 are
    // refused even for an admitted, otherwise valid intent; nothing is retained.
    let intent = Intent {
        id: hex32("e7"),
        command_digest: digest(b"x"),
        corpus_revision: digest(b"y"),
        deadline_unix_s: 90,
        purpose: Purpose::Query,
    };
    f.store().memory_admit(&f.w, &intent, Some(18)).unwrap();
    let fake = RuntimePin {
        configuration: digest(b"c"),
        snapshot: digest(b"s"),
        trace: digest(b"t"),
    };
    for epoch in [0, 1, 2] {
        assert!(
            f.store()
                .memory_epoch_reserve(&f.w, &intent, epoch, &fake, &fake, Some(19))
                .is_err(),
            "epoch {epoch}"
        );
    }
    assert_eq!(
        count(&f.db(), "SELECT count(*) FROM scoped_memory_epochs"),
        0
    );

    // Each refused mode burns its own intent ID; none may create readable bytes
    // or any epoch custody row.
    let modes = [
        "wrong-generation",
        "stale-cas",
        "imported-id",
        "reused-write-id",
        "expired-intent",
        "unprovisioned-source",
    ];
    let mut t = 20;
    for (i, mode) in modes.iter().enumerate() {
        t += 10;
        let base = f.reopen0(1, t - 5).unwrap();
        let mut req = f.req1();
        req.id = hex32(&format!("{:02x}", 0xb0 + i));
        match *mode {
            "wrong-generation" => req.writes[0].grant_generation = 2,
            "stale-cas" => req.writes[0].write.expected_revision = None,
            "imported-id" => {
                // Imported IDs can never be rewritten as local.
                req.writes[1].write.record.id = "authorized".into();
                req.writes[1].write.record.revision = 2;
                req.writes[1].write.expected_revision = Some(1);
            }
            "reused-write-id" => {
                // The original operation ID of epoch 0 cannot be reused.
                req.writes[0].write.id = hex32("cd");
            }
            "expired-intent" => req.deadline_unix_s = t,
            _ => req.writes[1].write.record.provenance.source_id = "unbound-source".into(),
        }
        assert!(
            base.continue_actor(&f.epoch_wal(1), &f.w, req, || Some(t))
                .is_err(),
            "{mode}"
        );
        assert!(!f.epoch_wal(1).exists(), "{mode} created readable bytes");
        assert_eq!(
            count(&f.db(), "SELECT count(*) FROM scoped_memory_epochs"),
            0,
            "{mode}"
        );
    }
    // An administrator runner never enters the actor continuation.
    let g = Fixture::new();
    let r = g.create().unwrap();
    assert!(
        r.continue_actor(&g.epoch_wal(1), &g.w, g.req1(), || Some(20))
            .is_err()
    );
    assert!(!g.epoch_wal(1).exists());
    // Positive control: after all those refusals the exact good request works.
    let r = f.reopen0(1, t + 1).unwrap();
    let mut r1 = r
        .continue_actor(&f.epoch_wal(1), &f.w, f.req1(), || Some(t + 2))
        .unwrap();
    assert_eq!(r1.query_actor(&f.w, || Some(t + 3)).unwrap().len(), 3);
}

#[test]
fn compiled_actor_continuation_revocation_and_changed_request_never_enter_guest() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    let r0 = f.actor_epoch0_done();
    let mut r1 = r0
        .continue_actor(&f.epoch_wal(1), &f.w, f.req1(), || Some(20))
        .unwrap();
    // Revoke the separate Write grant after installation, before the step.
    f.store()
        .memory_revoke_grant(&f.write_grant(), 2, Some(21))
        .unwrap();
    assert!(r1.query_actor(&f.w, || Some(22)).is_err());
    drop(r1);
    assert!(
        DurableStore::open(&f.epoch_wal(1))
            .unwrap()
            .records()
            .is_empty(),
        "revoked write grant reached the guest"
    );
    // A replacement generation cannot adopt the retained epoch-0 pins either.
    let mut g = f.write_grant();
    g.generation = 3;
    f.store().memory_provision_grant(&g, Some(23)).unwrap();
    assert!(
        f.reopen0(1, 24).is_err(),
        "epoch-0 pins retained generation 1"
    );
    assert!(f.reopen0(3, 25).is_err());
}

#[test]
fn compiled_actor_continuation_changed_request_or_foreign_audience_refuses_reopen() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    let r0 = f.actor_epoch0_done();
    let mut r1 = r0
        .continue_actor(&f.epoch_wal(1), &f.w, f.req1(), || Some(20))
        .unwrap();
    r1.query_actor(&f.w, || Some(21)).unwrap();
    drop(r1);
    // Same operation ID, different query text: the admitted intent is immutable.
    let mut changed = f.req1();
    changed.query = "moon".into();
    assert!(
        f.reopen0(1, 30)
            .unwrap()
            .reopen_continuation(&f.epoch_wal(1), &f.w, changed, || Some(31))
            .is_err()
    );
    // A different deadline is a different intent body.
    let mut later = f.req1();
    later.deadline_unix_s = 91;
    assert!(
        f.reopen0(1, 32)
            .unwrap()
            .reopen_continuation(&f.epoch_wal(1), &f.w, later, || Some(33))
            .is_err()
    );
    // A witness for another audience (same target string) is refused by Authority.
    let mut other = Fixture::new();
    other.w.target = f.w.target.clone();
    assert!(
        f.reopen0(1, 34)
            .unwrap()
            .reopen_continuation(&f.epoch_wal(1), &other.w, f.req1(), || Some(35))
            .is_err()
    );
    // The unchanged request still reopens (positive control).
    let mut ok = f
        .reopen0(1, 36)
        .unwrap()
        .reopen_continuation(&f.epoch_wal(1), &f.w, f.req1(), || Some(37))
        .unwrap();
    assert_eq!(ok.query_actor(&f.w, || Some(38)).unwrap().len(), 3);
}
