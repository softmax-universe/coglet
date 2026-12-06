//! Real compiled child execution over already-received synthetic Work custody.
//! No transport authentication, private provider, native fast-loop or hosted proof.
use super::*;
#[path = "child_continuation.rs"]
mod continuation;
#[path = "child_disclosure.rs"]
mod disclosure;
#[path = "child_remember.rs"]
mod remember;
use coglet_hub::work_router::{MemoryChildClock, WorkRole};
use coglet_memory_runner::{
    ActorWriteInput,
    session::{ChildWorkEntry, ProtectedRoot},
};
use std::os::unix::fs::PermissionsExt;

fn parent(f: &Fixture) -> Witness {
    let key = SecretKey::generate();
    let target = format!("coglet:{}", key.public());
    let w = Witness {
        target: target.clone(),
        device: SecretKey::generate().public(),
        grant: Grant {
            target: Some(target.clone()),
            ..f.w.grant.clone()
        },
        hub: f.w.hub,
        scope: f.w.scope.clone(),
        delegation_generation: f.w.delegation_generation,
    };
    let authority = Authority::open(f.root.path().join("kernel.db")).unwrap();
    let mut db = f.db();
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    Authority::configure_grant_in(&tx, w.hub, &w.grant, Some(10)).unwrap();
    tx.commit().unwrap();
    authority
        .provision_scope(w.hub, &w.scope, &w.grant)
        .unwrap();
    let statement = json!({"purpose":"delegation","coglet":target,"hub":w.hub.to_string(),"device":w.device.to_string(),"generation":1,"expires":u64::MAX,"methods":["hub.inbox"]});
    let sig = key.sign(&signing::preimage("delegation", &statement).unwrap());
    authority.accept_delegation(w.hub,w.device,&target,&json!({"statement":statement,"signer":key.public().to_string(),"signature":hex::encode(sig.to_bytes())}),||Some(10)).unwrap();
    w
}
fn now() -> MemoryChildClock {
    MemoryChildClock {
        unix_s: Some(11),
        parent_logical_us: Some(100),
        child_logical_us: Some(300),
    }
}
fn path(f: &Fixture) -> PathBuf {
    let p = f.root.path().join("child-session");
    std::fs::create_dir(&p).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o700)).unwrap();
    p
}
fn slot(f: &Fixture, root: &std::path::Path) -> PathBuf {
    root.join(format!(
        "memory-{}-{:04}.wal",
        digest(f.w.target.as_bytes()),
        0
    ))
}
fn write(f: &Fixture) -> ActorWriteInput {
    let mut record = f.records[0].clone();
    record.id = "remembered".into();
    record.text = "synthetic child blue moon note".into();
    record.provenance.origin = Origin::Local;
    ActorWriteInput {
        write: LocalWriteInput {
            id: "e6".repeat(16),
            record,
            expected_revision: None,
        },
        grant_generation: 1,
    }
}
fn plan(f: &Fixture, _kind: &str) -> QueryPlan {
    QueryPlan::prepare_actor(
        &f.template,
        &Index::build(1, f.records.clone()).unwrap(),
        &"e5".repeat(16),
        90,
        "blue moon",
        8,
        &digest(&f.wasm),
        vec![],
    )
    .unwrap()
}
fn execute(
    f: &Fixture,
    entry: &ChildWorkEntry<'_>,
    root: ProtectedRoot,
    kind: &str,
) -> anyhow::Result<()> {
    if kind == "remember" {
        entry.execute_remember_initial(
            f.store(),
            root,
            &f.w,
            &f.template,
            &Index::build(1, f.records.clone()).unwrap(),
            &"e5".repeat(16),
            90,
            write(f),
            &digest(&f.wasm),
        )
    } else {
        entry.execute_initial(f.store(), root, &f.w, plan(f, kind), &digest(&f.wasm))
    }
}
fn count(f: &Fixture, table: &str) -> i64 {
    f.db()
        .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}
fn seq(f: &Fixture) -> i64 {
    f.db()
        .query_row(
            "SELECT COALESCE(MAX(sequence),-1) FROM scoped_memory_runtime",
            [],
            |r| r.get(0),
        )
        .unwrap()
}

