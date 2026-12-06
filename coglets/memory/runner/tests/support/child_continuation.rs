//! Actual compiled retained-session controls; received Work is fixture-seeded.
use super::*;
use coglet_hub::memory_boundary::{RuntimePin, SessionHead};
use coglet_memory_runner::{ContinuationRequest, session::Session};

fn next() -> ContinuationRequest {
    ContinuationRequest {
        id: "e7".repeat(16),
        deadline_unix_s: 99,
        query: "blue moon".into(),
        limit: 8,
        writes: vec![],
    }
}
pub(super) fn head(f: &Fixture, epoch: u64) -> SessionHead {
    let sql = if epoch == 0 {
        "SELECT body FROM scoped_memory_runtime WHERE sequence=3"
    } else {
        "SELECT body FROM scoped_memory_epochs WHERE epoch=?1 AND sequence=3"
    };
    let body: String = if epoch == 0 {
        f.db().query_row(sql, [], |r| r.get(0)).unwrap()
    } else {
        f.db().query_row(sql, [epoch as i64], |r| r.get(0)).unwrap()
    };
    let body: Value = serde_json::from_str(&body).unwrap();
    SessionHead {
        epoch,
        pin: serde_json::from_value::<RuntimePin>(body["pin"].clone()).unwrap(),
    }
}
fn epoch_slot(f: &Fixture, root: &std::path::Path, epoch: u64) -> PathBuf {
    root.join(format!(
        "memory-{}-{epoch:04}.wal",
        digest(f.w.target.as_bytes())
    ))
}
fn original(f: &Fixture, root: &std::path::Path) -> SessionHead {
    f.store()
        .memory_provision_grant(&f.write_grant(), Some(10))
        .unwrap();
    let (s, _, head) = Session::create(
        f.store(),
        unsafe { ProtectedRoot::open(root).unwrap() },
        &f.w,
        f.actor_plan(1),
        || Some(11),
    )
    .unwrap();
    drop(s);
    head
}

pub(super) fn original_remember(f: &Fixture, root: &std::path::Path, p: &Witness) -> SessionHead {
    f.store()
        .memory_provision_grant(&f.write_grant(), Some(10))
        .unwrap();
    let first = super::super::work_executor::claim_for(
        f,
        p,
        &"d5".repeat(16),
        "synthetic child blue moon note",
        "remember",
    );
    let entry = unsafe { ChildWorkEntry::authenticated(p, &first, true, 900_000, &now) };
    execute(
        f,
        &entry,
        unsafe { ProtectedRoot::open(root).unwrap() },
        "remember",
    )
    .unwrap();
    head(f, 0)
}

#[test]
fn compiled_child_continuation_preserves_original_session_after_old_deadline_and_write_revoke() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    f.actor_seed();
    let root = path(&f);
    let old_head = original(&f, &root);
    let p = parent(&f);
    let request =
        super::super::work_executor::claim_for(&f, &p, &"d7".repeat(16), "blue moon", "recall");
    f.store()
        .memory_revoke_grant(&f.write_grant(), 2, Some(12))
        .unwrap();
    let old = std::fs::read(epoch_slot(&f, &root, 0)).unwrap();
    let clock = || MemoryChildClock {
        unix_s: Some(91),
        ..now()
    };
    let entry = unsafe { ChildWorkEntry::authenticated(&p, &request, true, 900_000, &clock) };
    entry
        .execute_continuation(
            f.store(),
            unsafe { ProtectedRoot::open(&root).unwrap() },
            &f.w,
            old_head,
            next(),
            &digest(&f.wasm),
        )
        .unwrap();
    assert_eq!(std::fs::read(epoch_slot(&f, &root, 0)).unwrap(), old);
    assert_eq!(count(&f, "scoped_memory_actor_sessions_v1"), 2);
    assert_eq!(
        count(&f, "scoped_memory_writes"),
        1,
        "old write never reapplied"
    );
    assert_eq!(head(&f, 1).epoch, 1);
    let durable = DurableStore::open_completed(&epoch_slot(&f, &root, 1)).unwrap();
    let out = &durable.records()[0]["output_files"];
    let state: Value = serde_json::from_slice(
        &hex::decode(out["/data/memory-state.json"].as_str().unwrap()).unwrap(),
    )
    .unwrap();
    assert!(
        state["index"].as_str().unwrap().contains("actor-note"),
        "original private state retained"
    );
    assert_eq!(count(&f, "work_memory_children_v1"), 1);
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

