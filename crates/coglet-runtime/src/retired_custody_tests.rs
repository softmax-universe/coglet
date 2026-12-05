//! Local historical SQL startup fencing, not an old-wire or guest proof.
use super::*;
use iroh::SecretKey;

#[tokio::test]
async fn retired_queued_original_blocks_handler_before_recovery_tasks() {
    let dir = tempfile::tempdir().unwrap();
    let hub = SecretKey::from_bytes(&[31; 32]).public();
    let device = SecretKey::from_bytes(&[32; 32]).public();
    let target = format!("coglet:{}", SecretKey::from_bytes(&[33; 32]).public());
    let authority_path = dir.path().join("authority.db");
    let authority = Authority::open(&authority_path).unwrap();
    let _history = AcceptedRefStore::new(authority.clone()).unwrap();
    let db = rusqlite::Connection::open(&authority_path).unwrap();
    let id = "ab".repeat(16);
    let original = json!({"operation_id":id,"state":"queued","step":null,"error":null}).to_string();
    // Seed retained storage directly, never invoke a removed admission API.
    db.execute("INSERT INTO proto_ref_audit VALUES(1,?1,?2,'refs/heads/hub','authoritative','{}',?1,'original',NULL,'7','9','10',X'010203')", rusqlite::params![hub.to_string(),target]).unwrap();
    db.execute(
        "INSERT INTO proto_git_operations VALUES(?1,?2,?3,'immutable-digest',?4,1)",
        rusqlite::params![hub.to_string(), id, target, original],
    )
    .unwrap();
    db.execute(
        "INSERT INTO proto_git_intents VALUES(?1,?2,?3,'original-request')",
        rusqlite::params![hub.to_string(), id, target],
    )
    .unwrap();
    let config = DeviceConfig {
        hub,
        device,
        wal_root: dir.path().join("wal"),
        quarantine: dir.path().join("quarantine"),
        catalog: json!([]),
        grants: json!({"coglet":target,"operations":[],"resources":[]}),
        kill_switch: None,
        targets: BTreeMap::from([(
            target.clone(),
            TargetPin {
                contract_profile: Default::default(),
                trusted_extension_catalog: None,
                trusted_extension_catalogs: None,
                gateway_origin: None,
                trace_archive: None,
                manage: ManageLimits::default(),
                grant_generation: 7,
                delegation_generation: 9,
                native_schedule: None,
            },
        )]),
        adapter: None,
        profile: None,
    };
    for _ in 0..2 {
        let result = DeviceHandler::new(
            config.clone(),
            Authority::open(&authority_path).unwrap(),
            dir.path().join("no-validator-may-run"),
            Arc::new(|| panic!("no execution authority may be sampled")),
        );
        assert!(
            matches!(result, Err(ref e) if e == "unresolved or corrupt retired operation custody")
        );
        assert_eq!(std::fs::read_dir(&config.wal_root).unwrap().count(), 0);
        assert_eq!(std::fs::read_dir(&config.quarantine).unwrap().count(), 0);
        let retained:(String,String,String,Vec<u8>) = db.query_row(
            "SELECT o.digest,o.receipt,i.request,a.bundle FROM proto_git_operations o JOIN proto_git_intents i USING(peer,operation_id,target) JOIN proto_ref_audit a ON a.id=o.audit_id", [],
            |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
        assert_eq!(
            retained,
            (
                "immutable-digest".into(),
                original.clone(),
                "original-request".into(),
                vec![1, 2, 3]
            )
        );
        assert_eq!(
            db.query_row("SELECT count(*) FROM proto_patch_operations", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM proto_preinstall_boundaries",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
    }
    // Valid-looking terminal values cannot hide loss of the original custody
    // schema. Reopen the actual production constructor, preserving the bad row
    // as evidence rather than repairing or deleting it.
    db.execute_batch("DROP TABLE proto_git_operations; CREATE TABLE proto_git_operations(peer TEXT,operation_id TEXT,target TEXT,receipt TEXT)").unwrap();
    let terminal = json!({"operation_id":id,"state":"applied","step":0,"error":null}).to_string();
    db.execute(
        "INSERT INTO proto_git_operations VALUES(?1,?2,?3,?4)",
        rusqlite::params![hub.to_string(), id, target, terminal],
    )
    .unwrap();
    let result = DeviceHandler::new(
        config.clone(),
        Authority::open(&authority_path).unwrap(),
        dir.path().join("no-validator-may-run"),
        Arc::new(|| panic!("no execution authority may be sampled")),
    );
    assert!(matches!(result, Err(ref e) if e == "unresolved or corrupt retired operation custody"));
    assert_eq!(std::fs::read_dir(&config.wal_root).unwrap().count(), 0);
    assert_eq!(std::fs::read_dir(&config.quarantine).unwrap().count(), 0);
    let retained: String = db
        .query_row("SELECT receipt FROM proto_git_operations", [], |r| r.get(0))
        .unwrap();
    assert_eq!(retained, terminal);
}
