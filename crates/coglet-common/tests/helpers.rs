#[test]
fn canonical_sha256_vectors() {
    assert_eq!(
        coglet_common::hash::sha256_hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        coglet_common::hash::sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[cfg(feature = "sqlite")]
#[test]
fn sqlite_helpers_apply_only_requested_pragmas() {
    use coglet_common::sqlite;
    let db = rusqlite::Connection::open_in_memory().unwrap();
    sqlite::busy_timeout(&db, std::time::Duration::from_millis(123)).unwrap();
    sqlite::foreign_keys(&db).unwrap();
    sqlite::untrusted_schema(&db).unwrap();
    sqlite::wal_full(&db).unwrap();
    for (pragma, expected) in [
        ("busy_timeout", 123),
        ("foreign_keys", 1),
        ("trusted_schema", 0),
        ("synchronous", 2),
    ] {
        let value: i64 = db.pragma_query_value(None, pragma, |r| r.get(0)).unwrap();
        assert_eq!(value, expected, "{pragma}");
    }
}

#[cfg(feature = "sqlite")]
#[test]
fn delete_full_preserves_other_connection_policy() {
    use coglet_common::sqlite;
    // A file-backed connection distinguishes DELETE from in-memory journaling.
    let path = std::env::temp_dir().join(format!(
        "coglet-common-delete-{}.sqlite3",
        std::process::id()
    ));
    let db = rusqlite::Connection::open(&path).unwrap();
    sqlite::wal_full(&db).unwrap();
    sqlite::busy_timeout(&db, std::time::Duration::from_millis(321)).unwrap();
    sqlite::foreign_keys(&db).unwrap();
    sqlite::untrusted_schema(&db).unwrap();
    sqlite::delete_full(&db).unwrap();
    let mode: String = db
        .pragma_query_value(None, "journal_mode", |r| r.get(0))
        .unwrap();
    assert_eq!(mode, "delete");
    for (pragma, expected) in [
        ("synchronous", 2),
        ("busy_timeout", 321),
        ("foreign_keys", 1),
        ("trusted_schema", 0),
    ] {
        let value: i64 = db.pragma_query_value(None, pragma, |r| r.get(0)).unwrap();
        assert_eq!(value, expected, "{pragma}");
    }
    drop(db);
    std::fs::remove_file(path).unwrap();
}