#[test]
fn compiled_child_continuation_new_parent_uses_completed_child_history_without_old_parent_lease() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    f.actor_seed();
    let root = path(&f);
    let old_parent = parent(&f);
    let first = super::super::work_executor::claim_for(
        &f,
        &old_parent,
        &"d5".repeat(16),
        "blue moon",
        "recall",
    );
    let entry = unsafe { ChildWorkEntry::authenticated(&old_parent, &first, true, 900_000, &now) };
    execute(
        &f,
        &entry,
        unsafe { ProtectedRoot::open(&root).unwrap() },
        "recall",
    )
    .unwrap();
    let old = std::fs::read(epoch_slot(&f, &root, 0)).unwrap();
    let new_parent = parent(&f);
    let request = super::super::work_executor::claim_for(
        &f,
        &new_parent,
        &"d7".repeat(16),
        "blue moon",
        "recall",
    );
    Authority::open(f.root.path().join("kernel.db"))
        .unwrap()
        .revoke_delegation(old_parent.hub, &old_parent.target)
        .unwrap();
    let clock = || MemoryChildClock {
        unix_s: Some(91),
        ..now()
    };
    let entry =
        unsafe { ChildWorkEntry::authenticated(&new_parent, &request, true, 900_000, &clock) };
    entry
        .execute_continuation(
            f.store(),
            unsafe { ProtectedRoot::open(&root).unwrap() },
            &f.w,
            head(&f, 0),
            next(),
            &digest(&f.wasm),
        )
        .unwrap();
    assert_eq!(count(&f, "work_memory_children_v1"), 2);
    assert_eq!(std::fs::read(epoch_slot(&f, &root, 0)).unwrap(), old);
    assert_eq!(head(&f, 1).epoch, 1);
    let prior_epoch = std::fs::read(epoch_slot(&f, &root, 1)).unwrap();
    let third = super::super::work_executor::claim_for(
        &f,
        &new_parent,
        &"d8".repeat(16),
        "blue moon",
        "ask",
    );
    let entry =
        unsafe { ChildWorkEntry::authenticated(&new_parent, &third, true, 900_000, &clock) };
    let mut req = next();
    req.id = "e8".repeat(16);
    entry
        .execute_continuation(
            f.store(),
            unsafe { ProtectedRoot::open(&root).unwrap() },
            &f.w,
            head(&f, 1),
            req,
            &digest(&f.wasm),
        )
        .unwrap();
    assert_eq!(head(&f, 2).epoch, 2);
    assert_eq!(std::fs::read(epoch_slot(&f, &root, 0)).unwrap(), old);
    assert_eq!(
        std::fs::read(epoch_slot(&f, &root, 1)).unwrap(),
        prior_epoch
    );
    let fence = coglet_hub::memory_boundary::SessionRequest {
        id: "e9".repeat(16),
        deadline_unix_s: 99,
        head: head(&f, 2),
        additions: vec![],
    };
    assert!(
        f.store()
            .memory_session_history(&f.w, &fence, || Some(92))
            .is_err(),
        "raw legacy fence remains closed"
    );
}

