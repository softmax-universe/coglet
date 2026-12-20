//! Synthetic Store-integrity controls; no guest execution or historical mount.
use super::*;
use coglet_hub::memory_boundary::RuntimePin;
use rusqlite::{Connection, params};

fn pin(n: u64) -> RuntimePin {
    RuntimePin {
        configuration: format!("{n:064x}"),
        snapshot: format!("{:064x}", n + 1),
        trace: format!("{:064x}", n + 2),
    }
}
fn intent(f: &Fixture, n: u64) -> Intent {
    Intent {
        id: format!("{n:032x}"),
        ..f.intent()
    }
}
fn history() -> (Fixture, RuntimePin) {
    let mut f = Fixture::new();
    f.configured();
    let i = intent(&f, 1);
    f.store.memory_admit(&f.witness, &i, Some(11)).unwrap();
    let initial = pin(10);
    let final_pin = RuntimePin {
        snapshot: "aa".repeat(32),
        trace: "bb".repeat(32),
        ..initial.clone()
    };
    f.store
        .memory_runtime_reserve(&f.witness, &i, &initial, Some(11))
        .unwrap();
    f.store
        .memory_runtime_installed(&f.witness, &i, &initial, Some(11))
        .unwrap();
    f.store
        .memory_runtime_begin(&f.witness, &i, &initial, Some(11))
        .unwrap();
    f.store
        .memory_runtime_complete(&f.witness, &i, &initial, &final_pin, Some(11))
        .unwrap();
    let i = intent(&f, 2);
    let next = pin(20);
    f.store.memory_admit(&f.witness, &i, Some(11)).unwrap();
    f.store
        .memory_epoch_reserve(&f.witness, &i, 1, &final_pin, &next, Some(11))
        .unwrap();
    f.store
        .memory_epoch_installed(&f.witness, &i, 1, &final_pin, &next, Some(11))
        .unwrap();
    f.store
        .memory_epoch_begin(&f.witness, &i, 1, &final_pin, &next, Some(11))
        .unwrap();
    f.store
        .memory_epoch_complete(&f.witness, &i, 1, &final_pin, &next, &next, Some(11))
        .unwrap();
    (f, next)
}
fn db(f: &Fixture) -> Connection {
    Connection::open(f.root.path().join("kernel.db")).unwrap()
}
fn reserve(f: &mut Fixture, parent: &RuntimePin, epoch: u64) -> coglet_hub::Result<()> {
    let i = intent(f, 3);
    f.store.memory_admit(&f.witness, &i, Some(12)).unwrap();
    f.store
        .memory_epoch_reserve(&f.witness, &i, epoch, parent, &pin(30), Some(12))
}

#[test]
fn completed_history_rejects_corrupt_earlier_base_with_valid_final_row() {
    for (path, value) in [
        ("$.pin.configuration", json!("00".repeat(32))),
        ("$.pin.snapshot", json!("01".repeat(32))),
        ("$.pin.trace", json!("not-a-hash")),
        ("$.unexpected", json!(true)),
        ("$.original", json!("{}")),
    ] {
        let (mut f, parent) = history();
        let d = db(&f);
        d.execute_batch("DROP TRIGGER scoped_memory_runtime_u")
            .unwrap();
        d.execute(
            "UPDATE scoped_memory_runtime SET body=json_set(body,?1,json(?2)) WHERE sequence=1",
            params![path, value.to_string()],
        )
        .unwrap();
        assert!(
            reserve(&mut f, &parent, 2).is_err(),
            "accepted corrupt earlier base {path}"
        );
    }
}

#[test]
fn completed_history_rejects_gaps_and_unfinished_earlier_epochs() {
    for sql in [
        "DROP TRIGGER scoped_memory_runtime_d; DELETE FROM scoped_memory_runtime WHERE sequence=1;",
        "DROP TRIGGER scoped_memory_epochs_u; UPDATE scoped_memory_epochs SET sequence=5 WHERE sequence=1;",
        "DROP TRIGGER scoped_memory_epochs_u; UPDATE scoped_memory_epochs SET epoch=2;",
        "DROP TRIGGER scoped_memory_epochs_d; DELETE FROM scoped_memory_epochs WHERE sequence=2;",
        "DROP TRIGGER scoped_memory_epochs_u; UPDATE scoped_memory_epochs SET epoch=0;",
        "DROP TRIGGER scoped_memory_epochs_u; UPDATE scoped_memory_epochs SET epoch=-1;",
    ] {
        let (mut f, parent) = history();
        db(&f).execute_batch(sql).unwrap();
        assert!(reserve(&mut f, &parent, 2).is_err(), "accepted {sql}");
    }
}