#[test]
fn compiled_fresh_child_never_resets_or_adopts_existing_original_session() {
    use coglet_memory_runner::session::Session;
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    f.actor_seed();
    f.store()
        .memory_provision_grant(&f.write_grant(), Some(10))
        .unwrap();
    let root = path(&f);
    let (session, _, head) = Session::create(
        f.store(),
        unsafe { ProtectedRoot::open(&root).unwrap() },
        &f.w,
        f.actor_plan(1),
        || Some(11),
    )
    .unwrap();
    drop(session);
    let wal = slot(&f, &root);
    let original_wal = std::fs::read(&wal).unwrap();
    let parent = parent(&f);
    let request =
        super::work_executor::claim_for(&f, &parent, &"d5".repeat(16), "blue moon", "recall");
    let tables = [
        "audit",
        "work_memory_children_v1",
        "work_memory_child_clocks_v1",
        "scoped_memory_actor_sessions_v1",
        "scoped_memory_capsule_commands_v1",
        "scoped_memory_records",
        "scoped_memory_runtime",
        "scoped_memory_epochs",
    ];
    let before: Vec<_> = tables.iter().map(|t| count(&f, t)).collect();
    let entry = unsafe { ChildWorkEntry::authenticated(&parent, &request, true, 900_000, &now) };
    assert!(
        execute(
            &f,
            &entry,
            unsafe { ProtectedRoot::open(&root).unwrap() },
            "recall"
        )
        .is_err()
    );
    for (table, before) in tables.iter().zip(before) {
        assert_eq!(count(&f, table), before, "{table}");
    }
    assert_eq!(std::fs::read(&wal).unwrap(), original_wal);
    assert_eq!(seq(&f), 3);
    assert_eq!(
        f.store()
            .work_router_state(WorkRole::Executor, request["request"].as_str().unwrap())
            .unwrap()
            .as_deref(),
        Some("claimed")
    );
    // Failure did not create child ownership or poison the retained original:
    // its independent legacy current-history positive still succeeds.
    assert!(
        f.store()
            .memory_session_history(
                &f.w,
                &coglet_hub::memory_boundary::SessionRequest {
                    id: "e9".repeat(16),
                    deadline_unix_s: 90,
                    head,
                    additions: vec![],
                },
                || Some(12),
            )
            .is_ok()
    );
}

#[test]
fn compiled_child_completed_history_refuses_fresh_same_target_work_after_parent_revoke() {
    use coglet_hub::memory_boundary::{ActorSession, Intent, Purpose, RuntimePin};
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    f.actor_seed();
    let parent = parent(&f);
    let original =
        super::work_executor::claim_for(&f, &parent, &"d5".repeat(16), "blue moon", "recall");
    let root = path(&f);
    let entry = unsafe { ChildWorkEntry::authenticated(&parent, &original, true, 900_000, &now) };
    execute(
        &f,
        &entry,
        unsafe { ProtectedRoot::open(&root).unwrap() },
        "recall",
    )
    .unwrap();
    assert_eq!(seq(&f), 3);
    let wal = slot(&f, &root);
    let before_wal = std::fs::read(&wal).unwrap();
    let completed: Value = serde_json::from_str(
        &f.db()
            .query_row(
                "SELECT body FROM scoped_memory_runtime WHERE sequence=3",
                [],
                |r| r.get::<_, String>(0),
            )
            .unwrap(),
    )
    .unwrap();
    let previous: RuntimePin = serde_json::from_value(completed["pin"].clone()).unwrap();
    Authority::open(f.root.path().join("kernel.db"))
        .unwrap()
        .revoke_delegation(parent.hub, &parent.target)
        .unwrap();
    // A different, independently authorized same-target Work route cannot adopt
    // completed child history after the original parent loses its delegation.
    // Only already-received Work metadata is fixture-seeded; the predecessor
    // was actually run and fully replayed by the compiled child entry above.
    let request =
        super::work_executor::claim_for(&f, &f.w, &"e8".repeat(16), "blue moon", "recall");
    let intent = Intent {
        id: request["request"].as_str().unwrap().into(),
        command_digest: digest(b"{}"),
        corpus_revision: digest(
            &Index::build(1, f.records.clone())
                .unwrap()
                .encode()
                .unwrap(),
        ),
        deadline_unix_s: 90,
        purpose: Purpose::Query,
    };
    let session = ActorSession {
        epoch: 1,
        parent: Some(previous.clone()),
        guest: digest(&f.wasm),
        runtime: previous,
    };
    let tables = [
        "audit",
        "work_memory_attempts_v1",
        "scoped_memory_actor_sessions_v1",
        "scoped_memory_intents",
        "scoped_memory_writes",
        "scoped_memory_records",
        "scoped_memory_dependencies",
        "scoped_memory_epochs",
    ];
    let before: Vec<_> = tables.iter().map(|t| count(&f, t)).collect();
    assert!(
        f.store()
            .work_memory_admit(
                &f.w,
                &intent.id,
                &request,
                &intent,
                &session,
                b"{}",
                &[],
                &[],
                &[],
                true,
                || coglet_hub::work_router::WorkClock {
                    unix_s: Some(12),
                    logical_us: Some(100)
                },
            )
            .is_err(),
        "fresh same-target Work must not adopt the original child's completed history"
    );
    for (table, before) in tables.iter().zip(before) {
        assert_eq!(count(&f, table), before, "{table}");
    }
    assert_eq!(std::fs::read(&wal).unwrap(), before_wal);
    assert_eq!(
        f.store()
            .work_router_state(WorkRole::Executor, &intent.id)
            .unwrap()
            .as_deref(),
        Some("claimed")
    );
}

