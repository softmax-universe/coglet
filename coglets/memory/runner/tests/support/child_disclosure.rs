//! Actual compiled source owner + immutable provenance, NOT native destination.
use super::*;
use coglet_hub::{
    memory_boundary::{AccessGrant, Intent, Purpose, SourceBinding},
    work_router::MemoryChildRuntime,
};

fn provision(f: &Fixture, dest: &Witness) -> (Intent, AccessGrant, AccessGrant, AccessGrant) {
    let p = Purpose::ProviderDisclosure {
        provider: "synthetic-provider".into(),
    };
    let source_provider = AccessGrant {
        purpose: p.clone(),
        ..f.access.clone()
    };
    let destination_source = SourceBinding {
        source: "synthetic-destination".into(),
        target: dest.target.clone(),
        ..f.source.clone()
    };
    let destination_query = AccessGrant {
        source: destination_source.clone(),
        actor: dest.scope.actor.clone(),
        ..f.access.clone()
    };
    let destination_provider = AccessGrant {
        purpose: p.clone(),
        ..destination_query.clone()
    };
    f.store().memory_bind_source(&destination_source).unwrap();
    for grant in [&source_provider, &destination_query, &destination_provider] {
        f.store().memory_provision_grant(grant, Some(11)).unwrap();
    }
    f.store()
        .memory_append_dependencies(dest, &Purpose::Query, &[destination_source], Some(11))
        .unwrap();
    (
        Intent {
            id: "a7".repeat(16),
            command_digest: "b7".repeat(32),
            corpus_revision: "c7".repeat(32),
            deadline_unix_s: 90,
            purpose: p,
        },
        source_provider,
        destination_query,
        destination_provider,
    )
}
fn extra_union(f: &Fixture, witness: &Witness, name: &str) -> (AccessGrant, AccessGrant) {
    let source = SourceBinding {
        source: name.into(),
        target: witness.target.clone(),
        ..f.source.clone()
    };
    let query = AccessGrant {
        source: source.clone(),
        actor: witness.scope.actor.clone(),
        ..f.access.clone()
    };
    let provider = AccessGrant {
        purpose: Purpose::ProviderDisclosure {
            provider: "synthetic-provider".into(),
        },
        ..query.clone()
    };
    f.store().memory_bind_source(&source).unwrap();
    f.store().memory_provision_grant(&query, Some(11)).unwrap();
    f.store()
        .memory_provision_grant(&provider, Some(11))
        .unwrap();
    f.store()
        .memory_append_dependencies(witness, &Purpose::Query, &[source], Some(11))
        .unwrap();
    (query, provider)
}

fn original(
    f: &Fixture,
    parent: &Witness,
    request: &Value,
    root: &std::path::Path,
) -> MemoryChildRuntime<ProtectedRoot> {
    unsafe { ChildWorkEntry::authenticated(parent, request, true, 900_000, &now) }
        .execute_initial_retained(
            f.store(),
            unsafe { ProtectedRoot::open(root).unwrap() },
            &f.w,
            plan(f, "ask"),
            &digest(&f.wasm),
        )
        .unwrap()
}
fn destination_child(f: &Fixture, dest: &Witness) -> anyhow::Result<()> {
    let parent = super::parent(f);
    let request =
        super::super::work_executor::claim_for(f, &parent, &"d6".repeat(16), "blue moon", "ask");
    let mut template = f.template.clone();
    template["manifest"]["id"] = json!(dest.target);
    let mut records = f.records.clone();
    records[0].provenance.source_id = "synthetic-destination".into();
    let plan = QueryPlan::prepare_actor(
        &template,
        &Index::build(1, records).unwrap(),
        &"a8".repeat(16),
        90,
        "blue moon",
        8,
        &digest(&f.wasm),
        vec![],
    )
    .unwrap();
    let path = f.root.path().join("destination-child");
    std::fs::create_dir(&path).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    unsafe { ChildWorkEntry::authenticated(&parent, &request, true, 900_000, &now) }
        .execute_initial(
            f.store(),
            unsafe { ProtectedRoot::open(&path).unwrap() },
            dest,
            plan,
            &digest(&f.wasm),
        )
}

fn revoke(f: &Fixture, w: &Witness) {
    Authority::open(f.root.path().join("kernel.db"))
        .unwrap()
        .revoke_delegation(w.hub, &w.target)
        .unwrap();
}