#[test]
fn completed_history_rejects_parent_and_admission_mismatch() {
    for sql in [
        "DROP TRIGGER scoped_memory_epochs_u; UPDATE scoped_memory_epochs SET body=json_set(body,'$.parent.snapshot',printf('%064d',9)) WHERE sequence=0;",
        "DROP TRIGGER scoped_memory_epochs_u; UPDATE scoped_memory_epochs SET body=json_set(body,'$.pin.configuration',printf('%064d',9)) WHERE sequence=1;",
        "DROP TRIGGER scoped_memory_epochs_u; UPDATE scoped_memory_epochs SET body=json_set(body,'$.pin.trace','invalid') WHERE sequence=3;",
        "DROP TRIGGER scoped_memory_intents_d; DELETE FROM scoped_memory_intents WHERE key=printf('%032d',1);",
        "DROP TRIGGER scoped_memory_intents_u; UPDATE scoped_memory_intents SET body='{}' WHERE key=printf('%032d',2);",
    ] {
        let (mut f, parent) = history();
        db(&f).execute_batch(sql).unwrap();
        assert!(reserve(&mut f, &parent, 2).is_err(), "accepted {sql}");
    }
}

#[test]
fn completed_history_refuses_stale_fork_and_pending_head() {
    let (mut f, parent) = history();
    reserve(&mut f, &parent, 2).unwrap();
    let i = intent(&f, 4);
    f.store.memory_admit(&f.witness, &i, Some(12)).unwrap();
    let mut second = f.second();
    assert!(
        second
            .memory_epoch_reserve(&f.witness, &i, 2, &parent, &pin(40), Some(12))
            .is_err()
    );
    assert!(
        second
            .memory_epoch_reserve(&f.witness, &i, 3, &pin(30), &pin(40), Some(12))
            .is_err()
    );
}

#[test]
fn completed_history_accepts_distinct_configs_and_reopen_without_renewing_old_ids() {
    let (mut f, parent) = history();
    let old = intent(&f, 1);
    // Metadata integrity is independent of old expiry; existing live APIs still deny.
    let mut fresh = intent(&f, 3);
    fresh.deadline_unix_s = 200;
    f.store.memory_admit(&f.witness, &fresh, Some(101)).unwrap();
    assert!(
        f.store
            .memory_runtime_expected(&f.witness, &old, Some(101))
            .is_err()
    );
    assert!(
        f.store
            .memory_publication(&f.witness, &old, Some(101))
            .is_err()
    );
    let mut reopened = f.second();
    reopened
        .memory_epoch_reserve(&f.witness, &fresh, 2, &parent, &pin(30), Some(101))
        .unwrap();
}

#[test]
fn completed_history_rejects_reused_original_intent_and_out_of_range_epochs() {
    for sql in [
        "DROP TRIGGER scoped_memory_epochs_u; UPDATE scoped_memory_epochs SET body=json_set(body,'$.original',(SELECT json_extract(body,'$.original') FROM scoped_memory_runtime WHERE sequence=0));",
        "DROP TRIGGER scoped_memory_epochs_u; UPDATE scoped_memory_epochs SET epoch=1025;",
        "DROP TRIGGER scoped_memory_runtime_u; UPDATE scoped_memory_runtime SET sequence=4 WHERE sequence=1;",
    ] {
        let (mut f, parent) = history();
        db(&f).execute_batch(sql).unwrap();
        assert!(reserve(&mut f, &parent, 2).is_err(), "accepted {sql}");
    }
}