#[test]
fn compiled_independent_child_remember_recall_replay_and_no_parent_success() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    for kind in ["remember", "recall", "ask"] {
        let f = Fixture::new();
        f.actor_seed();
        f.store()
            .memory_provision_grant(&f.write_grant(), Some(10))
            .unwrap();
        let parent = parent(&f);
        assert_ne!(parent.target, f.w.target);
        let request = super::work_executor::claim_for(
            &f,
            &parent,
            &"d5".repeat(16),
            if kind == "remember" {
                "synthetic child blue moon note"
            } else {
                "blue moon"
            },
            kind,
        );
        let root = path(&f);
        let clock = now;
        let entry =
            unsafe { ChildWorkEntry::authenticated(&parent, &request, true, 900_000, &clock) };
        execute(
            &f,
            &entry,
            unsafe { ProtectedRoot::open(&root).unwrap() },
            kind,
        )
        .unwrap();
        assert_eq!(seq(&f), 3);
        assert_eq!(count(&f, "work_memory_children_v1"), 1);
        assert_eq!(count(&f, "work_memory_children_consumed_v1"), 1);
        assert_eq!(
            count(&f, "scoped_memory_writes"),
            if kind == "remember" { 1 } else { 0 }
        );
        assert_eq!(
            f.store()
                .work_router_state(WorkRole::Executor, request["request"].as_str().unwrap())
                .unwrap()
                .as_deref(),
            Some("assigned")
        );
        let wal = slot(&f, &root);
        let original = std::fs::read(&wal).unwrap();
        let durable = DurableStore::open_completed(&wal).unwrap();
        assert_eq!(durable.records().len(), 1);
        let output = &durable.records()[0]["output_files"];
        let state: Value = serde_json::from_slice(
            &hex::decode(output["/data/memory-state.json"].as_str().unwrap()).unwrap(),
        )
        .unwrap();
        let index: Value = serde_json::from_str(state["index"].as_str().unwrap()).unwrap();
        let remembered = index["records"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == "remembered");
        if kind == "remember" {
            assert_eq!(
                remembered.unwrap()["text"],
                "synthetic child blue moon note"
            );
        } else {
            assert!(remembered.is_none());
        }
        let candidates: Value = serde_json::from_slice(
            &hex::decode(output["/data/memory-candidates.json"].as_str().unwrap()).unwrap(),
        )
        .unwrap();
        if kind == "remember" {
            assert!(
                candidates["replies"].as_array().unwrap().is_empty(),
                "write-only remember has no query output"
            );
        } else {
            assert_eq!(
                candidates["replies"][0]["candidates"][0]["id"],
                "authorized"
            );
        }
        let setup = durable.state().unwrap()["runtime"]["initial_setup"].clone();
        let mut replay = Runtime::from_fixture(&setup).unwrap();
        let mut engine = NativeEngine::new(
            f.wasm.clone(),
            &setup["manifest"]["budgets"],
            32000000,
            262144,
        )
        .unwrap();
        assert_eq!(
            replay.replay(durable.records(), &mut engine).unwrap(),
            vec![
                durable.records()[0]["output_hash"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            ]
        );
        drop(engine);
        drop(durable);
        let pin: coglet_hub::memory_boundary::RuntimePin = serde_json::from_value(
            serde_json::from_str::<Value>(
                &f.db()
                    .query_row(
                        "SELECT body FROM scoped_memory_runtime WHERE sequence=3",
                        [],
                        |r| r.get::<_, String>(0),
                    )
                    .unwrap(),
            )
            .unwrap()["pin"]
                .clone(),
        )
        .unwrap();
        let head = coglet_hub::memory_boundary::SessionHead { epoch: 0, pin };
        let fence = coglet_hub::memory_boundary::SessionRequest {
            id: "e7".repeat(16),
            deadline_unix_s: 90,
            head: head.clone(),
            additions: vec![],
        };
        assert!(
            f.store()
                .memory_session_history(&f.w, &fence, || Some(12))
                .is_err(),
            "raw history cannot export child command/preparation"
        );
        let legacy = coglet_memory_runner::session::Session::open(
            f.store(),
            unsafe { ProtectedRoot::open(&root).unwrap() },
            &digest(&f.wasm),
        );
        assert!(
            legacy
                .advance(
                    &f.w,
                    head,
                    coglet_memory_runner::ContinuationRequest {
                        id: fence.id,
                        deadline_unix_s: 90,
                        query: "blue moon".into(),
                        limit: 8,
                        writes: vec![]
                    },
                    || Some(12)
                )
                .is_err(),
            "legacy continuation cannot adopt child history"
        );
        assert_eq!(std::fs::read(&wal).unwrap(), original);
        assert_eq!(count(&f, "scoped_memory_epochs"), 0);
        assert!(
            execute(
                &f,
                &entry,
                unsafe { ProtectedRoot::open(&root).unwrap() },
                kind
            )
            .is_err()
        );
        assert_eq!(
            std::fs::read(&wal).unwrap(),
            original,
            "no replay under original or replacement attempt"
        );
        assert!(
            f.store()
                .work_memory_refuse_legacy(&f.w.target, &"e5".repeat(16))
                .is_err()
        );
    }
}

