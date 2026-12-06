use super::*;
use coglet_hub::{
    peering::{AuthorityLayer, OriginBinding, PeerLinkPin, PeerRoutePin},
    work_router::{WitnessPin, WorkClock, WorkLink, WorkRole},
};
use coglet_memory_runner::session::{ProtectedRoot, Session, WorkEntry};
use std::os::unix::fs::PermissionsExt;

fn claim(f: &Fixture, id: &str, text: &str) -> Value {
    claim_for(f, &f.w, id, text, "ask")
}

pub(super) fn claim_for(f: &Fixture, w: &Witness, id: &str, text: &str, kind: &str) -> Value {
    let mut store = f.store();
    let local = format!("hub:{}", w.hub);
    let remote = format!("hub:{}", SecretKey::generate().public());
    let origin = format!("coglet:{}", SecretKey::generate().public());
    let household = "77".repeat(16);
    let actor = "aa".repeat(32);
    store
        .peering_pin_link(&PeerLinkPin {
            household: household.clone(),
            local_router: local.clone(),
            remote_router: remote.clone(),
            attending: remote.clone(),
        })
        .unwrap();
    store
        .peering_pin_route(&PeerRoutePin {
            household: household.clone(),
            sender: remote.clone(),
            receiver: local.clone(),
            origin: origin.clone(),
            target: w.target.clone(),
            capability: "intent.request".into(),
        })
        .unwrap();
    store
        .peering_pin_origin_binding(&OriginBinding {
            sender: remote.clone(),
            origin: origin.clone(),
            actor: actor.clone(),
            ticket: None,
        })
        .unwrap();
    for layer in AuthorityLayer::ALL {
        store
            .peering_set_layer_grant(layer, "intent.request", true)
            .unwrap();
    }
    let link = WorkLink {
        role: WorkRole::Executor,
        household,
        local_router: local,
        remote_router: remote,
        origin: origin.clone(),
        owner: origin.clone(),
        executor: w.target.clone(),
        send_actor: "bb".repeat(32),
        send_ticket: None,
        recv_actor: actor,
        recv_ticket: None,
        private: None,
        clock_offset: 0,
        witness: WitnessPin::of(w),
    };
    store.work_router_pin_link(&link).unwrap();
    let request = json!({"request":id,"owner":origin,"executor":w.target,"turn":"22".repeat(16),"call":"33".repeat(16),"epoch":1,"deadline":1000000,"kind":kind,"text":text});
    let db = f.db();
    let (link, wd): (String, String) = db
        .query_row(
            "SELECT link,witness_digest FROM work_router_links WHERE role='executor' AND json_extract(link,'$.origin')=?1 AND json_extract(link,'$.executor')=?2",
            rusqlite::params![origin, w.target],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    // This fixture seeds already-received custody, not a transport qualification.
    let d = digest(&coglet_proto::wire::encode(&request).unwrap());
    db.execute("INSERT INTO work_router_items(role,request,link,digest,body,state,witness_digest,deadline,local_deadline) VALUES('executor',?1,?2,?3,?4,'claimed',?5,'1000000','1000000')",rusqlite::params![id,link,d,serde_json::to_string(&request).unwrap(),wd]).unwrap();
    request
}

// Retain a new already-received request on the exact existing link. This does
// not authenticate a remote request or bypass the runner's current Store gates.
fn successor_claim(f: &Fixture, prior: &Value, id: &str, text: &str) -> Value {
    let mut request = prior.clone();
    request["request"] = json!(id);
    request["text"] = json!(text);
    request["call"] = json!("34".repeat(16));
    let db = f.db();
    let (link, wd): (String, String) = db.query_row(
        "SELECT link,witness_digest FROM work_router_items WHERE role='executor' AND request=?1",
        [prior["request"].as_str().unwrap()], |r| Ok((r.get(0)?, r.get(1)?)),
    ).unwrap();
    let d = digest(&coglet_proto::wire::encode(&request).unwrap());
    db.execute("INSERT INTO work_router_items(role,request,link,digest,body,state,witness_digest,deadline,local_deadline) VALUES('executor',?1,?2,?3,?4,'claimed',?5,'1000000','1000000')", rusqlite::params![id,link,d,serde_json::to_string(&request).unwrap(),wd]).unwrap();
    request
}

#[test]
fn compiled_work_continuation_new_write_history_recovery_and_replay() {
    use coglet_memory_runner::{ActorWriteInput, ContinuationRequest};
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    for revoked in [false, true] {
        let f = Fixture::new();
        f.actor_seed();
        let write = f.write_grant();
        f.store().memory_provision_grant(&write, Some(10)).unwrap();
        let first_id = "c1".repeat(16);
        let request = claim(&f, &first_id, "blue moon");
        let path = f.root.path().join("work-session");
        std::fs::create_dir(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        let plan = QueryPlan::prepare_actor(
            &f.template,
            &Index::build(1, f.records.clone()).unwrap(),
            &first_id,
            90,
            "blue moon",
            8,
            &digest(&f.wasm),
            vec![],
        )
        .unwrap();
        let clock = || WorkClock {
            unix_s: Some(11),
            logical_us: Some(100),
        };
        let work = unsafe { WorkEntry::authenticated(&request, true, &clock) };
        let root = unsafe { ProtectedRoot::open(&path).unwrap() };
        let (session, _, head) =
            Session::create_work(f.store(), root, &f.w, plan, &digest(&f.wasm), &work).unwrap();
        let slot = |epoch| {
            path.join(format!(
                "memory-{}-{epoch:04}.wal",
                digest(f.w.target.as_bytes())
            ))
        };
        let original = std::fs::read(slot(0)).unwrap();
        let id = "c2".repeat(16);
        let next_request = successor_claim(&f, &request, &id, "successor");
        for boundary in ["valid", "query", "intent"] {
            let fence = coglet_hub::memory_boundary::SessionRequest {
                id: id.clone(),
                deadline_unix_s: if boundary == "intent" { 13 } else { 110 },
                head: head.clone(),
                additions: vec![],
            };
            let samples = std::cell::Cell::new(0);
            let before = f
                .db()
                .query_row("SELECT COUNT(*) FROM audit", [], |r| r.get::<_, i64>(0))
                .unwrap();
            let result =
                f.store()
                    .work_memory_history(&f.w, &next_request, &fence, &[], true, || {
                        samples.set(samples.get() + 1);
                        WorkClock {
                            unix_s: Some(if samples.get() == 3 {
                                match boundary {
                                    "query" => 100,
                                    "intent" => 13,
                                    _ => 11,
                                }
                            } else {
                                11
                            }),
                            logical_us: Some(100),
                        }
                    });
            assert_eq!(samples.get(), 3, "{boundary}: history final sample reached");
            if boundary == "valid" {
                assert_eq!(result.unwrap().len(), 1);
            } else {
                assert!(
                    matches!(result, Err(coglet_hub::Error::Denied)),
                    "{boundary}: private history final expiry"
                );
                assert_eq!(
                    f.db()
                        .query_row("SELECT COUNT(*) FROM audit", [], |r| r.get::<_, i64>(0))
                        .unwrap(),
                    before,
                    "{boundary}: history audit rollback"
                );
            }
            assert_eq!(std::fs::read(slot(0)).unwrap(), original);
            assert!(!slot(1).exists());
            assert_eq!(
                f.store()
                    .work_router_state(WorkRole::Executor, &id)
                    .unwrap()
                    .as_deref(),
                Some("claimed")
            );
        }
        let mut record = f.records[0].clone();
        record.id = "work-successor-note".into();
        record.text = "synthetic successor work note".into();
        record.provenance.origin = Origin::Local;
        let req = ContinuationRequest {
            id: id.clone(),
            deadline_unix_s: 99,
            query: "successor".into(),
            limit: 8,
            writes: vec![ActorWriteInput {
                write: LocalWriteInput {
                    id: "c3".repeat(16),
                    record,
                    expected_revision: None,
                },
                grant_generation: 1,
            }],
        };
        if revoked {
            f.store().memory_revoke_grant(&write, 2, Some(11)).unwrap();
            // The missing history table is an oracle: current Write refusal
            // must happen before any historical private material is selected.
            f.db()
                .execute_batch(
                    "ALTER TABLE scoped_memory_capsule_commands_v1 RENAME TO hidden_commands",
                )
                .unwrap();
        }
        let work = unsafe { WorkEntry::authenticated(&next_request, true, &clock) };
        let result = session.advance_work(&f.w, head, req, &work);
        if revoked {
            let error = result
                .err()
                .expect("revoked Write must refuse before history");
            let hub_error = error
                .downcast_ref::<coglet_hub::Error>()
                .expect("typed Store refusal, not missing history SQL");
            assert!(matches!(hub_error, coglet_hub::Error::Denied));
            assert!(!slot(1).exists());
            assert_eq!(
                f.db()
                    .query_row("SELECT COUNT(*) FROM work_memory_attempts_v1", [], |r| r
                        .get::<_, i64>(0))
                    .unwrap(),
                1
            );
            assert_eq!(
                f.db()
                    .query_row("SELECT COUNT(*) FROM scoped_memory_writes", [], |r| r
                        .get::<_, i64>(0))
                    .unwrap(),
                0
            );
        } else {
            let (session, output, head) = result.unwrap();
            assert_eq!(head.epoch, 1);
            assert_eq!(output.len(), 1);
            assert_eq!(output[0].id, "work-successor-note");
            assert_eq!(output[0].text, "synthetic successor work note");
            drop(session);
            assert_eq!(
                f.store()
                    .work_router_state(WorkRole::Executor, &id)
                    .unwrap()
                    .as_deref(),
                Some("terminal")
            );
            let next_bytes = std::fs::read(slot(1)).unwrap();
            let root = unsafe { ProtectedRoot::open(&path).unwrap() };
            let (_, recovered, again) = Session::open(f.store(), root, &digest(&f.wasm))
                .recover_work(&f.w, &work)
                .unwrap();
            assert_eq!(again, head);
            assert_eq!(recovered, output);
            assert_eq!(std::fs::read(slot(1)).unwrap(), next_bytes);
            for epoch in 0..=1 {
                let wal = DurableStore::open_completed(&slot(epoch)).unwrap();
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
                assert_eq!(
                    replay.replay(wal.records(), &mut engine).unwrap(),
                    vec![wal.records()[0]["output_hash"].as_str().unwrap().to_owned()]
                );
            }
        }
        assert_eq!(
            std::fs::read(slot(0)).unwrap(),
            original,
            "historical WAL is read-only"
        );
    }
}
#[test]
fn compiled_work_new_attempt_completed_original_id_read_only_recovery() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    if let Ok(path) = std::env::var("COGLET_WORK_RECOVERY_CHILD") {
        let meta: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let directory = PathBuf::from(meta["directory"].as_str().unwrap());
        let w = Witness {
            hub: meta["hub"].as_str().unwrap().parse().unwrap(),
            device: meta["device"].as_str().unwrap().parse().unwrap(),
            target: meta["target"].as_str().unwrap().into(),
            scope: Scope {
                actor: meta["actor"].as_str().unwrap().into(),
                ticket: None,
            },
            grant: serde_json::from_value(meta["grant"].clone()).unwrap(),
            delegation_generation: 1,
        };
        let clock = || WorkClock {
            unix_s: Some(11),
            logical_us: Some(100),
        };
        let work = unsafe { WorkEntry::authenticated(&meta["request"], true, &clock) };
        let root = unsafe { ProtectedRoot::open(&directory.join("session")).unwrap() };
        let (_, records, head) = Session::open(
            Store::open(directory.join("kernel.db")).unwrap(),
            root,
            meta["guest"].as_str().unwrap(),
        )
        .recover_work(&w, &work)
        .unwrap();
        assert_eq!(records.len(), meta["records"].as_u64().unwrap() as usize);
        assert_eq!(
            head.pin,
            serde_json::from_value(meta["pin"].clone()).unwrap()
        );
        assert_eq!(head.epoch, 0);
        return;
    }
    let f = Fixture::new();
    f.actor_seed();
    let id = "f1".repeat(16);
    let request = claim(&f, &id, "blue moon");
    let path = f.root.path().join("session");
    std::fs::create_dir(&path).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = unsafe { ProtectedRoot::open(&path) }.unwrap();
    let p = QueryPlan::prepare_actor(
        &f.template,
        &Index::build(1, f.records.clone()).unwrap(),
        &id,
        90,
        "blue moon",
        8,
        &digest(&f.wasm),
        vec![],
    )
    .unwrap();
    let clock = || WorkClock {
        unix_s: Some(11),
        logical_us: Some(100),
    };
    let work = unsafe { WorkEntry::authenticated(&request, true, &clock) };
    let result = Session::create_work(f.store(), root, &f.w, p, &digest(&f.wasm), &work);
    if let Err(e) = &result {
        eprintln!("create_work: {e:?}");
        for table in [
            "work_memory_attempts_v1",
            "work_memory_consumed_v1",
            "scoped_memory_runtime",
            "scoped_memory_capsule_prepared_v1",
        ] {
            eprintln!(
                "{table}: {}",
                f.db()
                    .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r
                        .get::<_, i64>(0))
                    .unwrap()
            );
        }
    }
    let (owner, records, head) = result.unwrap();
    assert!(!records.is_empty());
    drop(owner);
    let wal = std::fs::read_dir(&path)
        .unwrap()
        .map(|v| v.unwrap().path())
        .find(|p| p.file_name().unwrap() != ".memory-session.lock")
        .unwrap();
    let before = std::fs::read(&wal).unwrap();
    let root = unsafe { ProtectedRoot::open(&path) }.unwrap();
    let owner = Session::open(f.store(), root, &digest(&f.wasm));
    let (_, recovered, again) = owner.recover_work(&f.w, &work).unwrap();
    assert_eq!(recovered.len(), records.len());
    assert_eq!(again, head);
    assert_eq!(
        std::fs::read(&wal).unwrap(),
        before,
        "recovery cannot execute or mutate WAL"
    );
    let meta = json!({"directory":f.root.path().canonicalize().unwrap(),"hub":f.w.hub.to_string(),"device":f.w.device.to_string(),"target":f.w.target,"actor":f.w.scope.actor,"grant":f.w.grant,"guest":digest(&f.wasm),"request":request,"records":records.len(),"pin":head.pin});
    let child_meta = f.root.path().join("work-recovery-child.json");
    std::fs::write(&child_meta, serde_json::to_vec(&meta).unwrap()).unwrap();
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "work_executor::compiled_work_new_attempt_completed_original_id_read_only_recovery",
            "--nocapture",
        ])
        .env("COGLET_WORK_RECOVERY_CHILD", child_meta)
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "fresh-process recovery failed: {} {}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );
    assert_eq!(
        std::fs::read(&wal).unwrap(),
        before,
        "fresh-process recovery never mutates WAL"
    );
    let mut changed = request.clone();
    changed["text"] = json!("different command");
    let altered = unsafe { WorkEntry::authenticated(&changed, true, &clock) };
    let root = unsafe { ProtectedRoot::open(&path) }.unwrap();
    assert!(
        Session::open(f.store(), root, &digest(&f.wasm))
            .recover_work(&f.w, &altered)
            .is_err()
    );
    assert_eq!(std::fs::read(&wal).unwrap(), before);
    std::fs::write(&wal, &before[..before.len() / 2]).unwrap();
    let torn = std::fs::read(&wal).unwrap();
    let root = unsafe { ProtectedRoot::open(&path) }.unwrap();
    assert!(
        Session::open(f.store(), root, &digest(&f.wasm))
            .recover_work(&f.w, &work)
            .is_err()
    );
    assert_eq!(
        std::fs::read(&wal).unwrap(),
        torn,
        "torn WAL cannot be repaired"
    );
    assert_eq!(
        f.db()
            .query_row("SELECT COUNT(*) FROM work_memory_consumed_v1", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        1
    );
}
/// Real compiled completion retained without a Work terminal. Final private
/// checks must roll terminal/audit back; historical reconciliation is Query-only.
#[test]
fn compiled_work_finish_private_expiry_revoke_and_atomic_rollback() {
    use coglet_hub::work_router::MemoryFinish;
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    for mode in [
        "valid",
        "query",
        "intent",
        "write",
        "revoke-query",
        "revoke-write",
        "reconcile-write",
        "terminal-audit",
    ] {
        let f = Fixture::new();
        f.actor_seed();
        let mut write = f.write_grant();
        write.expires_unix_s = 50;
        f.store().memory_provision_grant(&write, Some(10)).unwrap();
        let id = "ab".repeat(16);
        let request = claim(&f, &id, "blue moon");
        let path = f.root.path().join("session");
        std::fs::create_dir(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut record = f.records[0].clone();
        record.id = "actor-note".into();
        record.text = "synthetic actor blue moon note".into();
        record.provenance.origin = Origin::Local;
        let plan = QueryPlan::prepare_actor(
            &f.template,
            &Index::build(1, f.records.clone()).unwrap(),
            &id,
            if mode == "query" { 110 } else { 90 },
            "blue moon",
            8,
            &digest(&f.wasm),
            vec![coglet_memory_runner::ActorWriteInput {
                write: LocalWriteInput {
                    id: "cd".repeat(16),
                    record,
                    expected_revision: None,
                },
                grant_generation: 1,
            }],
        )
        .unwrap();
        // Abort only final Work completion: actual guest/Store completion survives.
        f.db().execute_batch("CREATE TRIGGER stop_finish BEFORE UPDATE ON work_router_items WHEN NEW.state='terminal' BEGIN SELECT RAISE(IGNORE); END;").unwrap();
        let clock = || WorkClock {
            unix_s: Some(11),
            logical_us: Some(100),
        };
        let work = unsafe { WorkEntry::authenticated(&request, true, &clock) };
        let root = unsafe { ProtectedRoot::open(&path) }.unwrap();
        assert!(
            Session::create_work(f.store(), root, &f.w, plan, &digest(&f.wasm), &work).is_err()
        );
        f.db().execute_batch("DROP TRIGGER stop_finish").unwrap();
        assert_eq!(
            f.db()
                .query_row("SELECT MAX(sequence) FROM scoped_memory_runtime", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            3
        );
        let wal = std::fs::read_dir(&path)
            .unwrap()
            .map(|v| v.unwrap().path())
            .find(|p| p.file_name().unwrap() != ".memory-session.lock")
            .unwrap();
        let before = std::fs::read(&wal).unwrap();
        // Completed verification deliberately happens before independent revoke;
        // finish cannot inherit its released private authorization.
        f.store()
            .work_memory_completed(&f.w, &id, &request, true, clock)
            .unwrap();
        if mode == "revoke-query" {
            f.store()
                .memory_revoke_grant(&f.access, 2, Some(12))
                .unwrap();
        }
        if mode == "revoke-write" || mode == "reconcile-write" {
            f.store().memory_revoke_grant(&write, 2, Some(12)).unwrap();
        }
        let count = std::cell::Cell::new(0);
        let final_clock = || {
            count.set(count.get() + 1);
            WorkClock {
                unix_s: Some(if count.get() == 3 {
                    match mode {
                        "query" => 100,
                        "intent" => 90,
                        "write" => 50,
                        _ => 13,
                    }
                } else {
                    13
                }),
                logical_us: Some(100),
            }
        };
        if mode == "terminal-audit" {
            // Suppress the audit INSERT itself without failing the statement.
            // Required-row custody must roll the tentative terminal back.
            f.db().execute_batch("CREATE TRIGGER stop_terminal_audit BEFORE INSERT ON audit BEGIN SELECT RAISE(IGNORE); END;").unwrap();
        }
        let audit_before: i64 = f
            .db()
            .query_row("SELECT COUNT(*) FROM audit", [], |r| r.get(0))
            .unwrap();
        let result = f.store().work_memory_finish(
            &f.w,
            &id,
            &request,
            if mode == "reconcile-write" {
                MemoryFinish::Reconciled
            } else {
                MemoryFinish::Executed
            },
            true,
            final_clock,
        );
        let success = mode == "valid" || mode == "reconcile-write";
        assert_eq!(result.is_ok(), success, "{mode}: {result:?}");
        assert_eq!(
            f.store()
                .work_router_state(WorkRole::Executor, &id)
                .unwrap()
                .as_deref(),
            Some(if success { "terminal" } else { "assigned" }),
            "{mode}"
        );
        if !success {
            assert_eq!(
                f.db()
                    .query_row("SELECT COUNT(*) FROM audit", [], |r| r.get::<_, i64>(0))
                    .unwrap(),
                audit_before,
                "{mode}: terminal audit rollback"
            );
        }
        assert_eq!(
            std::fs::read(&wal).unwrap(),
            before,
            "{mode}: no WAL execution/repair"
        );
        if mode == "valid" || mode == "intent" || mode == "query" {
            let count = std::cell::Cell::new(0);
            let result = f
                .store()
                .work_memory_completed(&f.w, &id, &request, true, || {
                    count.set(count.get() + 1);
                    WorkClock {
                        unix_s: Some(if count.get() == 3 {
                            match mode {
                                "intent" => 90,
                                "query" => 100,
                                _ => 13,
                            }
                        } else {
                            13
                        }),
                        logical_us: Some(100),
                    }
                });
            assert_eq!(
                result.is_ok(),
                mode == "valid",
                "{mode}: completed private-return gate"
            );
        }
    }
}
