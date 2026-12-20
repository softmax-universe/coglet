//! A build without the experimental ownership implementation cannot interpret
//! its durable fences as legacy public queues.
#![cfg(not(feature = "private-ownership-foundation"))]

#[test]
fn ownership_feature_disabled_store_refuses_existing_ownership_state() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("kernel.db");
    let raw = rusqlite::Connection::open(&path).unwrap();
    raw.execute_batch("CREATE TABLE private_policy(source TEXT PRIMARY KEY); INSERT INTO private_policy VALUES('private-source');").unwrap();
    assert!(matches!(
        coglet_hub::Store::open(&path),
        Err(coglet_hub::Error::UnsupportedVersion)
    ));
    let count: i64 = raw
        .query_row("SELECT count(*) FROM private_policy", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 1);
}