#[test]
fn compiled_child_semantics_and_independent_grant_refuse_before_admission_or_wal() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    for mode in [
        "text",
        "kind",
        "query",
        "write",
        "parent-time",
        "child-time",
        "child-deadline",
    ] {
        let f = Fixture::new();
        f.actor_seed();
        f.store()
            .memory_provision_grant(&f.write_grant(), Some(10))
            .unwrap();
        let parent = parent(&f);
        let kind = if mode == "write" {
            "remember"
        } else {
            "recall"
        };
        let text = if mode == "text" {
            "other text"
        } else if kind == "remember" {
            "synthetic child blue moon note"
        } else {
            "blue moon"
        };
        let request = super::work_executor::claim_for(
            &f,
            &parent,
            &"d5".repeat(16),
            text,
            if mode == "kind" { "remember" } else { kind },
        );
        if mode == "query" {
            f.store()
                .memory_revoke_grant(&f.access, 2, Some(10))
                .unwrap();
        }
        if mode == "write" {
            f.store()
                .memory_revoke_grant(&f.write_grant(), 2, Some(10))
                .unwrap();
        }
        let root = path(&f);
        let clock = || {
            let mut n = now();
            match mode {
                "parent-time" => n.unix_s = None,
                "child-time" => n.child_logical_us = None,
                "child-deadline" => n.child_logical_us = Some(900_000),
                _ => (),
            }
            n
        };
        let entry =
            unsafe { ChildWorkEntry::authenticated(&parent, &request, true, 900_000, &clock) };
        assert!(
            execute(
                &f,
                &entry,
                unsafe { ProtectedRoot::open(&root).unwrap() },
                kind
            )
            .is_err(),
            "{mode}"
        );
        assert_eq!(count(&f, "work_memory_children_v1"), 0, "{mode}");
        assert_eq!(seq(&f), -1, "{mode}");
        assert!(!slot(&f, &root).exists(), "{mode}");
    }
}

