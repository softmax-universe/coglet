use super::*;
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires explicitly built native COGLET_TEST_COGLETD; real SIGKILL signing cut"]
async fn retained_lkg_restore_sigkill_after_reservation() {
    let temp = tempfile::tempdir().unwrap();
    let ready = temp.path().join("restore-ready");
    let log = temp.path().join("child.log");
    let stdout = std::fs::File::create(&log).unwrap();
    let mut child = Daemon(Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "operator_saga::managed_restart::retained_restore_native::retained_lkg_restore_signer_failure_fences_after_reopen", "--nocapture"])
        .env("COGLET_TEST_RESTORE_KILL_READY", &ready)
        .stdout(stdout.try_clone().unwrap()).stderr(stdout).spawn().unwrap());
    tokio::time::timeout(Duration::from_secs(100), async {
        while !ready.exists() {
            assert!(
                child.0.try_wait().unwrap().is_none(),
                "child refused cut: {}",
                std::fs::read_to_string(&log).unwrap()
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let root = std::path::PathBuf::from(std::fs::read_to_string(&ready).unwrap());
    child.0.kill().unwrap();
    assert!(!child.0.wait().unwrap().success());
    // Real reopen after process death. No signed bytes, runtime dispatch receipt,
    // completion marker or success audit can be invented for the burned claim.
    let _store = coglet_hub::Store::open(root.join("router/kernel.db")).unwrap();
    let db = rusqlite::Connection::open(root.join("router/kernel.db")).unwrap();
    let (operation, intent): (String, Vec<u8>) = db
        .query_row(
            "SELECT operation,intent FROM promotion_restore_v1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    let intent: Value = serde_json::from_slice(&intent).unwrap();
    assert_eq!(intent["generation"], "15");
    assert_eq!(
        db.query_row(
            "SELECT generation FROM promotion_signing_watermarks",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "15"
    );
    assert_eq!(
        db.query_row("SELECT generation FROM promotion_state", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "14"
    );
    for table in [
        "promotion_restore_signed_v1",
        "promotion_restore_completed_v1",
    ] {
        assert_eq!(
            db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM promotion_dispatch_attempts WHERE operation_id=?1",
            [&operation],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM promotion_dispatch_receipts WHERE operation_id=?1",
            [&operation],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    drop(db);
    drop(_store);
    std::fs::remove_dir_all(root).unwrap();
}
