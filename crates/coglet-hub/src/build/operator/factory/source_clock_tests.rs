use super::*;
#[test]
fn source_clock_fence_survives_reopen_and_correction() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("kernel.db");
    let mut store = Store::open(&path).unwrap();
    let epoch = AuthorityEpoch::open(&mut store, "synthetic-source-clock").unwrap();
    store.db.execute_batch("CREATE TABLE factory_source_fences_v1(owner TEXT,ticket TEXT,pending INTEGER NOT NULL,PRIMARY KEY(owner,ticket));").unwrap();
    let generation = epoch.current().unwrap();
    let (boot, micros) = coglet_runtime::supervisor_clock_sample().unwrap();
    let cut = wall_ms().unwrap() + 60_000;
    let normal = json!({"boot":boot,"continuous_ms":micros/1000,"unix_ms":wall_ms().unwrap()});
    assert!(observe(&normal, &epoch, generation, "owner", "original", cut).is_ok());
    // Synthetic mapping models a forward wall jump, then correction. It is not
    // a production wall-clock mutation or authenticated WAL corruption claim.
    let mut jumped = normal.clone();
    jumped["unix_ms"] = json!(cut + 1);
    assert!(observe(&jumped, &epoch, generation, "owner", "original", cut).is_err());
    assert!(observe(&normal, &epoch, generation, "owner", "original", cut).is_err());
    drop(epoch);
    drop(store);
    let mut store = Store::open(&path).unwrap();
    let epoch = AuthorityEpoch::open(&mut store, "synthetic-source-clock").unwrap();
    assert!(observe(&normal, &epoch, generation, "owner", "original", cut).is_err());
    assert!(observe(&normal, &epoch, generation, "owner", "sibling", cut).is_ok());
    let mut wrong_boot = normal.clone();
    wrong_boot["boot"] = json!("foreign-boot");
    assert!(observe(&wrong_boot, &epoch, generation, "owner", "reboot", cut).is_err());
    assert!(observe(&normal, &epoch, generation, "owner", "reboot", cut).is_err());
    store.db.execute_batch("CREATE TRIGGER deny_clear BEFORE UPDATE ON factory_source_fences_v1 WHEN NEW.ticket='failed-clear' AND NEW.pending=0 BEGIN SELECT RAISE(ABORT,'synthetic storage fault'); END;").unwrap();
    assert!(observe(&normal, &epoch, generation, "owner", "failed-clear", cut).is_err());
    store.db.execute_batch("DROP TRIGGER deny_clear;").unwrap();
    assert!(
        observe(&normal, &epoch, generation, "owner", "failed-clear", cut).is_err(),
        "failed observation retirement must remain fenced"
    );
}
