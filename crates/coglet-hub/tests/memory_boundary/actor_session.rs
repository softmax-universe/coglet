//! Sole-Store component proof, not compiled replay or deployment qualification.
use super::*;
use coglet_hub::memory_boundary::{ActorSession, ActorWrite, Record, RuntimePin};
use rusqlite::Connection;
use sha2::{Digest, Sha256};
const COMMAND: &[u8] = b"synthetic-session-private-command";
fn setup() -> (Fixture, Intent, ActorSession, Vec<ActorWrite>) {
    let mut f = Fixture::new();
    f.configured();
    let mut grant = f.access.clone();
    grant.purpose = Purpose::Write;
    grant.generation = 1;
    grant.expires_unix_s = 80;
    f.store.memory_provision_grant(&grant, Some(10)).unwrap();
    let mut i = f.intent();
    i.command_digest = hex::encode(Sha256::digest(COMMAND));
    let s = ActorSession {
        epoch: 0,
        parent: None,
        guest: "12".repeat(32),
        runtime: RuntimePin {
            configuration: "34".repeat(32),
            snapshot: "56".repeat(32),
            trace: "78".repeat(32),
        },
    };
    let writes = vec![ActorWrite {
        id: "ca".repeat(16),
        record: Record {
            id: "local-one".into(),
            revision: 1,
            source: f.source.clone(),
            text_digest: "9a".repeat(32),
        },
        expected_revision: None,
        grant_generation: 1,
    }];
    (f, i, s, writes)
}
fn db(f: &Fixture) -> Connection {
    Connection::open(f.root.path().join("kernel.db")).unwrap()
}
fn counts(f: &Fixture) -> Vec<i64> {
    let db = db(f);
    [
        "scoped_memory_intents",
        "scoped_memory_capsule_commands_v1",
        "scoped_memory_records",
        "scoped_memory_writes",
        "scoped_memory_runtime",
        "scoped_memory_epochs",
        "scoped_memory_actor_sessions_v1",
    ]
    .iter()
    .map(|table| {
        db.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    })
    .collect()
}
fn complete(f: &mut Fixture, i: &Intent, s: &ActorSession) {
    f.store
        .memory_runtime_installed(&f.witness, i, &s.runtime, Some(11))
        .unwrap();
    f.store
        .memory_runtime_begin(&f.witness, i, &s.runtime, Some(11))
        .unwrap();
    f.store
        .memory_runtime_complete(&f.witness, i, &s.runtime, &s.runtime, Some(11))
        .unwrap();
}
#[test]
fn session_atomic_base_retry_reopen_and_immutable_pins() {
    let (mut f, i, s, writes) = setup();
    let receipts = f
        .store
        .memory_actor_session_admit(&f.witness, &i, &s, COMMAND, &writes, Some(11))
        .unwrap();
    let before = counts(&f);
    let mut other = f.second();
    assert_eq!(
        other
            .memory_actor_session_admit(&f.witness, &i, &s, COMMAND, &writes, Some(12))
            .unwrap(),
        receipts
    );
    assert_eq!(before, counts(&f));
    let mut changed = s.clone();
    changed.runtime.trace = "aa".repeat(32);
    assert!(
        other
            .memory_actor_session_admit(&f.witness, &i, &changed, COMMAND, &writes, Some(12))
            .is_err()
    );
    let mut changed = i.clone();
    changed.deadline_unix_s += 1;
    assert!(
        other
            .memory_actor_session_admit(&f.witness, &changed, &s, COMMAND, &writes, Some(12))
            .is_err()
    );
    for sql in [
        "UPDATE scoped_memory_actor_sessions_v1 SET body=body",
        "DELETE FROM scoped_memory_actor_sessions_v1",
        "INSERT OR REPLACE INTO scoped_memory_actor_sessions_v1 SELECT * FROM scoped_memory_actor_sessions_v1",
    ] {
        assert!(db(&f).execute(sql, []).is_err());
    }
    assert_eq!(before, counts(&f));
    let audit = serde_json::to_string(&other.audit().unwrap()).unwrap();
    assert!(!audit.contains(std::str::from_utf8(COMMAND).unwrap()));
    assert!(!audit.contains(&i.command_digest));
}
#[test]
fn session_rollback_after_writes_capsule_and_reservation() {
    for trigger in [
        "CREATE TRIGGER fail_session BEFORE INSERT ON scoped_memory_capsule_commands_v1 BEGIN SELECT RAISE(ABORT,'after writes'); END;",
        "CREATE TRIGGER fail_session BEFORE INSERT ON scoped_memory_runtime BEGIN SELECT RAISE(ABORT,'after capsule'); END;",
        "CREATE TRIGGER fail_session BEFORE INSERT ON scoped_memory_actor_sessions_v1 BEGIN SELECT RAISE(ABORT,'after reservation'); END;",
        "CREATE TRIGGER fail_session BEFORE INSERT ON audit WHEN json_extract(NEW.record,'$.method')='memory.actor.session.admit' BEGIN SELECT RAISE(ABORT,'final audit'); END;",
    ] {
        let (mut f, i, s, writes) = setup();
        let before = counts(&f);
        let audit = f.store.audit().unwrap();
        let d = db(&f);
        d.execute_batch(trigger).unwrap();
        assert!(
            f.store
                .memory_actor_session_admit(&f.witness, &i, &s, COMMAND, &writes, Some(11))
                .is_err()
        );
        assert_eq!(before, counts(&f));
        assert_eq!(audit, f.store.audit().unwrap());
        assert_eq!(
            d.query_row("SELECT high FROM scoped_memory_clock", [], |r| r
                .get::<_, String>(0))
                .unwrap(),
            "10"
        );
        d.execute_batch("DROP TRIGGER fail_session").unwrap();
        f.store
            .memory_actor_session_admit(&f.witness, &i, &s, COMMAND, &writes, Some(11))
            .unwrap();
    }
}
#[test]
fn session_continuation_no_write_stale_parent_and_reused_ids() {
    let (mut f, i, s, writes) = setup();
    f.store
        .memory_actor_session_admit(&f.witness, &i, &s, COMMAND, &writes, Some(11))
        .unwrap();
    let mut next = s.clone();
    next.epoch = 1;
    next.parent = Some(s.runtime.clone());
    let mut j = i.clone();
    j.id = "ac".repeat(16);
    assert!(
        f.store
            .memory_actor_session_admit(&f.witness, &j, &next, COMMAND, &[], Some(11))
            .is_err()
    );
    complete(&mut f, &i, &s);
    let before = counts(&f);
    let mut stale = next.clone();
    stale.parent.as_mut().unwrap().trace = "aa".repeat(32);
    assert!(
        f.store
            .memory_actor_session_admit(&f.witness, &j, &stale, COMMAND, &[], Some(11))
            .is_err()
    );
    assert!(
        f.store
            .memory_actor_session_admit(&f.witness, &j, &next, COMMAND, &writes, Some(11))
            .is_err()
    );
    assert!(
        f.store
            .memory_actor_session_admit(&f.witness, &i, &next, COMMAND, &[], Some(11))
            .is_err()
    );
    assert_eq!(before, counts(&f));
    f.store
        .memory_actor_session_admit(&f.witness, &j, &next, COMMAND, &[], Some(11))
        .unwrap();
    f.second()
        .memory_actor_session_admit(&f.witness, &j, &next, COMMAND, &[], Some(12))
        .unwrap();
    assert_eq!(counts(&f), vec![2, 2, 1, 1, 4, 1, 2]);
}
#[test]
fn session_continuation_writes_are_atomic_and_retry_unchanged() {
    let (mut f, i, s, mut writes) = setup();
    f.store
        .memory_actor_session_admit(&f.witness, &i, &s, COMMAND, &writes, Some(11))
        .unwrap();
    complete(&mut f, &i, &s);
    let mut j = i.clone();
    j.id = "ac".repeat(16);
    let mut next = s.clone();
    next.epoch = 1;
    next.parent = Some(s.runtime.clone());
    writes[0].id = "ad".repeat(16);
    writes[0].expected_revision = Some(1);
    writes[0].record.revision = 2;
    let receipt = f
        .store
        .memory_actor_session_admit(&f.witness, &j, &next, COMMAND, &writes, Some(12))
        .unwrap();
    assert_eq!(receipt[0].record.revision, 2);
    assert_eq!(
        f.second()
            .memory_actor_session_admit(&f.witness, &j, &next, COMMAND, &writes, Some(13))
            .unwrap(),
        receipt
    );
    assert_eq!(counts(&f), vec![2, 2, 2, 2, 4, 1, 2]);
}
#[test]
fn session_original_retry_requires_current_query_and_write_pins() {
    for mode in 0..5 {
        let (mut f, i, s, writes) = setup();
        f.store
            .memory_actor_session_admit(&f.witness, &i, &s, COMMAND, &writes, Some(11))
            .unwrap();
        let before = counts(&f);
        let mut other = f.second();
        let now = match mode {
            0 => {
                other
                    .memory_revoke_grant(&f.access, u64::MAX - 3, Some(12))
                    .unwrap();
                13
            }
            1 => {
                let mut g = f.access.clone();
                g.generation += 1;
                other.memory_provision_grant(&g, Some(12)).unwrap();
                13
            }
            2 => 80,
            3 => 100,
            _ => {
                let mut g = f.access.clone();
                g.purpose = Purpose::Write;
                g.generation = 2;
                g.expires_unix_s = 200;
                other.memory_provision_grant(&g, Some(12)).unwrap();
                13
            }
        };
        assert!(
            other
                .memory_actor_session_admit(&f.witness, &i, &s, COMMAND, &writes, Some(now))
                .is_err(),
            "mode {mode}"
        );
        assert_eq!(before, counts(&f));
    }
}
#[test]
fn session_refuses_metadata_only_adoption_bounds_and_corruption() {
    let (mut f, i, s, writes) = setup();
    f.store.memory_admit(&f.witness, &i, Some(11)).unwrap();
    let before = counts(&f);
    assert!(
        f.store
            .memory_actor_session_admit(&f.witness, &i, &s, COMMAND, &writes, Some(11))
            .is_err()
    );
    assert_eq!(before, counts(&f));
    let (mut f, i, s, writes) = setup();
    assert!(
        f.store
            .memory_actor_session_admit(
                &f.witness,
                &i,
                &s,
                COMMAND,
                &vec![writes[0].clone(); 9],
                Some(11)
            )
            .is_err()
    );
    f.store
        .memory_actor_session_admit(&f.witness, &i, &s, COMMAND, &[], Some(11))
        .unwrap();
    db(&f).execute_batch("DROP TRIGGER scoped_memory_actor_sessions_v1_u; UPDATE scoped_memory_actor_sessions_v1 SET body=json_set(body,'$.intent.deadline_unix_s',999)").unwrap();
    assert!(
        f.second()
            .memory_actor_session_admit(&f.witness, &i, &s, COMMAND, &[], Some(12))
            .is_err()
    );
}
#[test]
fn session_independent_connections_identical_and_competing_admissions() {
    for identical in [true, false] {
        let (f, i, s, writes) = setup();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let results = std::thread::scope(|scope| {
            let mut handles = Vec::new();
            for n in 0..2 {
                let mut store = f.second();
                let barrier = barrier.clone();
                let mut intent = i.clone();
                if !identical && n == 1 {
                    intent.id = "ac".repeat(16);
                }
                let w = &f.witness;
                let s = &s;
                let writes = &writes;
                handles.push(scope.spawn(move || {
                    barrier.wait();
                    store.memory_actor_session_admit(w, &intent, s, COMMAND, writes, Some(11))
                }));
            }
            handles
                .into_iter()
                .map(|h| h.join().unwrap())
                .collect::<Vec<_>>()
        });
        assert_eq!(
            results.iter().filter(|r| r.is_ok()).count(),
            if identical { 2 } else { 1 }
        );
        if identical {
            assert_eq!(results[0].as_ref().unwrap(), results[1].as_ref().unwrap());
        }
        assert_eq!(counts(&f), vec![1, 1, 1, 1, 1, 0, 1]);
    }
}
#[test]
fn session_new_command_after_completed_deadline_is_metadata_only() {
    let (mut f, i, s, writes) = setup();
    f.store
        .memory_actor_session_admit(&f.witness, &i, &s, COMMAND, &writes, Some(11))
        .unwrap();
    complete(&mut f, &i, &s);
    let mut j = i.clone();
    j.id = "ac".repeat(16);
    j.deadline_unix_s = 200;
    let mut next = s.clone();
    next.epoch = 1;
    next.parent = Some(s.runtime.clone());
    // Old Write expires at 80, old Query intent at 100. New no-write command
    // requires current Query only, and does not read historical capsule bytes.
    f.store
        .memory_actor_session_admit(&f.witness, &j, &next, COMMAND, &[], Some(101))
        .unwrap();
    assert!(
        f.second()
            .memory_actor_session_admit(&f.witness, &i, &s, COMMAND, &writes, Some(101))
            .is_err()
    );
    assert!(
        f.second()
            .memory_capsule_read(&f.witness, &i, || Some(101))
            .is_err()
    );
}
#[test]
fn session_requires_query_and_write_full_union_and_exact_authority() {
    for mode in 0..4 {
        let (mut f, i, s, writes) = setup();
        match mode {
            0 => {
                f.store
                    .memory_revoke_grant(&f.access, u64::MAX - 3, Some(11))
                    .unwrap();
            }
            1 => {
                let mut g = f.access.clone();
                g.purpose = Purpose::Write;
                f.store.memory_revoke_grant(&g, 2, Some(11)).unwrap();
            }
            2 => {
                f.witness.delegation_generation -= 1;
            }
            _ => {
                let mut source = f.source.clone();
                source.source = "second-source".into();
                f.store.memory_bind_source(&source).unwrap();
                let mut g = f.access.clone();
                g.source = source.clone();
                f.store.memory_provision_grant(&g, Some(11)).unwrap();
                f.store
                    .memory_append_dependencies(&f.witness, &Purpose::Query, &[source], Some(11))
                    .unwrap();
                // Query-authorized dependency has no Write grant: entire batch refuses.
            }
        }
        let before = counts(&f);
        assert!(
            f.store
                .memory_actor_session_admit(&f.witness, &i, &s, COMMAND, &writes, Some(11))
                .is_err()
        );
        assert_eq!(before, counts(&f));
    }
}
#[test]
fn session_managed_target_refuses_legacy_reservation_without_stranding_head() {
    for with_writes in [false, true] {
        let (mut f, i, s, writes) = setup();
        f.store
            .memory_actor_session_admit(&f.witness, &i, &s, COMMAND, &writes, Some(11))
            .unwrap();
        complete(&mut f, &i, &s);
        let mut j = i.clone();
        j.id = "ac".repeat(16);
        f.store.memory_admit(&f.witness, &j, Some(12)).unwrap();
        let before = counts(&f);
        let audit = f.store.audit().unwrap();
        let result = if with_writes {
            f.store
                .memory_actor_epoch_admit(&f.witness, &j, 1, &s.runtime, &s.runtime, &[], Some(13))
                .map(|_| ())
        } else {
            f.store
                .memory_epoch_reserve(&f.witness, &j, 1, &s.runtime, &s.runtime, Some(13))
        };
        assert!(
            result.is_err(),
            "legacy reservation must not strand a session-managed target"
        );
        assert_eq!(before, counts(&f));
        assert_eq!(audit, f.store.audit().unwrap());
        assert_eq!(
            db(&f)
                .query_row("SELECT high FROM scoped_memory_clock", [], |r| r
                    .get::<_, String>(0))
                .unwrap(),
            "12"
        );
        // Original admission and the ordinary runtime transitions remain usable.
        f.second()
            .memory_actor_session_admit(&f.witness, &i, &s, COMMAND, &writes, Some(13))
            .unwrap();
        let mut k = i.clone();
        k.id = "ad".repeat(16);
        let mut next = s.clone();
        next.epoch = 1;
        next.parent = Some(s.runtime.clone());
        f.store
            .memory_actor_session_admit(&f.witness, &k, &next, COMMAND, &[], Some(13))
            .unwrap();
        f.store
            .memory_epoch_installed(&f.witness, &k, 1, &s.runtime, &next.runtime, Some(13))
            .unwrap();
        f.store
            .memory_epoch_begin(&f.witness, &k, 1, &s.runtime, &next.runtime, Some(13))
            .unwrap();
        f.store
            .memory_epoch_complete(
                &f.witness,
                &k,
                1,
                &s.runtime,
                &next.runtime,
                &next.runtime,
                Some(13),
            )
            .unwrap();
        f.second()
            .memory_actor_session_admit(&f.witness, &k, &next, COMMAND, &[], Some(13))
            .unwrap();
    }
}
#[test]
fn session_retry_refuses_incomplete_ancestor_without_advancing_audit_or_clock() {
    let (mut f, i, s, writes) = setup();
    f.store
        .memory_actor_session_admit(&f.witness, &i, &s, COMMAND, &writes, Some(11))
        .unwrap();
    complete(&mut f, &i, &s);
    let mut j = i.clone();
    j.id = "ac".repeat(16);
    let mut next = s.clone();
    next.epoch = 1;
    next.parent = Some(s.runtime.clone());
    f.store
        .memory_actor_session_admit(&f.witness, &j, &next, COMMAND, &[], Some(12))
        .unwrap();
    // Corruption control: final pin deliberately equals reservation, so removing
    // completion cannot be detected merely by comparing successor parent pins.
    let d = db(&f);
    d.execute_batch(
        "DROP TRIGGER scoped_memory_runtime_d; DELETE FROM scoped_memory_runtime WHERE sequence=3",
    )
    .unwrap();
    let before = counts(&f);
    let audit = f.store.audit().unwrap();
    let high: String = d
        .query_row("SELECT high FROM scoped_memory_clock", [], |r| r.get(0))
        .unwrap();
    assert!(
        f.second()
            .memory_actor_session_admit(&f.witness, &j, &next, COMMAND, &[], Some(13))
            .is_err(),
        "an unchanged head retry must refuse incomplete ancestor custody"
    );
    assert_eq!(before, counts(&f));
    assert_eq!(audit, f.store.audit().unwrap());
    assert_eq!(
        high,
        d.query_row("SELECT high FROM scoped_memory_clock", [], |r| r
            .get::<_, String>(0))
            .unwrap()
    );
}
#[test]
fn session_continuation_failure_rolls_back_new_revision_and_capsule() {
    let (mut f, i, s, mut writes) = setup();
    f.store
        .memory_actor_session_admit(&f.witness, &i, &s, COMMAND, &writes, Some(11))
        .unwrap();
    complete(&mut f, &i, &s);
    let mut j = i.clone();
    j.id = "ac".repeat(16);
    let mut next = s.clone();
    next.epoch = 1;
    next.parent = Some(s.runtime.clone());
    writes[0].id = "ad".repeat(16);
    writes[0].expected_revision = Some(1);
    writes[0].record.revision = 2;
    let before = counts(&f);
    let audit = f.store.audit().unwrap();
    db(&f).execute_batch("CREATE TRIGGER fail_epoch BEFORE INSERT ON scoped_memory_epochs BEGIN SELECT RAISE(ABORT,'epoch storage fault'); END;").unwrap();
    assert!(
        f.store
            .memory_actor_session_admit(&f.witness, &j, &next, COMMAND, &writes, Some(12))
            .is_err()
    );
    assert_eq!(before, counts(&f));
    assert_eq!(audit, f.store.audit().unwrap());
    db(&f).execute_batch("DROP TRIGGER fail_epoch").unwrap();
    f.store
        .memory_actor_session_admit(&f.witness, &j, &next, COMMAND, &writes, Some(12))
        .unwrap();
}
#[test]
fn session_history_refuses_deleted_dependency_before_private_capsules() {
    use coglet_hub::memory_boundary::{SessionHead, SessionRequest};
    let (mut f, i, s, writes) = setup();
    f.store
        .memory_actor_session_admit(&f.witness, &i, &s, COMMAND, &writes, Some(11))
        .unwrap();
    f.store
        .memory_capsule_prepare(
            &f.witness,
            &i,
            &s.runtime.configuration,
            b"synthetic-preparation",
            Some(11),
        )
        .unwrap();
    complete(&mut f, &i, &s);
    let request = SessionRequest {
        id: "ef".repeat(16),
        deadline_unix_s: 90,
        head: SessionHead {
            epoch: 0,
            pin: s.runtime.clone(),
        },
        additions: vec![],
    };
    assert_eq!(
        f.second()
            .memory_session_history(&f.witness, &request, || Some(12))
            .unwrap()
            .len(),
        1
    );
    let mut other = f.source.clone();
    other.source = "unrelated-live".into();
    f.store.memory_bind_source(&other).unwrap();
    let mut grant = f.access.clone();
    grant.source = other.clone();
    f.store.memory_provision_grant(&grant, Some(13)).unwrap();
    f.store
        .memory_append_dependencies(&f.witness, &Purpose::Query, &[other], Some(13))
        .unwrap();
    f.store
        .memory_revoke_grant(&f.access, f.access.generation + 1, Some(14))
        .unwrap();
    db(&f)
        .execute_batch("DROP TRIGGER scoped_memory_dependencies_d")
        .unwrap();
    db(&f)
        .execute(
            "DELETE FROM scoped_memory_dependencies WHERE key=?1",
            [&f.source.source],
        )
        .unwrap();
    let before = counts(&f);
    let audit = f.store.audit().unwrap();
    assert!(
        matches!(
            f.second()
                .memory_session_history(&f.witness, &request, || Some(15)),
            Err(coglet_hub::Error::Denied)
        ),
        "deleted dependency must not hide revoked historical source"
    );
    assert_eq!(counts(&f), before);
    assert_eq!(f.store.audit().unwrap(), audit);
}