#[test]
fn compiled_child_disclosure_admits_full_original_union_without_bytes_or_native_receipt() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    for mode in [
        "valid",
        "source-provider",
        "destination-query",
        "destination-provider",
        "unselected-source-provider",
        "unselected-destination-query",
        "unselected-destination-provider",
        "parent",
        "source",
        "destination",
        "expired",
        "clock",
        "audit-suppressed",
        "insert-suppressed",
        "wrong-kind",
    ] {
        let f = Fixture::new();
        f.actor_seed();
        let parent = super::parent(&f);
        let dest = super::parent(&f);
        let request = super::super::work_executor::claim_for(
            &f,
            &parent,
            &"d5".repeat(16),
            "blue moon",
            "ask",
        );
        let root = path(&f);
        let (intent, sp, dq, dp) = provision(&f, &dest);
        let (_, sp2) = extra_union(&f, &f.w, "unselected-source");
        let (dq2, dp2) = extra_union(&f, &dest, "unselected-destination");
        let owner = original(&f, &parent, &request, &root);
        let pin = owner.original_pin().clone();
        let wal = slot(&f, &root);
        let before = std::fs::read(&wal).unwrap();
        match mode {
            "source-provider"=>f.store().memory_revoke_grant(&sp,2,Some(11)).unwrap(),
            "destination-query"=>f.store().memory_revoke_grant(&dq,2,Some(11)).unwrap(),
            "destination-provider"=>f.store().memory_revoke_grant(&dp,2,Some(11)).unwrap(),
            "unselected-source-provider"=>f.store().memory_revoke_grant(&sp2,2,Some(11)).unwrap(),
            "unselected-destination-query"=>f.store().memory_revoke_grant(&dq2,2,Some(11)).unwrap(),
            "unselected-destination-provider"=>f.store().memory_revoke_grant(&dp2,2,Some(11)).unwrap(),
            "parent"=>revoke(&f,&parent), "source"=>revoke(&f,&f.w), "destination"=>revoke(&f,&dest),
            "audit-suppressed"=>f.db().execute_batch("CREATE TRIGGER fail_disclosure_audit BEFORE INSERT ON audit WHEN json_extract(NEW.record,'$.method')='work.child.memory.disclosure' BEGIN SELECT RAISE(IGNORE); END;").unwrap(),
            "insert-suppressed"=>f.db().execute_batch("CREATE TRIGGER fail_disclosure_insert BEFORE INSERT ON work_memory_child_disclosures_v1 BEGIN SELECT RAISE(IGNORE); END;").unwrap(),
            _=>(),
        }
        let mut supplied = request.clone();
        if mode == "wrong-kind" {
            supplied["kind"] = json!("recall");
        }
        let clock = || {
            if mode == "clock" {
                MemoryChildClock::default()
            } else if mode == "expired" {
                MemoryChildClock {
                    unix_s: Some(90),
                    ..now()
                }
            } else {
                now()
            }
        };
        let result = f.store().work_child_memory_disclosure(
            owner, &parent, &f.w, &dest, &supplied, &intent, true, clock,
        );
        assert_eq!(result.is_ok(), mode == "valid", "{mode}");
        assert_eq!(
            count(&f, "work_memory_child_disclosures_v1"),
            i64::from(mode == "valid"),
            "{mode}: atomic provenance/audit"
        );
        assert_eq!(
            std::fs::read(&wal).unwrap(),
            before,
            "{mode}: original WAL unchanged"
        );
        // No receiver intent/native execution/provider receipt was invented.
        let count_intents: i64 = f
            .db()
            .query_row(
                "SELECT COUNT(*) FROM scoped_memory_intents WHERE target=?1",
                [&dest.target],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count_intents, 0);
        if let Ok(mut custody) = result {
            assert_eq!(custody.original_pin(), &pin);
            f.store()
                .work_child_memory_disclosure_check(
                    &mut custody,
                    &parent,
                    &f.w,
                    &dest,
                    &request,
                    &intent,
                    true,
                    now,
                )
                .unwrap();
            let raw: String = f
                .db()
                .query_row(
                    "SELECT body FROM work_memory_child_disclosures_v1",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            let b: Value = serde_json::from_str(&raw).unwrap();
            assert_eq!(b["inherited"]["dependencies"].as_array().unwrap().len(), 2);
            assert!(
                b["inherited"]["dependencies"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(f.source))
            );
            assert_eq!(
                b["destination_provider"]["dependencies"]
                    .as_array()
                    .unwrap()
                    .len(),
                2
            );
            assert_eq!(b["inherited"]["dependencies"][0]["target"], f.w.target);
            assert_eq!(
                b["destination_provider"]["dependencies"][0]["target"],
                dest.target
            );
            assert!(unsafe { ProtectedRoot::open(&root) }.is_err());
            assert!(DurableStore::open_completed(&wal).is_err());
            // Even independent receiver grants cannot bypass source custody.
            assert!(f.store().memory_admit(&dest, &intent, Some(11)).is_err());
            assert!(
                f.store()
                    .memory_publication(&dest, &intent, Some(11))
                    .is_err()
            );
            // Independently authorized child admission must not turn the
            // quarantined native receiver into an unrelated memory consumer.
            assert!(
                destination_child(&f, &dest).is_err(),
                "receiver quarantine must cover combined child admission"
            );
            assert_eq!(count(&f, "work_memory_children_v1"), 1);
            let sessions: i64 = f
                .db()
                .query_row(
                    "SELECT COUNT(*) FROM scoped_memory_actor_sessions_v1 WHERE target=?1",
                    [&dest.target],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(sessions, 0);
            assert!(
                f.db()
                    .execute("UPDATE work_memory_child_disclosures_v1 SET body=body", [])
                    .is_err()
            );
            assert!(
                f.db()
                    .execute("DELETE FROM work_memory_child_disclosures_v1", [])
                    .is_err()
            );
            assert!(f.db().execute("INSERT OR REPLACE INTO work_memory_child_disclosures_v1 SELECT * FROM work_memory_child_disclosures_v1",[]).is_err());
            drop(custody);
        }
        let _root = unsafe { ProtectedRoot::open(&root).unwrap() };
        assert_eq!(
            DurableStore::open_completed(&wal).unwrap().records().len(),
            1
        );
    }
}

#[test]
fn compiled_child_disclosure_rechecks_retained_source_and_both_full_purpose_unions() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    for mode in [
        "valid",
        "source-query",
        "source-provider",
        "destination-query",
        "destination-provider",
        "unselected-source-provider",
        "unselected-destination-query",
        "unselected-destination-provider",
        "parent",
        "source",
        "destination",
        "changed-request",
        "changed-intent",
        "postcheck-clock",
        "final-parent-deadline",
        "final-source-deadline",
        "final-source-query-expiry",
        "missing-row",
    ] {
        let f = Fixture::new();
        f.actor_seed();
        let parent = super::parent(&f);
        let dest = super::parent(&f);
        let request = super::super::work_executor::claim_for(
            &f,
            &parent,
            &"d5".repeat(16),
            "blue moon",
            "ask",
        );
        let root = path(&f);
        let (mut intent, sp, dq, dp) = provision(&f, &dest);
        let (_, sp2) = extra_union(&f, &f.w, "unselected-source");
        let (dq2, dp2) = extra_union(&f, &dest, "unselected-destination");
        if mode == "final-source-query-expiry" {
            f.store()
                .memory_provision_grant(
                    &AccessGrant {
                        generation: 2,
                        expires_unix_s: 20,
                        ..f.access.clone()
                    },
                    Some(11),
                )
                .unwrap();
        }
        let owner = original(&f, &parent, &request, &root);
        let wal = slot(&f, &root);
        let before = std::fs::read(&wal).unwrap();
        let mut custody = f
            .store()
            .work_child_memory_disclosure(owner, &parent, &f.w, &dest, &request, &intent, true, now)
            .unwrap();
        let mut supplied = request.clone();
        match mode {
            "source-query"=>f.store().memory_revoke_grant(&f.access,2,Some(11)).unwrap(),
            "source-provider"=>f.store().memory_revoke_grant(&sp,2,Some(11)).unwrap(),
            "destination-query"=>f.store().memory_revoke_grant(&dq,2,Some(11)).unwrap(),
            "destination-provider"=>f.store().memory_revoke_grant(&dp,2,Some(11)).unwrap(),
            "unselected-source-provider"=>f.store().memory_revoke_grant(&sp2,2,Some(11)).unwrap(),
            "unselected-destination-query"=>f.store().memory_revoke_grant(&dq2,2,Some(11)).unwrap(),
            "unselected-destination-provider"=>f.store().memory_revoke_grant(&dp2,2,Some(11)).unwrap(),
            "parent"=>revoke(&f,&parent), "source"=>revoke(&f,&f.w), "destination"=>revoke(&f,&dest),
            "changed-request"=>supplied["text"]=json!("changed"),
            "changed-intent"=>intent.command_digest="ee".repeat(32),
            "missing-row"=>f.db().execute_batch("DROP TRIGGER work_memory_child_disclosures_d; DELETE FROM work_memory_child_disclosures_v1;").unwrap(),
            _=>(),
        }
        let samples = std::cell::Cell::new(0);
        let clock = || {
            samples.set(samples.get() + 1);
            if mode == "postcheck-clock" && samples.get() >= 4 {
                MemoryChildClock::default()
            } else {
                let mut n = now();
                if samples.get() >= 3 {
                    match mode {
                        "final-parent-deadline" => n.parent_logical_us = Some(1_000_000),
                        "final-source-deadline" => n.child_logical_us = Some(900_000),
                        "final-source-query-expiry" => n.unix_s = Some(20),
                        _ => (),
                    }
                }
                n
            }
        };
        let result = f.store().work_child_memory_disclosure_check(
            &mut custody,
            &parent,
            &f.w,
            &dest,
            &supplied,
            &intent,
            true,
            clock,
        );
        assert_eq!(result.is_ok(), mode == "valid", "{mode}");
        assert_eq!(std::fs::read(&wal).unwrap(), before);
        assert!(unsafe { ProtectedRoot::open(&root) }.is_err());
        assert!(DurableStore::open_completed(&wal).is_err());
        drop(custody);
        assert!(unsafe { ProtectedRoot::open(&root) }.is_ok());
    }
}