#[test]
fn completed_history_rejects_aliased_or_foreign_originals_even_when_rows_agree() {
    for (path, value) in [
        ("$.intent.purpose.extra", json!(true)),
        (
            "$.witness.target",
            json!(format!("coglet:{}", "fe".repeat(32))),
        ),
        ("$.extra", json!(true)),
        ("$.witness.ticket", json!(null)),
    ] {
        let (mut f, parent) = history();
        let d = db(&f);
        d.execute_batch(
            "DROP TRIGGER scoped_memory_runtime_u; DROP TRIGGER scoped_memory_intents_u;",
        )
        .unwrap();
        let original: String = d.query_row("SELECT json_extract(body,'$.original') FROM scoped_memory_runtime WHERE sequence=0", [], |r| r.get(0)).unwrap();
        let changed: String = d
            .query_row(
                "SELECT json_set(?1,?2,json(?3))",
                params![original, path, value.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        d.execute(
            "UPDATE scoped_memory_runtime SET body=json_set(body,'$.original',?1)",
            [&changed],
        )
        .unwrap();
        d.execute(
            "UPDATE scoped_memory_intents SET body=?1 WHERE key=?2",
            params![changed, format!("{:032x}", 1)],
        )
        .unwrap();
        assert!(
            reserve(&mut f, &parent, 2).is_err(),
            "accepted historical alias {path}"
        );
    }
}

#[test]
fn completed_history_independent_connections_serialize_next_head() {
    let (mut f, parent) = history();
    let a = intent(&f, 3);
    let b = intent(&f, 4);
    for i in [&a, &b] {
        f.store.memory_admit(&f.witness, i, Some(12)).unwrap();
    }
    let mut left = f.second();
    let mut right = f.second();
    let barrier = std::sync::Barrier::new(2);
    let w = &f.witness;
    let (a, b) = std::thread::scope(|s| {
        let a = s.spawn(|| {
            barrier.wait();
            left.memory_epoch_reserve(w, &a, 2, &parent, &pin(30), Some(12))
        });
        let b = s.spawn(|| {
            barrier.wait();
            right.memory_epoch_reserve(w, &b, 2, &parent, &pin(40), Some(12))
        });
        (a.join().unwrap(), b.join().unwrap())
    });
    assert_eq!(usize::from(a.is_ok()) + usize::from(b.is_ok()), 1);
    assert_eq!(
        db(&f)
            .query_row(
                "SELECT count(*) FROM scoped_memory_epochs WHERE epoch=2",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
}

#[test]
fn completed_history_new_actor_write_refuses_corrupt_base_without_partial_rows() {
    use coglet_hub::memory_boundary::{ActorWrite, Record};
    let (mut f, parent) = history();
    let mut grant = f.access.clone();
    grant.purpose = Purpose::Write;
    f.store.memory_provision_grant(&grant, Some(12)).unwrap();
    let i = intent(&f, 3);
    f.store.memory_admit(&f.witness, &i, Some(12)).unwrap();
    let write = ActorWrite {
        id: "dd".repeat(16),
        record: Record {
            id: "local-note".into(),
            revision: 1,
            source: f.source.clone(),
            text_digest: "ee".repeat(32),
        },
        expected_revision: None,
        grant_generation: grant.generation,
    };
    let d = db(&f);
    d.execute_batch("DROP TRIGGER scoped_memory_runtime_u; UPDATE scoped_memory_runtime SET body='{}' WHERE sequence=1;").unwrap();
    let before: i64 = d
        .query_row("SELECT count(*) FROM audit", [], |r| r.get(0))
        .unwrap();
    assert!(
        f.store
            .memory_actor_epoch_admit(&f.witness, &i, 2, &parent, &pin(30), &[write], Some(12))
            .is_err()
    );
    for table in [
        "scoped_memory_writes",
        "scoped_memory_records",
        "scoped_memory_record_bindings",
    ] {
        assert_eq!(
            d.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0,
            "{table}"
        );
    }
    assert_eq!(
        d.query_row("SELECT count(*) FROM audit", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        before
    );
    assert_eq!(
        d.query_row(
            "SELECT count(*) FROM scoped_memory_epochs WHERE epoch=2",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}

#[test]
fn completed_history_empty_batch_refusal_rolls_back_audit_and_reservation() {
    let (mut f, parent) = history();
    let i = intent(&f, 3);
    f.store.memory_admit(&f.witness, &i, Some(12)).unwrap();
    let d = db(&f);
    d.execute_batch("DROP TRIGGER scoped_memory_runtime_u; UPDATE scoped_memory_runtime SET body='{}' WHERE sequence=0;").unwrap();
    let before: i64 = d
        .query_row("SELECT count(*) FROM audit", [], |r| r.get(0))
        .unwrap();
    assert!(
        f.store
            .memory_actor_epoch_admit(&f.witness, &i, 2, &parent, &pin(30), &[], Some(12))
            .is_err()
    );
    assert_eq!(
        d.query_row("SELECT count(*) FROM audit", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        before
    );
    assert_eq!(
        d.query_row(
            "SELECT count(*) FROM scoped_memory_epochs WHERE epoch=2",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}
