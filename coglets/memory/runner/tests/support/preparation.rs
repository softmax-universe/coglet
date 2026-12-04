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
    assert!(!capsule.pin().slot.contains('/'));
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

    for field in [
        "digest",
        "configuration",
        "guest",
        "target",
        "slot",
        "epoch",
        "parent",
    ] {
        let mut pin = capsule.pin().clone();
        match field {
            "digest" => pin.digest = "00".repeat(32),
            "configuration" => pin.configuration = "00".repeat(32),
            "guest" => pin.guest = "00".repeat(32),
            "target" => pin.target.push('x'),
            "slot" => pin.slot = "../foreign.wal".into(),
            "epoch" => pin.epoch += 1,
            _ => {
                pin.parent = Some(coglet_hub::memory_boundary::RuntimePin {
                    configuration: "00".repeat(32),
                    snapshot: "00".repeat(32),
                    trace: "00".repeat(32),
                })
            }
        }
        assert!(
            Preparation::decode(capsule.bytes(), &pin).is_err(),
            "{field}"
        );
    }
    let mut corrupt = capsule.bytes().to_vec();
    corrupt[0] ^= 1;
    assert!(Preparation::decode(&corrupt, capsule.pin()).is_err());
    assert!(Preparation::decode(&vec![0; MAX_PREPARATION_BYTES + 1], capsule.pin()).is_err());
    let mut noncanonical = capsule.bytes().to_vec();
    noncanonical.push(b' ');
    let mut pin = capsule.pin().clone();
    pin.digest = digest(&noncanonical);
    assert!(Preparation::decode(&noncanonical, &pin).is_err());
    let text = std::str::from_utf8(capsule.bytes()).unwrap();
    for changed in [
        text.replacen("\"version\":1", "\"version\":2", 1),
        text.replacen("{", "{\"unknown\":0,", 1),
    ] {
        let mut pin = capsule.pin().clone();
        pin.digest = digest(changed.as_bytes());
        assert!(Preparation::decode(changed.as_bytes(), &pin).is_err());
    }
    let mut bad_receipts = receipts.clone();
    bad_receipts[0].digest = "00".repeat(32);
    assert!(Preparation::encode(&f.actor_plan(1), &bad_receipts).is_err());
    assert!(Preparation::encode(&f.actor_plan(1), &[]).is_err());
    assert!(Preparation::encode(&f.plan(), &[]).is_err());
    // Decode does not renew original IDs or bypass expiry. No historical mount
    // method is added by this component.
    let (plan, _) = Preparation::decode(capsule.bytes(), capsule.pin()).unwrap();
    assert!(Runner::reopen_actor(f.store(), &f.wal(), &f.w, plan, || Some(100)).is_err());
    assert_eq!(std::fs::read(f.wal()).unwrap(), before);
}
