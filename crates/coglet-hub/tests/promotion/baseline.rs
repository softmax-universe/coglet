//! Component fixtures only, not native installation or probation proof.
use super::*;

#[cfg(unix)]
#[tokio::test]
async fn policy_replacement_requires_exact_lkg_generation_and_tree_for_stable() {
    for (lkg_generation, lkg_tree, expected) in [
        ("7", "c", "stable"),
        ("6", "c", "baseline"),
        ("7", "d", "baseline"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (k, _, target) = setup(dir.path()).await;
        let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
        db.execute(
            "INSERT INTO promotion_state VALUES(?1,'7',?2,NULL,'stable')",
            rusqlite::params![target, "c".repeat(64)],
        )
        .unwrap();
        // Deliberately seeded component custody, not a native stable proof.
        db.execute(
            "INSERT INTO promotion_lkg_snapshots VALUES(?1,?2,'op','proposal',?3,'health',?4)",
            rusqlite::params![
                target,
                lkg_generation,
                lkg_tree.repeat(64),
                b"{}".as_slice()
            ],
        )
        .unwrap();
        db.execute(
            "INSERT INTO promotion_lkg_current VALUES(?1,?2)",
            rusqlite::params![target, lkg_generation],
        )
        .unwrap();
        let mut v = propose(&target, "1");
        v["expected_generation"] = json!(7);
        v["base"] = json!("c".repeat(64));
        v["gates"][0]["base"] = v["base"].clone();
        assert_eq!(request(&k, caller(), &v).await["ok"], true);
        k.install_policy(
            wire::encode(&policy(&target, "b")).unwrap(),
            Some("a".repeat(32)),
        )
        .await
        .unwrap();
        assert_eq!(
            db.query_row("SELECT state FROM promotion_state", [], |r| r
                .get::<_, String>(0))
                .unwrap(),
            expected
        );
    }
}

#[tokio::test]
async fn baseline_requires_exact_base_and_never_becomes_stable_on_policy_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let (k, hub, target) = setup(dir.path()).await;
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    let tree = "c".repeat(64);
    db.execute(
        "INSERT INTO promotion_state VALUES(?1,'7',?2,NULL,'baseline')",
        rusqlite::params![target, tree],
    )
    .unwrap();
    let mut v = propose(&target, "1");
    v["expected_generation"] = json!(7);
    assert_eq!(request(&k, caller(), &v).await["error"]["code"], "conflict");
    v["correlation_id"] = json!("2".repeat(32));
    v["base"] = json!(tree);
    v["gates"][0]["base"] = json!(tree);
    assert_eq!(request(&k, caller(), &v).await["ok"], true);
    let k = Kernel::open(dir.path(), hub, Arc::new(|| Some(1))).unwrap();
    k.install_policy(
        wire::encode(&policy(&target, "b")).unwrap(),
        Some("a".repeat(32)),
    )
    .await
    .unwrap();
    let state: (String, String, String) = db
        .query_row(
            "SELECT generation,live_commit,state FROM promotion_state",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(state, ("7".into(), tree, "baseline".into()));
    #[cfg(unix)]
    assert_eq!(
        db.query_row("SELECT count(*) FROM promotion_lkg_snapshots", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}