#[test]
fn compiled_child_continuation_refusals_never_touch_original_wal_or_reserve_new_epoch() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    for history_kind in ["query", "remember"] {
        for mode in [
            "parent-revoke",
            "child-revoke",
            "query-revoke",
            "wrong-head",
            "wrong-guest",
            "wrong-text",
            "missing-clock",
            "clock-loss-after-history",
            "clock-loss-after-replay",
            "clock-rollback-after-history",
            "child-expiry-after-history",
            "audit-rollback",
            "attempted",
            "corrupt-wal",
        ] {
            let f = Fixture::new();
            f.actor_seed();
            let root = path(&f);
            let p = parent(&f);
            let mut old_head = if history_kind == "remember" {
                original_remember(&f, &root, &p)
            } else {
                original(&f, &root)
            };
            let request = super::super::work_executor::claim_for(
                &f,
                &p,
                &"d7".repeat(16),
                "blue moon",
                "recall",
            );
            let mut req = next();
            let mut guest = digest(&f.wasm);
            match mode {
            "parent-revoke" => Authority::open(f.root.path().join("kernel.db")).unwrap().revoke_delegation(p.hub, &p.target).unwrap(),
            "child-revoke" => Authority::open(f.root.path().join("kernel.db"))
                .unwrap().revoke_delegation(f.w.hub, &f.w.target).unwrap(),
            "query-revoke" => f.store().memory_revoke_grant(&f.access, 2, Some(12)).unwrap(),
            "wrong-head" => old_head.pin.snapshot = "00".repeat(32),
            "wrong-guest" => guest = "00".repeat(32),
            "wrong-text" => req.query = "different".into(),
            "audit-rollback" => f.db().execute_batch("CREATE TRIGGER reject_child BEFORE INSERT ON audit WHEN json_extract(NEW.record,'$.method')='work.child.memory.admit' BEGIN SELECT RAISE(ABORT,'injected child audit failure'); END;").unwrap(),
            "attempted" => { f.db().execute("UPDATE work_router_items SET state='assigned',attempted=1 WHERE request=?1", [request["request"].as_str().unwrap()]).unwrap(); },
            "corrupt-wal" => { let mut bytes=std::fs::read(epoch_slot(&f,&root,0)).unwrap(); bytes.push(0xff); std::fs::write(epoch_slot(&f,&root,0),bytes).unwrap(); },
            _ => (),
        }
            let old = std::fs::read(epoch_slot(&f, &root, 0)).unwrap();
            let tables = [
                "audit",
                "work_memory_children_v1",
                "work_memory_child_clocks_v1",
                "scoped_memory_actor_sessions_v1",
                "scoped_memory_intents",
                "scoped_memory_epochs",
                "scoped_memory_writes",
            ];
            let before: Vec<_> = tables.iter().map(|t| count(&f, t)).collect();
            let samples = std::cell::Cell::new(0);
            let clock = || {
                let n = samples.get() + 1;
                samples.set(n);
                if mode == "missing-clock"
                    || (mode == "clock-loss-after-history" && n >= 2)
                    || (mode == "clock-loss-after-replay" && n >= 9)
                {
                    return MemoryChildClock::default();
                }
                MemoryChildClock {
                    unix_s: Some(13),
                    parent_logical_us: Some(if mode == "clock-rollback-after-history" && n >= 2 {
                        99
                    } else {
                        100
                    }),
                    child_logical_us: Some(if mode == "child-expiry-after-history" && n >= 2 {
                        900_000
                    } else {
                        300
                    }),
                }
            };
            let entry =
                unsafe { ChildWorkEntry::authenticated(&p, &request, true, 900_000, &clock) };
            assert!(
                entry
                    .execute_continuation(
                        f.store(),
                        unsafe { ProtectedRoot::open(&root).unwrap() },
                        &f.w,
                        old_head,
                        req,
                        &guest
                    )
                    .is_err(),
                "{mode}"
            );
            for (t, b) in tables.iter().zip(before) {
                assert_eq!(count(&f, t), b, "{mode}: {t}");
            }
            assert_eq!(
                std::fs::read(epoch_slot(&f, &root, 0)).unwrap(),
                old,
                "{mode}"
            );
            assert!(!epoch_slot(&f, &root, 1).exists(), "{mode}");
            if mode == "clock-loss-after-replay" {
                assert_eq!(samples.get(), 9, "post-replay same-writer boundary reached");
            }
            if mode.ends_with("after-history") {
                assert!(samples.get() >= 2, "actual post-history clock sampled");
            }
        }
    }
}
#[test]
fn compiled_child_continuation_preserves_write_only_history() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    f.actor_seed();
    let root = path(&f);
    f.store()
        .memory_provision_grant(&f.write_grant(), Some(10))
        .unwrap();
    let p = parent(&f);
    let first = super::super::work_executor::claim_for(
        &f,
        &p,
        &"d5".repeat(16),
        "synthetic child blue moon note",
        "remember",
    );
    let entry = unsafe { ChildWorkEntry::authenticated(&p, &first, true, 900_000, &now) };
    execute(
        &f,
        &entry,
        unsafe { ProtectedRoot::open(&root).unwrap() },
        "remember",
    )
    .unwrap();
    let request =
        super::super::work_executor::claim_for(&f, &p, &"d7".repeat(16), "blue moon", "recall");
    let old = std::fs::read(epoch_slot(&f, &root, 0)).unwrap();
    let old_head = head(&f, 0);
    let original = DurableStore::open_completed(&epoch_slot(&f, &root, 0)).unwrap();
    let original_files = original.records()[0]["output_files"].clone();
    let inbox = |files: &Value| -> Vec<Value> {
        hex::decode(files["/data/inbox.jsonl"].as_str().unwrap())
            .unwrap()
            .split(|b| *b == b'\n')
            .filter(|row| !row.is_empty())
            .map(|row| serde_json::from_slice(row).unwrap())
            .collect()
    };
    let original_inbox = inbox(&original_files);
    assert_eq!(original_inbox.len(), 1);
    assert_eq!(
        original_inbox[0]["event"]["payload"]["command"]["op"],
        "write"
    );
    drop(original);
    // The old write's deadline/Write grant are integrity, not a fresh write
    // lease. A distinct NEW read must still possess its current Query union.
    f.store()
        .memory_revoke_grant(&f.write_grant(), 2, Some(12))
        .unwrap();
    let clock = || MemoryChildClock {
        unix_s: Some(91),
        ..now()
    };
    let entry = unsafe { ChildWorkEntry::authenticated(&p, &request, true, 900_000, &clock) };
    entry
        .execute_continuation(
            f.store(),
            unsafe { ProtectedRoot::open(&root).unwrap() },
            &f.w,
            old_head,
            next(),
            &digest(&f.wasm),
        )
        .unwrap();
    let epoch1 = std::fs::read(epoch_slot(&f, &root, 1)).unwrap();
    let durable = DurableStore::open_completed(&epoch_slot(&f, &root, 1)).unwrap();
    let files = &durable.records()[0]["output_files"];
    let rows = inbox(files);
    assert_eq!(
        rows.len(),
        2,
        "one old write, one new query; no synthetic query"
    );
    assert_eq!(rows[0], original_inbox[0]);
    assert_eq!(rows[1]["id"], next().id);
    assert_eq!(rows[1]["event"]["payload"]["command"]["op"], "query");
    assert_eq!(rows[1]["event"]["seq"], 1);
    for key in [
        "/code/bin/step.wasm",
        "/code/build/provenance.cbor",
        "/code/memory/seed.json",
    ] {
        assert_eq!(files[key], original_files[key], "{key}");
    }
    let state: Value = serde_json::from_slice(
        &hex::decode(files["/data/memory-state.json"].as_str().unwrap()).unwrap(),
    )
    .unwrap();
    assert!(state["index"].as_str().unwrap().contains("remembered"));
    drop(durable);
    // A third epoch forces full lineage reconstruction across write-only epoch0
    // and read epoch1, rather than merely special-casing the initial count.
    let request2 =
        super::super::work_executor::claim_for(&f, &p, &"d8".repeat(16), "blue moon", "ask");
    let entry = unsafe { ChildWorkEntry::authenticated(&p, &request2, true, 900_000, &clock) };
    let mut req = next();
    req.id = "e8".repeat(16);
    entry
        .execute_continuation(
            f.store(),
            unsafe { ProtectedRoot::open(&root).unwrap() },
            &f.w,
            head(&f, 1),
            req,
            &digest(&f.wasm),
        )
        .unwrap();
    assert_eq!(head(&f, 2).epoch, 2);
    assert_eq!(std::fs::read(epoch_slot(&f, &root, 0)).unwrap(), old);
    assert_eq!(std::fs::read(epoch_slot(&f, &root, 1)).unwrap(), epoch1);
    assert_eq!(count(&f, "scoped_memory_actor_sessions_v1"), 3);
    assert_eq!(
        count(&f, "scoped_memory_writes"),
        1,
        "old write never reapplied"
    );
    assert_eq!(count(&f, "work_memory_children_v1"), 3);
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
