//! Component writer/registry controls, NOT installed private/provider proof.
use super::*;
use coglet_proto::{authority::publication::PublicationDrain, transport::ReplyPublication};

fn retire(authority: &Authority, drain: &PublicationDrain) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !authority.publication_drain_ready(drain).unwrap() {
        assert!(std::time::Instant::now() < deadline, "owner did not retire");
        std::thread::yield_now();
    }
}
fn snapshot(s: &Store) -> Vec<Vec<String>> {
    [
        "scoped_memory_sources",
        "scoped_memory_fences",
        "scoped_memory_grants",
        "scoped_memory_grant_history",
        "scoped_memory_clock",
        "scoped_memory_aborted_v1",
        "audit",
    ]
    .iter()
    .map(|table| {
        let mut q =
            s.db.prepare(&format!("SELECT * FROM {table} ORDER BY rowid"))
                .unwrap();
        let count = q.column_count();
        q.query_map([], |r| {
            Ok((0..count)
                .map(|n| format!("{:?}", r.get_ref(n).unwrap()))
                .collect::<Vec<_>>()
                .join("|"))
        })
        .unwrap()
        .collect::<std::result::Result<Vec<_>, _>>()
        .unwrap()
    })
    .collect()
}
#[test]
fn memory_publication_direct_invalidators_refuse_until_last_owner_in_both_open_orders() {
    for authority_first in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("kernel.db");
        let early = authority_first.then(|| Authority::open(&path).unwrap());
        let mut s = Store::open(&path).unwrap();
        let authority = early.unwrap_or_else(|| Authority::open(&path).unwrap());
        let g = access();
        s.memory_bind_source(&g.source).unwrap();
        s.memory_provision_grant(&g, Some(10)).unwrap();
        // A distinct connection is deliberately not protected by the owner's mutex.
        let mut other = Store::open(&path).unwrap();
        let owner = authority
            .register_publication(&"ab".repeat(32), &"cd".repeat(32), |_| Ok(()))
            .unwrap();
        let extra = owner.clone();
        let before = snapshot(&other);
        assert!(matches!(
            other.memory_revoke_grant(&g, 2, Some(20)),
            Err(Error::Storage(_))
        ));
        let mut replacement = g.clone();
        replacement.generation = 2;
        replacement.expires_unix_s = 200;
        assert!(matches!(
            other.memory_provision_grant(&replacement, Some(20)),
            Err(Error::Storage(_))
        ));
        assert!(matches!(
            other.memory_fence_source(&g.source),
            Err(Error::Storage(_))
        ));
        let mut source = g.source.clone();
        source.source = "new-source".into();
        assert!(matches!(
            other.memory_bind_source(&source),
            Err(Error::Storage(_))
        ));
        assert_eq!(
            snapshot(&other),
            before,
            "no audit, clock or grant-history partial effect"
        );
        // An exact no-effect retry is not a new configuration effect.
        other.memory_bind_source(&g.source).unwrap();
        other.memory_provision_grant(&g, Some(10)).unwrap();
        assert_eq!(snapshot(&other), before);
        let drain = PublicationDrain::new(&"11".repeat(16), &"22".repeat(32)).unwrap();
        authority.begin_publication_drain(&drain).unwrap();
        assert!(
            owner
                .with_poll(&mut || panic!("denial must precede successful invalidation"))
                .is_err()
        );
        drop(owner);
        assert!(!authority.publication_drain_ready(&drain).unwrap());
        assert!(other.memory_revoke_grant(&g, 2, Some(20)).is_err());
        drop(extra);
        retire(&authority, &drain);
        // Effect and drain completion use the SAME existing Store transaction.
        let tx = other
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        replacement.expires_unix_s = 0;
        grant_in(&tx, &replacement, true, Some(20)).unwrap();
        Authority::complete_publication_drain_in(&tx, &drain).unwrap();
        tx.commit().unwrap();
        drop(other);
        let reopened = Store::open(&path).unwrap();
        let body: String = reopened
            .db
            .query_row("SELECT body FROM scoped_memory_grants", [], |r| r.get(0))
            .unwrap();
        let retained: AccessGrant = decode(&body).unwrap();
        assert_eq!(retained, replacement);
        let count: i64 = reopened
            .db
            .query_row(
                "SELECT COUNT(*) FROM scoped_memory_grant_history",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 2);
    }
}