#[test]
fn compiled_child_clock_loss_after_install_and_begin_never_reexecutes() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    for cut in [1, 2] {
        let f = Fixture::new();
        f.actor_seed();
        let parent = parent(&f);
        let request =
            super::work_executor::claim_for(&f, &parent, &"d5".repeat(16), "blue moon", "recall");
        let root = path(&f);
        // Independent read-only connection observes committed boundaries only;
        // no nested writer or synthetic runtime effect is used by this hook.
        let clock = || {
            let mut n = now();
            if seq(&f) >= cut {
                n.child_logical_us = None;
            }
            n
        };
        let entry =
            unsafe { ChildWorkEntry::authenticated(&parent, &request, true, 900_000, &clock) };
        let result = execute(
            &f,
            &entry,
            unsafe { ProtectedRoot::open(&root).unwrap() },
            "recall",
        );
        assert!(result.is_err(), "cut {cut}");
        assert_eq!(seq(&f), cut, "cut {cut}, original error: {result:?}");
        let wal = slot(&f, &root);
        let durable = DurableStore::open_completed(&wal).unwrap();
        assert!(durable.records().is_empty(), "cut {cut} must precede guest");
        drop(durable);
        let original = std::fs::read(&wal).unwrap();
        let entry =
            unsafe { ChildWorkEntry::authenticated(&parent, &request, true, 900_000, &now) };
        assert!(
            execute(
                &f,
                &entry,
                unsafe { ProtectedRoot::open(&root).unwrap() },
                "recall"
            )
            .is_err()
        );
        assert_eq!(std::fs::read(&wal).unwrap(), original);
    }
}
#[test]
fn compiled_child_completion_audit_failure_retains_original_uncertainty() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    f.actor_seed();
    let parent = parent(&f);
    let request =
        super::work_executor::claim_for(&f, &parent, &"d5".repeat(16), "blue moon", "recall");
    let root = path(&f);
    f.db().execute_batch("CREATE TRIGGER fail_child_finish BEFORE INSERT ON audit WHEN json_extract(NEW.record,'$.method')='work.child.memory.runtime' BEGIN SELECT RAISE(ABORT,'child finish audit failure'); END").unwrap();
    let entry = unsafe { ChildWorkEntry::authenticated(&parent, &request, true, 900_000, &now) };
    assert!(
        execute(
            &f,
            &entry,
            unsafe { ProtectedRoot::open(&root).unwrap() },
            "recall"
        )
        .is_err()
    );
    assert_eq!(
        seq(&f),
        2,
        "committed unresolved begin must survive completion rollback"
    );
    let wal = slot(&f, &root);
    let durable = DurableStore::open_completed(&wal).unwrap();
    assert_eq!(
        durable.records().len(),
        1,
        "real guest effect preceded failed Store completion"
    );
    assert_eq!(durable.records()[0]["status"], "committed");
    drop(durable);
    let original = std::fs::read(&wal).unwrap();
    f.db()
        .execute_batch("DROP TRIGGER fail_child_finish")
        .unwrap();
    assert!(
        execute(
            &f,
            &entry,
            unsafe { ProtectedRoot::open(&root).unwrap() },
            "recall"
        )
        .is_err()
    );
    assert_eq!(
        std::fs::read(&wal).unwrap(),
        original,
        "failed original attempt cannot replay"
    );
    assert_eq!(seq(&f), 2);
}
#[test]
fn compiled_child_post_engine_check_precedes_new_guest_wal_effect() {
    use std::cell::Cell;
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    for kind in ["remember", "recall"] {
        let f = Fixture::new();
        f.actor_seed();
        f.store()
            .memory_provision_grant(&f.write_grant(), Some(10))
            .unwrap();
        let parent = parent(&f);
        let request = super::work_executor::claim_for(
            &f,
            &parent,
            &"d5".repeat(16),
            if kind == "remember" {
                "synthetic child blue moon note"
            } else {
                "blue moon"
            },
            kind,
        );
        let root = path(&f);
        let run_samples = Cell::new(0);
        let expired = Cell::new(false);
        // Count ONLY after the real unresolved begin has committed. The actual
        // execution callback has samples: live, clocks, outer check, pre-engine,
        // POST-engine. Expire at the latter, not at admission/begin. Removing
        // only checked_preparation's post check moves refusal AFTER run_next;
        // this test then catches a real compiled write in the WAL.
        let clock = || {
            let mut n = now();
            if seq(&f) == 2 {
                run_samples.set(run_samples.get() + 1);
                if run_samples.get() >= 5 {
                    expired.set(true);
                    n.child_logical_us = Some(900_000);
                }
            }
            n
        };
        let entry =
            unsafe { ChildWorkEntry::authenticated(&parent, &request, true, 900_000, &clock) };
        assert!(
            execute(
                &f,
                &entry,
                unsafe { ProtectedRoot::open(&root).unwrap() },
                kind
            )
            .is_err()
        );
        assert!(expired.get(), "{kind}: reach actual post-engine boundary");
        assert_eq!(run_samples.get(), 5, "{kind}: no later callback boundary");
        assert_eq!(seq(&f), 2, "original unresolved begin remains");
        let wal = slot(&f, &root);
        let durable = DurableStore::open_completed(&wal).unwrap();
        assert!(
            durable.records().is_empty(),
            "{kind}: post-engine refusal must precede actual guest WAL effects"
        );
        drop(durable);
        let original = std::fs::read(&wal).unwrap();
        let entry =
            unsafe { ChildWorkEntry::authenticated(&parent, &request, true, 900_000, &now) };
        assert!(
            execute(
                &f,
                &entry,
                unsafe { ProtectedRoot::open(&root).unwrap() },
                kind
            )
            .is_err()
        );
        assert_eq!(
            std::fs::read(&wal).unwrap(),
            original,
            "no retry of original uncertain attempt"
        );
        assert_eq!(
            f.store()
                .work_router_state(WorkRole::Executor, request["request"].as_str().unwrap())
                .unwrap()
                .as_deref(),
            Some("assigned")
        );
    }
}
#[test]
fn compiled_child_original_receipt_rechecks_current_authorities_without_wal_effects() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    for mode in [
        "valid",
        "parent-revoked",
        "child-revoked",
        "query-revoked",
        "write-revoked",
        "deadline",
        "parent-clock",
        "child-clock",
        "changed-request",
        "missing-receipt",
        "wrong-receipt",
        "postload-clock",
        "stale-head",
    ] {
        let f = Fixture::new();
        f.actor_seed();
        f.store()
            .memory_provision_grant(&f.write_grant(), Some(10))
            .unwrap();
        let parent = parent(&f);
        let mut request = super::work_executor::claim_for(
            &f,
            &parent,
            &"d5".repeat(16),
            "synthetic child blue moon note",
            "remember",
        );
        let root = path(&f);
        let entry =
            unsafe { ChildWorkEntry::authenticated(&parent, &request, true, 900_000, &now) };
        execute(
            &f,
            &entry,
            unsafe { ProtectedRoot::open(&root).unwrap() },
            "remember",
        )
        .unwrap();
        assert_eq!(count(&f, "work_memory_child_receipts_v1"), 1);
        let wal = slot(&f, &root);
        let before = std::fs::read(&wal).unwrap();
        let mut time = now();
        match mode {
            "parent-revoked" | "child-revoked" => {
                Authority::open(f.root.path().join("kernel.db"))
                    .unwrap()
                    .revoke_delegation(
                        parent.hub,
                        if mode == "parent-revoked" {
                            &parent.target
                        } else {
                            &f.w.target
                        },
                    )
                    .unwrap();
            }
            "query-revoked" => {
                f.store()
                    .memory_revoke_grant(&f.access, 2, Some(11))
                    .unwrap();
            }
            "write-revoked" => {
                f.store()
                    .memory_revoke_grant(&f.write_grant(), 2, Some(11))
                    .unwrap();
            }
            "deadline" => time.unix_s = Some(90),
            "parent-clock" => time.parent_logical_us = None,
            "child-clock" => time.child_logical_us = Some(900_000),
            "changed-request" => request["text"] = json!("different"),
            "missing-receipt" => {
                f.db().execute_batch("DROP TRIGGER work_memory_child_receipts_d; DELETE FROM work_memory_child_receipts_v1;").unwrap();
            }
            "wrong-receipt" => {
                f.db().execute_batch("DROP TRIGGER work_memory_child_receipts_u; UPDATE work_memory_child_receipts_v1 SET body='{}';").unwrap();
            }
            "stale-head" => {
                let next = super::work_executor::claim_for(
                    &f,
                    &parent,
                    &"d7".repeat(16),
                    "blue moon",
                    "recall",
                );
                let entry =
                    unsafe { ChildWorkEntry::authenticated(&parent, &next, true, 900_000, &now) };
                entry
                    .execute_continuation(
                        f.store(),
                        unsafe { ProtectedRoot::open(&root).unwrap() },
                        &f.w,
                        continuation::head(&f, 0),
                        coglet_memory_runner::ContinuationRequest {
                            id: "e7".repeat(16),
                            deadline_unix_s: 90,
                            query: "blue moon".into(),
                            limit: 8,
                            writes: vec![],
                        },
                        &digest(&f.wasm),
                    )
                    .unwrap();
                assert!(
                    f.store()
                        .work_child_memory_receipt(&parent, &f.w, &next, true, now)
                        .is_ok()
                );
            }
            _ => {}
        }
        let samples = std::cell::Cell::new(0);
        let result = f
            .store()
            .work_child_memory_receipt(&parent, &f.w, &request, true, || {
                samples.set(samples.get() + 1);
                if mode == "postload-clock" && samples.get() > 1 {
                    MemoryChildClock {
                        child_logical_us: Some(900_000),
                        ..time
                    }
                } else {
                    time
                }
            });
        assert_eq!(result.is_ok(), mode == "valid", "{mode}");
        if mode == "valid" {
            for sql in [
                "UPDATE work_memory_child_receipts_v1 SET body=body",
                "DELETE FROM work_memory_child_receipts_v1",
                "INSERT OR REPLACE INTO work_memory_child_receipts_v1 SELECT * FROM work_memory_child_receipts_v1",
            ] {
                assert!(f.db().execute_batch(sql).is_err(), "immutable: {sql}");
            }
            for _ in 0..2 {
                assert!(
                    f.store()
                        .work_child_memory_receipt(&parent, &f.w, &request, true, now)
                        .is_ok()
                );
            }
            assert!(!before.is_empty());
        }
        assert_eq!(
            seq(&f),
            3,
            "{mode}: no runtime transition from receipt readback"
        );
        assert_eq!(
            std::fs::read(&wal).unwrap(),
            before,
            "{mode}: no native execution or WAL mutation"
        );
        assert_eq!(
            f.store()
                .work_router_state(WorkRole::Executor, request["request"].as_str().unwrap())
                .unwrap()
                .as_deref(),
            Some("assigned")
        );
    }
}

