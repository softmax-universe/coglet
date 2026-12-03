//! Persistent actor commands: later write/query batches on the SAME exact target
//! custody, executed by the real compiled guest (one runtime epoch per batch).
use super::*;
use coglet_hub::memory_boundary::{ActorWrite, Intent, RuntimePin};
use coglet_memory_runner::{ActorWriteInput, ContinuationRequest};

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
