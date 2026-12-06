//! New write-only continuations over actual compiled, immutable original WALs.
use super::continuation::head;
use super::*;
use coglet_memory_runner::ContinuationRequest;

fn slot_at(f: &Fixture, root: &std::path::Path, epoch: u64) -> PathBuf {
    root.join(format!(
        "memory-{}-{epoch:04}.wal",
        digest(f.w.target.as_bytes())
    ))
}
fn next_write(f: &Fixture, n: u8) -> ContinuationRequest {
    let mut w = write(f);
    w.write.id = format!("{n:02x}").repeat(16);
    w.write.record.id = format!("note-{n}");
    ContinuationRequest {
        id: format!("{:02x}", n + 1).repeat(16),
        deadline_unix_s: 99,
        query: String::new(),
        limit: 0,
        writes: vec![w],
    }
}
fn new_source(f: &Fixture, req: &mut ContinuationRequest, query: bool) -> AccessGrant {
    let source = SourceBinding {
        source: "new-remember-source".into(),
        ..f.source.clone()
    };
    f.store().memory_bind_source(&source).unwrap();
    let mut write = AccessGrant {
        source: source.clone(),
        purpose: Purpose::Write,
        ..f.access.clone()
    };
    f.store().memory_provision_grant(&write, Some(11)).unwrap();
    if query {
        write.purpose = Purpose::Query;
        f.store().memory_provision_grant(&write, Some(11)).unwrap();
    }
    req.writes[0].write.record.provenance.source_id = source.source;
    write
}
fn files(f: &Fixture, root: &std::path::Path, epoch: u64) -> Value {
    let wal = DurableStore::open_completed(&slot_at(f, root, epoch)).unwrap();
    assert_eq!(wal.records().len(), 1);
    assert_eq!(wal.records()[0]["status"], "committed");
    wal.records()[0]["output_files"].clone()
}
fn setup(f: &Fixture) -> (PathBuf, Witness) {
    f.actor_seed();
    let root = path(f);
    f.store()
        .memory_provision_grant(&f.write_grant(), Some(10))
        .unwrap();
    let p = parent(f);
    let first =
        super::super::work_executor::claim_for(f, &p, &"d5".repeat(16), "blue moon", "recall");
    let entry = unsafe { ChildWorkEntry::authenticated(&p, &first, true, 900_000, &now) };
    execute(
        f,
        &entry,
        unsafe { ProtectedRoot::open(&root).unwrap() },
        "recall",
    )
    .unwrap();
    (root, p)
}
#[test]
fn compiled_child_remember_continuation_appends_only_new_write_then_recall_and_ask() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    for initial in ["recall", "remember"] {
        let f = Fixture::new();
        let (root, p) = if initial == "recall" {
            setup(&f)
        } else {
            f.actor_seed();
            let root = path(&f);
            let p = parent(&f);
            continuation::original_remember(&f, &root, &p);
            (root, p)
        };
        let old = std::fs::read(slot_at(&f, &root, 0)).unwrap();
        let old_files = files(&f, &root, 0);
        let mut req = next_write(&f, 0xe8);
        new_source(&f, &mut req, true);
        let request = super::super::work_executor::claim_for(
            &f,
            &p,
            &"d7".repeat(16),
            &req.writes[0].write.record.text,
            "remember",
        );
        let clock = || MemoryChildClock {
            unix_s: Some(91),
            ..now()
        };
        let entry = unsafe { ChildWorkEntry::authenticated(&p, &request, true, 900_000, &clock) };
        let write_id = req.writes[0].write.id.clone();
        let mut owner = entry
            .execute_continuation_retained(
                f.store(),
                unsafe { ProtectedRoot::open(&root).unwrap() },
                &f.w,
                head(&f, 0),
                req,
                &digest(&f.wasm),
            )
            .unwrap();
        f.store()
            .work_child_memory_current_check(&mut owner, &p, &f.w, &request, true, clock)
            .unwrap();
        drop(owner);
        let new = files(&f, &root, 1);
        let inbox = |f: &Value| hex::decode(f["/data/inbox.jsonl"].as_str().unwrap()).unwrap();
        let old_inbox = inbox(&old_files);
        let new_inbox = inbox(&new);
        assert!(new_inbox.starts_with(&old_inbox));
        let rows: Vec<Value> = new_inbox[old_inbox.len()..]
            .split(|b| *b == b'\n')
            .filter(|r| !r.is_empty())
            .map(|r| serde_json::from_slice(r).unwrap())
            .collect();
        assert_eq!(rows.len(), 1, "no invented query");
        assert_eq!(rows[0]["id"], write_id);
        assert_eq!(rows[0]["event"]["payload"]["command"]["op"], "write");
        for key in [
            "/code/bin/step.wasm",
            "/code/build/provenance.cbor",
            "/code/memory/seed.json",
        ] {
            assert_eq!(new[key], old_files[key], "unchanged {key}");
        }
        let candidates: Value = serde_json::from_slice(
            &hex::decode(new["/data/memory-candidates.json"].as_str().unwrap()).unwrap(),
        )
        .unwrap();
        assert_eq!(
            candidates["replies"],
            json!([]),
            "write creates no query replies"
        );
        assert_eq!(
            candidates["next_index"].as_u64().unwrap(),
            old_inbox.iter().filter(|b| **b == b'\n').count() as u64 + 1
        );
        let state: Value = serde_json::from_slice(
            &hex::decode(new["/data/memory-state.json"].as_str().unwrap()).unwrap(),
        )
        .unwrap();
        assert!(state["index"].as_str().unwrap().contains("note-232"));
        assert_eq!(std::fs::read(slot_at(&f, &root, 0)).unwrap(), old);
        let after_write = std::fs::read(slot_at(&f, &root, 1)).unwrap();
        f.store()
            .memory_revoke_grant(&f.write_grant(), 2, Some(92))
            .unwrap();
        let later_clock = || MemoryChildClock {
            unix_s: Some(93),
            ..now()
        };
        for (epoch, kind, id) in [(1, "recall", "da"), (2, "ask", "db")] {
            let request =
                super::super::work_executor::claim_for(&f, &p, &id.repeat(16), "blue moon", kind);
            let entry =
                unsafe { ChildWorkEntry::authenticated(&p, &request, true, 900_000, &later_clock) };
            let req = ContinuationRequest {
                id: format!("{:02x}", 0xec + epoch).repeat(16),
                deadline_unix_s: 99,
                query: "blue moon".into(),
                limit: 8,
                writes: vec![],
            };
            entry
                .execute_continuation(
                    f.store(),
                    unsafe { ProtectedRoot::open(&root).unwrap() },
                    &f.w,
                    head(&f, epoch),
                    req,
                    &digest(&f.wasm),
                )
                .unwrap();
        }
        assert_eq!(std::fs::read(slot_at(&f, &root, 0)).unwrap(), old);
        assert_eq!(std::fs::read(slot_at(&f, &root, 1)).unwrap(), after_write);
        assert_eq!(count(&f, "scoped_memory_actor_sessions_v1"), 4);
        assert_eq!(
            count(&f, "scoped_memory_writes"),
            if initial == "remember" { 2 } else { 1 }
        );
        assert_eq!(count(&f, "work_memory_child_receipts_v1"), 4);
        assert_eq!(
            f.db()
                .query_row(
                    "SELECT COUNT(*) FROM work_router_items WHERE terminal IS NOT NULL",
                    [],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
            0
        );
    }
}

