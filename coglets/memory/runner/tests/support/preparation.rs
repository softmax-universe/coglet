use super::*;
use coglet_memory_runner::preparation::{MAX_PREPARATION_BYTES, Preparation};

#[test]
fn compiled_actor_preparation_roundtrip_preserves_live_gates_and_replay() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    f.actor_seed();
    f.store()
        .memory_provision_grant(&f.write_grant(), Some(10))
        .unwrap();
    let mut runner = f.actor_create().unwrap();
    let result = runner.query_actor(&f.w, || Some(12)).unwrap();
    let receipts = runner.write_receipts().to_vec();
    drop(runner);
    let capsule = Preparation::encode(&f.actor_plan(1), &receipts).unwrap();
    assert_eq!(format!("{capsule:?}"), "Preparation(<private>)");
    let second = Preparation::encode(&f.actor_plan(1), &receipts).unwrap();
    assert_eq!(capsule.bytes(), second.bytes());
    assert_eq!(capsule.pin(), second.pin());
    assert!(!capsule.pin().slot().contains('/'));
    let (plan, decoded_receipts) = Preparation::decode(capsule.bytes(), capsule.pin()).unwrap();
    assert_eq!(decoded_receipts, receipts);
    let before = std::fs::read(f.wal()).unwrap();
    let mut runner = Runner::reopen_actor(f.store(), &f.wal(), &f.w, plan, || Some(15)).unwrap();
    assert_eq!(runner.query_actor(&f.w, || Some(16)).unwrap(), result);
    drop(runner);
    assert_eq!(std::fs::read(f.wal()).unwrap(), before);
    let wal = DurableStore::open(&f.wal()).unwrap();
    let setup = wal.state().unwrap()["runtime"]["initial_setup"].clone();
    let mut replay = Runtime::from_fixture(&setup).unwrap();
    let mut engine = NativeEngine::new(
        f.wasm.clone(),
        &setup["manifest"]["budgets"],
        32000000,
        262144,
    )
    .unwrap();
    let hashes = replay.replay(wal.records(), &mut engine).unwrap();
    assert_eq!(hashes.len(), 1);
    assert_eq!(hashes[0], wal.records()[0]["output_hash"]);
    drop(engine);
    drop(wal);

    let mut corrupt = capsule.bytes().to_vec();
    corrupt[0] ^= 1;
    assert!(Preparation::decode(&corrupt, capsule.pin()).is_err());
    assert!(Preparation::decode(&vec![0; MAX_PREPARATION_BYTES + 1], capsule.pin()).is_err());
    let mut noncanonical = capsule.bytes().to_vec();
    noncanonical.push(b' ');
    assert!(Preparation::decode(&noncanonical, capsule.pin()).is_err());
    let text = std::str::from_utf8(capsule.bytes()).unwrap();
    for changed in [
        text.replacen("\"version\":1", "\"version\":2", 1),
        text.replacen("{", "{\"unknown\":0,", 1),
    ] {
        assert!(Preparation::decode(changed.as_bytes(), capsule.pin()).is_err());
    }
    // Recompute a self-consistent public JSON digest after changing the actual
    // inbox, corpus or host mirror. None can manufacture a new opaque pin; only
    // encode of an already valid QueryPlan can produce one (compile-fail API
    // controls cover both deserialization and direct-field construction).
    let mut changed: serde_json::Value = serde_json::from_slice(capsule.bytes()).unwrap();
    for field in ["setup", "records", "dependencies", "index"] {
        let mut forged = changed.clone();
        forged[field] = serde_json::Value::Null;
        let bytes = serde_json::to_vec(&forged).unwrap();
        assert_ne!(digest(&bytes), capsule.pin().digest());
        assert!(Preparation::decode(&bytes, capsule.pin()).is_err());
    }
    changed["intent"]["command_digest"] = serde_json::json!("00".repeat(32));
    assert!(Preparation::decode(&serde_json::to_vec(&changed).unwrap(), capsule.pin()).is_err());
    let other = Preparation::encode(&f.actor_plan(2), &receipts);
    assert!(other.is_err()); // changed write generation cannot reuse the receipt
    let mut bad_receipts = receipts.clone();
    bad_receipts[0].digest = "00".repeat(32);
    assert!(Preparation::encode(&f.actor_plan(1), &bad_receipts).is_err());
    assert!(Preparation::encode(&f.actor_plan(1), &[]).is_err());
    assert!(Preparation::encode(&f.plan(), &[]).is_err());
    let (plan, _) = Preparation::decode(capsule.bytes(), capsule.pin()).unwrap();
    assert!(Runner::reopen_actor(f.store(), &f.wal(), &f.w, plan, || Some(100)).is_err());
    assert_eq!(std::fs::read(f.wal()).unwrap(), before);
}
