use super::*;
use coglet_hub::memory_boundary::{SessionHead, SessionRequest};
use coglet_memory_runner::{
    ActorWriteInput, ContinuationRequest,
    session::{ProtectedRoot, Session},
};
use std::os::unix::fs::{PermissionsExt, symlink};
fn root(f: &Fixture) -> ProtectedRoot {
    // Explicit provisioning: tempfile does not promise a 0700 directory.
    std::fs::set_permissions(f.root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    // Synthetic authenticated local embedding owns this fresh private namespace.
    unsafe { ProtectedRoot::open(&f.root.path().canonicalize().unwrap()).unwrap() }
}
fn request(id: &str, query: &str) -> ContinuationRequest {
    ContinuationRequest {
        id: id.repeat(16),
        deadline_unix_s: 99,
        query: query.into(),
        limit: 8,
        writes: vec![],
    }
}
fn start(f: &Fixture) -> (Session, SessionHead) {
    f.actor_seed();
    let mut grant = f.write_grant();
    grant.expires_unix_s = 91;
    f.store().memory_provision_grant(&grant, Some(10)).unwrap();
    let (session, output, head) =
        Session::create(f.store(), root(f), &f.w, f.actor_plan(1), || Some(11)).unwrap();
    assert_eq!(output.len(), 2);
    (session, head)
}
fn slot(f: &Fixture, epoch: u64) -> PathBuf {
    f.root.path().join(format!(
        "memory-{}-{epoch:04}.wal",
        digest(f.w.target.as_bytes())
    ))
}
// Local storage detection only: no provider/archive/peer adapter is attached.
fn scan_local_stream(bytes: &[u8]) {
    let forbidden = b"foreign-never-admitted-session-canary-734c";
    let detects = |v: &[u8]| v.windows(forbidden.len()).any(|w| w == forbidden);
    assert!(!detects(bytes));
    let mut probe = bytes.to_vec();
    probe.extend_from_slice(forbidden);
    assert!(detects(&probe), "same-shaped positive detection control");
}
fn scan_local_retention(f: &Fixture) {
    let mut public_seen = false;
    for file in std::fs::read_dir(f.root.path()).unwrap() {
        let path = file.unwrap().path();
        if std::fs::symlink_metadata(&path).unwrap().is_file() {
            let bytes = std::fs::read(path).unwrap();
            scan_local_stream(&bytes);
            public_seen |= bytes
                .windows(b"synthetic successor canary".len())
                .any(|v| v == b"synthetic successor canary");
        }
    }
    assert!(public_seen, "natural admitted plaintext storage control");
    for epoch in 0..=2 {
        let wal = DurableStore::open_completed(&slot(f, epoch)).unwrap();
        for record in wal.records() {
            scan_local_stream(&serde_json::to_vec(record).unwrap());
            for value in record["output_files"].as_object().unwrap().values() {
                scan_local_stream(&hex::decode(value.as_str().unwrap()).unwrap());
            }
        }
    }
}
fn head_json(h: &SessionHead) -> Value {
    json!({"epoch":h.epoch,"pin":h.pin})
}
fn head_value(v: &Value) -> SessionHead {
    SessionHead {
        epoch: v["epoch"].as_u64().unwrap(),
        pin: serde_json::from_value(v["pin"].clone()).unwrap(),
    }
}
#[test]
fn compiled_session_fresh_process_executes_own_query_after_expired_history_and_replays() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    if let Ok(path) = std::env::var("COGLET_SESSION_CHILD") {
        let meta: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let directory = PathBuf::from(meta["root"].as_str().unwrap());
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
        let root = unsafe { ProtectedRoot::open(&directory).unwrap() };
        let session = Session::open(
            Store::open(directory.join("kernel.db")).unwrap(),
            root,
            meta["guest"].as_str().unwrap(),
        );
        let (session, output, head) = session
            .advance(
                &w,
                head_value(&meta["head"]),
                request("ef", "actor"),
                || {
                    if meta["mode"] == "uncertain" {
                        let db=rusqlite::Connection::open(directory.join("kernel.db")).unwrap();
                        let begun:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM scoped_memory_epochs WHERE epoch=1 AND sequence=2)",[],|r|r.get(0)).unwrap();
                        if begun {
                            std::fs::write(directory.join("begun-ready"),b"durably begun; no completion").unwrap();
                            // Parent kills/reaps only after this durable barrier.
                            loop { std::thread::park(); }
                        }
                    }
                    Some(95)
                },
            )
            .unwrap();
        assert_eq!(output.len(), 1);
        assert_eq!(output[0].id, "actor-note");
        assert_eq!(output[0].text, "synthetic actor blue moon note");
        assert_eq!(head.epoch, 1);
        drop(session);
        std::fs::write(
            directory.join("child-head.json"),
            serde_json::to_vec(&head_json(&head)).unwrap(),
        )
        .unwrap();
        return;
    }
    let f = Fixture::new();
    let (session, head) = start(&f);
    let before = std::fs::read(slot(&f, 0)).unwrap();
    let old_intent: String = f
        .db()
        .query_row(
            "SELECT body FROM scoped_memory_actor_sessions_v1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let old: Value = serde_json::from_str(&old_intent).unwrap();
    let old = serde_json::from_value(old["intent"].clone()).unwrap();
    drop(session);
    let meta = json!({"root":f.root.path().canonicalize().unwrap(),"hub":f.w.hub.to_string(),"device":f.w.device.to_string(),"target":f.w.target,"actor":f.w.scope.actor,"grant":f.w.grant,"guest":digest(&f.wasm),"head":head_json(&head)});
    let path = f.root.path().join("child.json");
    std::fs::write(&path, serde_json::to_vec(&meta).unwrap()).unwrap();
    let result=std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact","session_history::compiled_session_fresh_process_executes_own_query_after_expired_history_and_replays","--nocapture"]).env("COGLET_SESSION_CHILD",&path).output().unwrap();
    assert!(
        result.status.success(),
        "child failed: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(std::fs::read(slot(&f, 0)).unwrap(), before);
    // Historical Query and Write expired independently; the new Query succeeded
    // without reviving either. Original capsule reads/materialization still deny.
    assert!(
        f.store()
            .memory_capsule_read(&f.w, &old, || Some(95))
            .is_err()
    );
    let head = head_value(
        &serde_json::from_slice::<Value>(
            &std::fs::read(f.root.path().join("child-head.json")).unwrap(),
        )
        .unwrap(),
    );
    let mut grant = f.write_grant();
    grant.generation = 2;
    f.store().memory_provision_grant(&grant, Some(96)).unwrap();
    let mut req = request("12", "successor");
    let mut record = f.records[0].clone();
    record.id = "successor-note".into();
    record.text = "synthetic successor canary".into();
    record.provenance.origin = Origin::Local;
    req.writes.push(ActorWriteInput {
        write: LocalWriteInput {
            id: "34".repeat(16),
            record,
            expected_revision: None,
        },
        grant_generation: 2,
    });
    let session = Session::open(f.store(), root(&f), &digest(&f.wasm));
    let (session, result, head) = session.advance(&f.w, head, req, || Some(96)).unwrap();
    assert_eq!(head.epoch, 2);
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].id, "successor-note");
    assert_eq!(result[0].text, "synthetic successor canary");
    drop(session);
    for epoch in 0..=2 {
        let wal = DurableStore::open_completed(&slot(&f, epoch)).unwrap();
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
            vec![
                wal.records()[0]["output_hash"]
                    .as_str()
                    .unwrap()
                    .to_string()
            ]
        );
    }

    scan_local_retention(&f);
    // Independent Store reopen must retain the same stream controls; no live
    // SHM/WAL file is ever deliberately corrupted by a detector positive probe.
    drop(f.store());
    scan_local_retention(&f);
    // Actual process death after B's durable begin and before completion. A
    // fresh process cannot fall back to completed A or resume uncertain B.
    let f = Fixture::new();
    let (session, head) = start(&f);
    drop(session);
    let meta = json!({"mode":"uncertain","root":f.root.path().canonicalize().unwrap(),"hub":f.w.hub.to_string(),"device":f.w.device.to_string(),"target":f.w.target,"actor":f.w.scope.actor,"grant":f.w.grant,"guest":digest(&f.wasm),"head":head_json(&head)});
    let path = f.root.path().join("crash-child.json");
    std::fs::write(&path, serde_json::to_vec(&meta).unwrap()).unwrap();
    struct Guard(std::process::Child);
    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let mut child=Guard(std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact","session_history::compiled_session_fresh_process_executes_own_query_after_expired_history_and_replays","--nocapture"]).env("COGLET_SESSION_CHILD",path).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap());
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !f.root.path().join("begun-ready").is_file() {
        assert!(
            child.0.try_wait().unwrap().is_none(),
            "child exited before durable begin barrier"
        );
        assert!(
            std::time::Instant::now() < until,
            "child did not reach durable begin barrier"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    child.0.kill().unwrap();
    assert!(!child.0.wait().unwrap().success());
    drop(child);
    assert_eq!(
        f.db()
            .query_row(
                "SELECT MAX(sequence) FROM scoped_memory_epochs WHERE epoch=1",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        2
    );
    let before = std::fs::read(slot(&f, 1)).unwrap();
    assert!(
        Session::open(f.store(), root(&f), &digest(&f.wasm))
            .advance(&f.w, head, request("12", "actor"), || Some(96))
            .is_err()
    );
    assert_eq!(std::fs::read(slot(&f, 1)).unwrap(), before);
    assert!(!slot(&f, 2).exists());
}
#[test]
fn compiled_session_union_authorizes_before_historical_bytes_and_never_burns_new_id() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    let (session, head) = start(&f);
    drop(session);
    let req = SessionRequest {
        id: "ef".repeat(16),
        deadline_unix_s: 99,
        head,
        additions: vec![],
    };
    assert_eq!(
        f.store()
            .memory_session_history(&f.w, &req, || Some(92))
            .unwrap()
            .len(),
        1
    );
    f.store()
        .memory_revoke_grant(&f.access, 2, Some(93))
        .unwrap();
    // If any history is inspected before authorization this missing table yields
    // a storage error, not the exact current-authority Denied result.
    let mut observer = f.store();
    let mut administrator = f.store();
    f.db()
        .execute_batch("ALTER TABLE scoped_memory_capsule_commands_v1 RENAME TO hidden_commands")
        .unwrap();
    assert!(matches!(
        observer.memory_session_history(&f.w, &req, || Some(94)),
        Err(coglet_hub::Error::Denied)
    ));
    let mut grant = f.access.clone();
    grant.generation = 3;
    administrator
        .memory_provision_grant(&grant, Some(95))
        .unwrap();
    assert!(!matches!(
        observer.memory_session_history(&f.w, &req, || Some(95)),
        Err(coglet_hub::Error::Denied)
    ));
    assert_eq!(
        f.db()
            .query_row(
                "SELECT COUNT(*) FROM scoped_memory_intents WHERE key=?1",
                [&req.id],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
    assert!(!slot(&f, 1).exists());
}
#[test]
fn compiled_session_corrupt_or_uncertain_history_refuses_without_new_effects() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    for mode in [
        "pending", "command", "prepared", "torn", "empty", "missing", "symlink", "hardlink",
        "snapshot",
    ] {
        let f = Fixture::new();
        let (session, head) = start(&f);
        drop(session);
        match mode {
            "pending" => {
                f.db().execute_batch("DROP TRIGGER scoped_memory_runtime_d; DELETE FROM scoped_memory_runtime WHERE sequence=3").unwrap();
            }
            "command" => {
                f.db().execute_batch("DROP TRIGGER scoped_memory_capsule_commands_v1_u; UPDATE scoped_memory_capsule_commands_v1 SET bytes=x'00'").unwrap();
            }
            "prepared" => {
                f.db().execute_batch("DROP TRIGGER scoped_memory_capsule_prepared_v1_u; UPDATE scoped_memory_capsule_prepared_v1 SET bytes=x'00'").unwrap();
            }
            "torn" => {
                use std::io::Write;
                std::fs::OpenOptions::new()
                    .append(true)
                    .open(slot(&f, 0))
                    .unwrap()
                    .write_all(&[0, 1])
                    .unwrap();
            }
            "empty" => std::fs::write(slot(&f, 0), []).unwrap(),
            "missing" => std::fs::remove_file(slot(&f, 0)).unwrap(),
            "symlink" => {
                let moved = f.root.path().join("moved");
                std::fs::rename(slot(&f, 0), &moved).unwrap();
                symlink(moved, slot(&f, 0)).unwrap();
            }
            "hardlink" => std::fs::hard_link(slot(&f, 0), f.root.path().join("alias")).unwrap(),
            "snapshot" => {
                f.db().execute_batch("DROP TRIGGER scoped_memory_runtime_u; UPDATE scoped_memory_runtime SET body=json_set(body,'$.pin.snapshot','0000000000000000000000000000000000000000000000000000000000000000') WHERE sequence=3").unwrap();
            }
            _ => unreachable!(),
        }
        let before = std::fs::read(slot(&f, 0)).ok();
        let session = Session::open(f.store(), root(&f), &digest(&f.wasm));
        assert!(
            session
                .advance(&f.w, head, request("ef", "actor"), || Some(95))
                .is_err(),
            "{mode}"
        );
        assert!(!slot(&f, 1).exists(), "{mode}");
        assert_eq!(std::fs::read(slot(&f, 0)).ok(), before, "{mode}");
        assert_eq!(
            f.db()
                .query_row("SELECT COUNT(*) FROM scoped_memory_intents", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            1,
            "{mode}"
        );
    }
}
#[test]
fn compiled_session_protected_owner_and_expiry_during_history_refuse() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    for boundary in [1, 2, 3, 4, 5, 6] {
        let f = Fixture::new();
        let (session, head) = start(&f);
        assert!(unsafe { ProtectedRoot::open(&f.root.path().canonicalize().unwrap()) }.is_err());
        drop(session);
        let before = std::fs::read(slot(&f, 0)).unwrap();
        let count = std::cell::Cell::new(0);
        let session = Session::open(f.store(), root(&f), &digest(&f.wasm));
        assert!(
            session
                .advance(&f.w, head, request("ef", "actor"), || {
                    let n = count.get() + 1;
                    count.set(n);
                    Some(if n >= boundary { 99 } else { 95 })
                })
                .is_err()
        );
        assert!(!slot(&f, 1).exists());
        assert_eq!(std::fs::read(slot(&f, 0)).unwrap(), before);
    }
    let f = Fixture::new();
    std::fs::set_permissions(f.root.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(unsafe { ProtectedRoot::open(&f.root.path().canonicalize().unwrap()) }.is_err());
}
#[test]
fn compiled_session_aborted_head_recovery_preserves_receipts_and_wal_then_advances() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    let mut f = Fixture::new();
    for n in 0..192 {
        let mut record = f.records[0].clone();
        record.id = format!("padding-{n}");
        record.text = "padding ".repeat(100);
        f.records.push(record);
    }
    let (session, head) = start(&f);
    let mut req = request("a1", "bulk");
    for n in 0..8 {
        let mut record = f.records[0].clone();
        record.id = format!("aborted-bulk-{n}");
        record.text = format!(
            "bulk {}",
            (0..127)
                .map(|term| format!("term{n}x{term}"))
                .collect::<Vec<_>>()
                .join(" ")
        );
        record.provenance.origin = Origin::Local;
        req.writes.push(ActorWriteInput {
            write: LocalWriteInput {
                id: format!("{:032x}", 1000 + n),
                record,
                expected_revision: None,
            },
            grant_generation: 1,
        });
    }
    let error = session
        .advance(&f.w, head, req, || Some(12))
        .err()
        .expect("legacy budget must abort");
    eprintln!("legacy write failure: {error:#}");
    let wal = DurableStore::open_completed(&slot(&f, 1)).unwrap();
    assert_eq!(wal.records().len(), 1);
    assert_eq!(wal.records()[0]["status"], "aborted");
    assert_eq!(wal.records()[0]["failure"]["kind"], "compute");
    drop(wal);
    let bytes = std::fs::read(slot(&f, 1)).unwrap();
    let session_body: String = f
        .db()
        .query_row(
            "SELECT body FROM scoped_memory_actor_sessions_v1 WHERE epoch=1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let entry: Value = serde_json::from_str(&session_body).unwrap();
    let original_intent = entry["intent"].clone();
    let receipts = entry["receipts"].clone();
    let fence = SessionRequest {
        id: "a2".repeat(16),
        deadline_unix_s: 99,
        head: SessionHead {
            epoch: 1,
            pin: serde_json::from_value(entry["session"]["runtime"].clone()).unwrap(),
        },
        additions: vec![],
    };
    // Wrong current actor never mounts the historical WAL.
    let mut foreign = f.w.scope.clone();
    foreign.actor = "foreign".into();
    let wrong = Witness {
        hub: f.w.hub,
        device: f.w.device,
        target: f.w.target.clone(),
        scope: foreign,
        grant: f.w.grant.clone(),
        delegation_generation: 1,
    };
    assert!(
        Session::open(f.store(), root(&f), &digest(&f.wasm))
            .recover_aborted(&wrong, &fence, || Some(95))
            .is_err()
    );
    // Corrupt WAL is refused without normalization/repair.
    std::fs::write(slot(&f, 1), b"corrupt").unwrap();
    assert!(
        Session::open(f.store(), root(&f), &digest(&f.wasm))
            .recover_aborted(&f.w, &fence, || Some(95))
            .is_err()
    );
    assert_eq!(std::fs::read(slot(&f, 1)).unwrap(), b"corrupt");
    std::fs::write(slot(&f, 1), &bytes).unwrap();
    let (session, recovered) = Session::open(f.store(), root(&f), &digest(&f.wasm))
        .recover_aborted(&f.w, &fence, || Some(95))
        .unwrap();
    assert_eq!(recovered.epoch, 1);
    assert!(
        f.db()
            .execute("UPDATE scoped_memory_aborted_v1 SET body='corrupt'", [])
            .is_err()
    );
    assert!(
        f.db()
            .execute("DELETE FROM scoped_memory_aborted_v1", [])
            .is_err()
    );
    assert_eq!(std::fs::read(slot(&f, 1)).unwrap(), bytes);
    let unchanged: String = f
        .db()
        .query_row(
            "SELECT body FROM scoped_memory_actor_sessions_v1 WHERE epoch=1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let unchanged: Value = serde_json::from_str(&unchanged).unwrap();
    assert_eq!(unchanged["intent"], original_intent);
    assert_eq!(unchanged["receipts"], receipts);
    drop(session);
    // Already terminal (and independently, completed) heads cannot be recovered.
    assert!(
        Session::open(f.store(), root(&f), &digest(&f.wasm))
            .recover_aborted(&f.w, &fence, || Some(95))
            .is_err()
    );
    let mut fresh = request("a3", "bulk");
    for n in 0..8 {
        let mut record = f.records[0].clone();
        record.id = format!("new-after-abort-{n}");
        record.text = format!(
            "bulk {}",
            (0..127)
                .map(|term| format!("term{n}x{term}"))
                .collect::<Vec<_>>()
                .join(" ")
        );
        record.provenance.origin = Origin::Local;
        fresh.writes.push(ActorWriteInput {
            write: LocalWriteInput {
                id: format!("{:032x}", 2000 + n),
                record,
                expected_revision: None,
            },
            grant_generation: 2,
        });
    }
    // Renew CURRENT write authority, not the old admission or its receipts.
    let mut grant = f.write_grant();
    grant.generation = 2;
    grant.expires_unix_s = 99;
    f.store().memory_provision_grant(&grant, Some(95)).unwrap();
    let (session, output, head) = Session::open(f.store(), root(&f), &digest(&f.wasm))
        .advance_with_write_budget(&f.w, recovered, fresh, || Some(95))
        .unwrap();
    assert_eq!(head.epoch, 2);
    assert_eq!(output.len(), 8);
    assert!(output.iter().all(|r| r.id.starts_with("new-after-abort-")));
    drop(session);
    let completed_fence = SessionRequest {
        id: "a5".repeat(16),
        deadline_unix_s: 99,
        head: head.clone(),
        additions: vec![],
    };
    assert!(
        Session::open(f.store(), root(&f), &digest(&f.wasm))
            .recover_aborted(&f.w, &completed_fence, || Some(96))
            .is_err()
    );
    let (_, output, next) = Session::open(f.store(), root(&f), &digest(&f.wasm))
        .advance(&f.w, head, request("a6", "bulk"), || Some(96))
        .unwrap();
    assert_eq!(next.epoch, 3);
    assert_eq!(output.len(), 8);
    assert!(output.iter().all(|r| r.id.starts_with("new-after-abort-")));
    assert_eq!(std::fs::read(slot(&f, 1)).unwrap(), bytes);
}