#[test]
fn compiled_child_remember_continuation_refuses_missing_current_authority_and_grammar_without_new_effects()
 {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    for mode in [
        "write-revoke",
        "write-generation",
        "old-query-revoke",
        "new-query-missing",
        "old-write-union-revoke",
        "parent-revoke",
        "child-revoke",
        "wrong-head",
        "query-added",
        "limit-added",
        "wrong-text",
        "two-writes",
        "old-write-id",
        "old-command-id",
        "missing-clock",
        "child-expiry",
        "audit-rollback",
    ] {
        let f = Fixture::new();
        let (root, p) = if mode == "old-write-id" {
            f.actor_seed();
            let root = path(&f);
            let p = parent(&f);
            continuation::original_remember(&f, &root, &p);
            (root, p)
        } else {
            setup(&f)
        };
        let mut req = next_write(&f, 0xe8);
        let request = super::super::work_executor::claim_for(
            &f,
            &p,
            &"d7".repeat(16),
            &req.writes[0].write.record.text,
            "remember",
        );
        let mut h = head(&f, 0);
        match mode {
            "write-revoke"=>f.store().memory_revoke_grant(&f.write_grant(),2,Some(12)).unwrap(),
            "old-write-union-revoke"=>{new_source(&f,&mut req,true);f.store().memory_revoke_grant(&f.write_grant(),2,Some(12)).unwrap();},
            "write-generation"=>req.writes[0].grant_generation=2,
            "old-query-revoke"=>f.store().memory_revoke_grant(&f.access,2,Some(12)).unwrap(),
            "new-query-missing"=>{new_source(&f,&mut req,false);},
            "parent-revoke"=>Authority::open(f.root.path().join("kernel.db")).unwrap().revoke_delegation(p.hub,&p.target).unwrap(),
            "child-revoke"=>Authority::open(f.root.path().join("kernel.db")).unwrap().revoke_delegation(f.w.hub,&f.w.target).unwrap(),
            "wrong-head"=>h.pin.snapshot="00".repeat(32),
            "query-added"=>req.query="blue moon".into(),
            "limit-added"=>req.limit=1,
            "wrong-text"=>req.writes[0].write.record.text="not original text".into(),
            "two-writes"=>req.writes.push(write(&f)),
            "old-write-id" => req.writes[0].write.id = "e6".repeat(16),
            "old-command-id"=>req.id="e5".repeat(16),
            "audit-rollback"=>f.db().execute_batch("CREATE TRIGGER reject_child BEFORE INSERT ON audit WHEN json_extract(NEW.record,'$.method')='work.child.memory.admit' BEGIN SELECT RAISE(ABORT,'injected'); END;").unwrap(),
            _=>(),
        }
        let old = std::fs::read(slot_at(&f, &root, 0)).unwrap();
        let tables = [
            "audit",
            "work_memory_children_v1",
            "work_memory_child_clocks_v1",
            "work_memory_child_receipts_v1",
            "scoped_memory_actor_sessions_v1",
            "scoped_memory_intents",
            "scoped_memory_epochs",
            "scoped_memory_writes",
            "scoped_memory_dependencies",
        ];
        let before: Vec<_> = tables.iter().map(|t| count(&f, t)).collect();
        let clock = || {
            if mode == "missing-clock" {
                MemoryChildClock::default()
            } else {
                MemoryChildClock {
                    unix_s: Some(13),
                    child_logical_us: Some(if mode == "child-expiry" { 900_000 } else { 300 }),
                    ..now()
                }
            }
        };
        let entry = unsafe { ChildWorkEntry::authenticated(&p, &request, true, 900_000, &clock) };
        assert!(
            entry
                .execute_continuation(
                    f.store(),
                    unsafe { ProtectedRoot::open(&root).unwrap() },
                    &f.w,
                    h,
                    req,
                    &digest(&f.wasm)
                )
                .is_err(),
            "{mode}"
        );
        for (t, b) in tables.iter().zip(before) {
            assert_eq!(count(&f, t), b, "{mode}:{t}");
        }
        assert_eq!(std::fs::read(slot_at(&f, &root, 0)).unwrap(), old, "{mode}");
        assert!(!slot_at(&f, &root, 1).exists(), "{mode}");
    }
}
#[test]
fn compiled_child_remember_continuation_checks_write_before_history_callback() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    for mode in [
        "current",
        "revoked",
        "wrong-generation",
        "expired-after-first-check",
        "expired-in-callback",
    ] {
        let f = Fixture::new();
        let (root, p) = setup(&f);
        let req = next_write(&f, 0xe8);
        let request = super::super::work_executor::claim_for(
            &f,
            &p,
            &"d7".repeat(16),
            &req.writes[0].write.record.text,
            "remember",
        );
        let mut grant = f.write_grant();
        if mode == "revoked" {
            f.store().memory_revoke_grant(&grant, 2, Some(12)).unwrap();
        }
        if mode == "expired-after-first-check" || mode == "expired-in-callback" {
            grant.generation = 2;
            grant.expires_unix_s = 14;
            f.store().memory_provision_grant(&grant, Some(12)).unwrap();
        }
        let writes = vec![coglet_hub::memory_boundary::ActorWrite {
            id: req.writes[0].write.id.clone(),
            record: Record {
                id: req.writes[0].write.record.id.clone(),
                revision: 1,
                source: f.source.clone(),
                text_digest: digest(req.writes[0].write.record.text.as_bytes()),
            },
            expected_revision: None,
            grant_generation: if mode == "wrong-generation"
                || mode == "expired-after-first-check"
                || mode == "expired-in-callback"
            {
                2
            } else {
                1
            },
        }];
        let fence = coglet_hub::memory_boundary::SessionRequest {
            id: req.id,
            deadline_unix_s: 99,
            head: head(&f, 0),
            additions: vec![f.source.clone()],
        };
        let reached = std::cell::Cell::new(false);
        let checked = std::cell::Cell::new(false);
        let sample = std::cell::Cell::new(0);
        let clock = || {
            let n = sample.get() + 1;
            sample.set(n);
            MemoryChildClock {
                unix_s: Some(
                    if (mode == "expired-after-first-check" && n >= 2)
                        || (mode == "expired-in-callback" && n >= 3)
                    {
                        14
                    } else {
                        13
                    },
                ),
                ..now()
            }
        };
        // SAFETY: callback intentionally returns refusal, never retains or uses
        // history. Reached proves that the actual prehistory gate admitted it.
        let result = unsafe {
            f.store().work_child_memory_continue(
                &p,
                &f.w,
                &request,
                &fence,
                &writes,
                900_000,
                true,
                &clock,
                |history, check| {
                    reached.set(true);
                    assert_eq!(history.len(), 1);
                    check()?;
                    checked.set(true);
                    Err(coglet_hub::Error::Denied)
                },
            )
        };
        assert!(result.is_err());
        assert_eq!(
            reached.get(),
            mode == "current" || mode == "expired-in-callback",
            "{mode}: no private history callback without current Write"
        );
        assert_eq!(checked.get(), mode == "current", "{mode}");
        assert!(!slot_at(&f, &root, 1).exists());
    }
}