#[test]
fn memory_publication_raw_aliases_and_abort_cannot_bypass_writer_interlock() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("kernel.db");
    let mut s = Store::open(&path).unwrap();
    let authority = Authority::open(&path).unwrap();
    let g = access();
    s.memory_bind_source(&g.source).unwrap();
    s.memory_provision_grant(&g, Some(10)).unwrap();
    let owner = authority
        .register_publication(&"ab".repeat(32), &"cd".repeat(32), |_| Ok(()))
        .unwrap();
    let other = Store::open(&path).unwrap();
    let before = snapshot(&other);
    for sql in [
        "UPDATE scoped_memory_grants SET generation='2'",
        "DELETE FROM scoped_memory_grants",
        "INSERT OR REPLACE INTO scoped_memory_grants SELECT key,'2',body FROM scoped_memory_grants",
        "INSERT OR REPLACE INTO scoped_memory_grants SELECT 'foreign','2',body FROM scoped_memory_grants",
        "INSERT OR REPLACE INTO scoped_memory_grants(rowid,key,generation,body) SELECT rowid,'rowid-alias','2',body FROM scoped_memory_grants",
        "INSERT INTO scoped_memory_grants SELECT key,'2',body FROM scoped_memory_grants WHERE true ON CONFLICT(key) DO UPDATE SET generation=excluded.generation",
        "INSERT INTO scoped_memory_aborted_v1 VALUES('synthetic-target',0,'synthetic-pin')",
        "INSERT INTO scoped_memory_fences SELECT key,body FROM scoped_memory_sources",
        "INSERT INTO scoped_memory_sources SELECT 'foreign',body,generation FROM scoped_memory_sources",
    ] {
        let err = other.db.execute(sql, []).expect_err(sql);
        assert!(
            err.to_string().contains("live publication requires drain"),
            "{sql}: {err}"
        );
        assert_eq!(snapshot(&other), before, "{sql}");
    }
    // Retain ordinary progress rather than excluding the entire memory process.
    other
        .db
        .execute(
            "INSERT INTO scoped_memory_runtime VALUES('synthetic-target',0,'component-custody')",
            [],
        )
        .unwrap();
    other.db.execute("INSERT INTO scoped_memory_dependencies VALUES('synthetic-target','source','component-dependency')", []).unwrap();
    let drain = PublicationDrain::new(&"33".repeat(16), &"44".repeat(32)).unwrap();
    authority.begin_publication_drain(&drain).unwrap();
    drop(owner);
    retire(&authority, &drain);
    // Positive controls use the IDENTICAL SQL, after retirement. These synthetic
    // rows are not original runtime/WAL or authenticated abort authority.
    other
        .db
        .execute(
            "INSERT INTO scoped_memory_aborted_v1 VALUES('synthetic-target',0,'synthetic-pin')",
            [],
        )
        .unwrap();
    other
        .db
        .execute(
            "INSERT INTO scoped_memory_fences SELECT key,body FROM scoped_memory_sources",
            [],
        )
        .unwrap();
}

#[test]
fn memory_publication_upgrade_installs_fences_without_rewriting_original_custody() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("kernel.db");
    let mut s = Store::open(&path).unwrap();
    let g = access();
    s.memory_bind_source(&g.source).unwrap();
    s.memory_provision_grant(&g, Some(10)).unwrap();
    // Model the exact older schema without the additive interlocks.
    for table in [
        "scoped_memory_sources",
        "scoped_memory_fences",
        "scoped_memory_grants",
        "scoped_memory_aborted_v1",
    ] {
        for event in ["INSERT", "UPDATE", "DELETE"] {
            s.db.execute_batch(&format!("DROP TRIGGER {table}_publication_{event}"))
                .unwrap();
        }
    }
    let authority = Authority::open(&path).unwrap();
    let owner = authority
        .register_publication(&"ab".repeat(32), &"cd".repeat(32), |_| Ok(()))
        .unwrap();
    let before = snapshot(&s);
    drop(s);
    let mut reopened = Store::open(&path).unwrap();
    assert_eq!(snapshot(&reopened), before);
    assert!(reopened.memory_revoke_grant(&g, 2, Some(20)).is_err());
    assert_eq!(snapshot(&reopened), before);
    assert!(
        owner.with_poll(&mut || Ok(())).is_ok(),
        "schema upgrade must not retire original owner"
    );
    let active: i64 = reopened
        .db
        .query_row(
            "SELECT COUNT(*) FROM proto_publications WHERE active=1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(active, 1);
}