#[test]
fn compiled_child_receipt_insert_failure_never_reconciles_or_retries_uncertain_effect() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    f.actor_seed();
    let parent = parent(&f);
    let request =
        super::work_executor::claim_for(&f, &parent, &"d5".repeat(16), "blue moon", "recall");
    let root = path(&f);
    f.db().execute_batch("CREATE TRIGGER fail_receipt BEFORE INSERT ON work_memory_child_receipts_v1 BEGIN SELECT RAISE(ABORT,'injected original receipt failure'); END;").unwrap();
    let entry = unsafe { ChildWorkEntry::authenticated(&parent, &request, true, 900_000, &now) };
    assert!(
        execute(
            &f,
            &entry,
            unsafe { ProtectedRoot::open(&root).unwrap() },
            "recall"
        )
        .is_err()
    );
    assert_eq!(seq(&f), 2);
    assert_eq!(count(&f, "work_memory_child_receipts_v1"), 0);
    let wal = slot(&f, &root);
    let durable = DurableStore::open_completed(&wal).unwrap();
    assert_eq!(
        durable.records().len(),
        1,
        "actual compiled effect preceded failed receipt commit"
    );
    drop(durable);
    let before = std::fs::read(&wal).unwrap();
    f.db().execute_batch("DROP TRIGGER fail_receipt").unwrap();
    assert!(
        f.store()
            .work_child_memory_receipt(&parent, &f.w, &request, true, now)
            .is_err()
    );
    assert!(
        execute(
            &f,
            &entry,
            unsafe { ProtectedRoot::open(&root).unwrap() },
            "recall"
        )
        .is_err()
    );
    assert_eq!(std::fs::read(&wal).unwrap(), before);
    assert_eq!(seq(&f), 2);
    assert_eq!(count(&f, "work_memory_child_receipts_v1"), 0);
}
#[test]
fn compiled_child_retained_runtime_owns_original_locks_and_rechecks_before_observation() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    for kind in ["recall", "ask", "remember"] {
        for mode in [
            "valid",
            "parent-revoke",
            "child-revoke",
            "query-revoke",
            "missing-clock",
            "post-observation-expiry",
        ] {
            let f = Fixture::new();
            f.actor_seed();
            f.store()
                .memory_provision_grant(&f.write_grant(), Some(10))
                .unwrap();
            let parent = parent(&f);
            let request = super::work_executor::claim_for(
                &f,
                &parent,
                &"d5".repeat(16),
                if kind == "remember" {
                    "synthetic child blue moon note"
                } else {
                    "blue moon"
                },
                kind,
            );
            let root = path(&f);
            let entry =
                unsafe { ChildWorkEntry::authenticated(&parent, &request, true, 900_000, &now) };
            let protected = unsafe { ProtectedRoot::open(&root).unwrap() };
            let mut owner = if kind == "remember" {
                entry.execute_remember_initial_retained(
                    f.store(),
                    protected,
                    &f.w,
                    &f.template,
                    &Index::build(1, f.records.clone()).unwrap(),
                    &"e5".repeat(16),
                    90,
                    write(&f),
                    &digest(&f.wasm),
                )
            } else {
                entry.execute_initial_retained(
                    f.store(),
                    protected,
                    &f.w,
                    plan(&f, kind),
                    &digest(&f.wasm),
                )
            }
            .unwrap();
            // Compare projection to independently retained ORIGINAL command and
            // verified completion, not to another caller-supplied pin.
            let command: Vec<u8> = f.db().query_row(
                "SELECT bytes FROM scoped_memory_capsule_commands_v1 WHERE target=?1 AND key=?2",
                rusqlite::params![f.w.target, "e5".repeat(16)], |r| r.get(0),
            ).unwrap();
            let command: Value = serde_json::from_slice(&command).unwrap();
            let receipt: String = f
                .db()
                .query_row(
                    "SELECT body FROM work_memory_child_receipts_v1 WHERE request=?1",
                    [request["request"].as_str().unwrap()],
                    |r| r.get(0),
                )
                .unwrap();
            let receipt: Value = serde_json::from_str(&receipt).unwrap();
            assert_eq!(owner.original_operation(), "e5".repeat(16));
            assert_ne!(
                owner.original_operation(),
                request["request"].as_str().unwrap()
            );
            let original = owner.original_pin().clone();
            assert_eq!(serde_json::to_value(&original).unwrap(), receipt["pin"]);
            assert_eq!(
                original.configuration,
                digest(&serde_json::to_vec(&command["setup"]).unwrap())
            );
            // Copies are plain metadata; changing them cannot mutate the owner.
            let mut detached = original.clone();
            detached.configuration = "00".repeat(32);
            detached.snapshot = "11".repeat(32);
            detached.trace = "22".repeat(32);
            assert_ne!(owner.original_pin(), &detached);
            let wal = slot(&f, &root);
            let before = std::fs::read(&wal).unwrap();
            assert!(
                unsafe { ProtectedRoot::open(&root) }.is_err(),
                "{kind}/{mode}: permanent root still held"
            );
            assert!(
                DurableStore::open_completed(&wal).is_err(),
                "{kind}/{mode}: actual original WAL owner held"
            );
            assert!(
                f.store()
                    .work_child_memory_current_check(&mut owner, &parent, &f.w, &request, true, now)
                    .is_ok()
            );
            match mode {
                "parent-revoke" | "child-revoke" => {
                    Authority::open(f.root.path().join("kernel.db"))
                        .unwrap()
                        .revoke_delegation(
                            parent.hub,
                            if mode == "parent-revoke" {
                                &parent.target
                            } else {
                                &f.w.target
                            },
                        )
                        .unwrap()
                }
                "query-revoke" => {
                    f.store()
                        .memory_revoke_grant(&f.access, 2, Some(11))
                        .unwrap();
                }
                _ => {}
            }
            let samples = std::cell::Cell::new(0);
            let clock = || {
                samples.set(samples.get() + 1);
                if mode == "missing-clock" {
                    return MemoryChildClock::default();
                }
                if mode == "post-observation-expiry" && samples.get() >= 2 {
                    return MemoryChildClock {
                        child_logical_us: Some(900_000),
                        ..now()
                    };
                }
                now()
            };
            assert_eq!(
                f.store()
                    .work_child_memory_current_check(
                        &mut owner, &parent, &f.w, &request, true, clock
                    )
                    .is_ok(),
                mode == "valid",
                "{kind}/{mode}"
            );
            if mode == "post-observation-expiry" {
                assert_eq!(samples.get(), 2);
            }
            assert_eq!(owner.original_operation(), "e5".repeat(16));
            assert_eq!(
                owner.original_pin(),
                &original,
                "{kind}/{mode}: immutable metadata remains historical, never an authorization lease"
            );
            assert_eq!(
                std::fs::read(&wal).unwrap(),
                before,
                "{kind}/{mode}: observation has no WAL effect"
            );
            assert_eq!(seq(&f), 3);
            assert!(unsafe { ProtectedRoot::open(&root) }.is_err());
            drop(owner);
            let protected = unsafe { ProtectedRoot::open(&root).unwrap() };
            let durable = DurableStore::open_completed(&wal).unwrap();
            assert_eq!(durable.records().len(), 1);
            drop(durable);
            assert_eq!(std::fs::read(&wal).unwrap(), before);
            let retry = if kind == "remember" {
                entry.execute_remember_initial_retained(
                    f.store(),
                    protected,
                    &f.w,
                    &f.template,
                    &Index::build(1, f.records.clone()).unwrap(),
                    &"e5".repeat(16),
                    90,
                    write(&f),
                    &digest(&f.wasm),
                )
            } else {
                entry.execute_initial_retained(
                    f.store(),
                    protected,
                    &f.w,
                    plan(&f, kind),
                    &digest(&f.wasm),
                )
            };
            assert!(
                retry.is_err(),
                "owner loss is not permission to retry/adopt original command"
            );
            assert_eq!(std::fs::read(&wal).unwrap(), before);
        }
    }
}
