use coglet_hub::{hash::sha256_hex, sqlite};
use rusqlite::Connection;
use std::time::{Duration, Instant};

#[test]
fn canonical_sha256_vectors() {
    assert_eq!(
        sha256_hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        sha256_hex("abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn explicit_connection_settings_preserve_schema_and_lock_policy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shared.db");
    let db = Connection::open(&path).unwrap();
    sqlite::busy_timeout(&db, Duration::ZERO).unwrap();
    sqlite::foreign_keys(&db).unwrap();
    sqlite::wal_full(&db).unwrap();
    sqlite::untrusted_schema(&db).unwrap();
    for (pragma, expected) in [
        ("synchronous", 2),
        ("foreign_keys", 1),
        ("trusted_schema", 0),
        ("busy_timeout", 0),
    ] {
        assert_eq!(
            db.query_row(&format!("PRAGMA {pragma}"), [], |r| r.get::<_, i64>(0))
                .unwrap(),
            expected
        );
    }
    assert_eq!(
        db.query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "wal"
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM sqlite_master", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    let other = Connection::open(&path).unwrap();
    sqlite::busy_timeout(&other, Duration::from_millis(20)).unwrap();
    assert_eq!(
        other
            .query_row("PRAGMA busy_timeout", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        20
    );
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    sqlite::busy_timeout(&other, Duration::ZERO).unwrap();
    let start = Instant::now();
    assert!(other.execute_batch("BEGIN IMMEDIATE").is_err());
    assert!(start.elapsed() < Duration::from_secs(1));
}
