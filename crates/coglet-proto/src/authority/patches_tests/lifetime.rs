//! Supported local Authority transitions and real original SQL reopen.
//! Synthetic verifier/data-only Wasm: NOT wire, daemon, install or key rotation.
use super::*;

fn renewed(f: &Fixture, pins: &PatchPins) -> serde_json::Value {
    let key = SigningKey::from_bytes(&[3; 32]);
    let statement = json!({"purpose":"delegation","hub":pins.hub.to_string(),
        "device":pins.device.to_string(),"coglet":f.coglet,
        "generation":pins.delegation_generation,"expires":1000,
        "methods":["hub.cancel","hub.install","manage.patch"]});
    let signature = key.sign(&crate::signing::preimage("delegation", &statement).unwrap());
    json!({"statement":statement,"signer":hex::encode(key.verifying_key().as_bytes()),
        "signature":hex::encode(signature.to_bytes())})
}

fn watermark_at(authority: &Authority, pins: &PatchPins, target: &str) -> String {
    let state = authority.0.lock().unwrap();
    let mut query = state.db.prepare(
        "SELECT generation FROM proto_patch_watermarks WHERE hub=?1 AND target=?2 UNION ALL SELECT generation FROM proto_patch_staging WHERE hub=?1 AND target=?2"
    ).unwrap();
    query
        .query_map(params![pins.hub.to_string(), target], |r| {
            r.get::<_, String>(0)
        })
        .unwrap()
        .map(|r| r.unwrap().parse::<u64>().unwrap())
        .max()
        .unwrap()
        .to_string()
}

#[test]
fn generation_lifetime_survives_device_delegation_replacement_and_original_sql_reopen() {
    let root = std::env::temp_dir().join(format!(
        "patch-lifetime-{}",
        iroh::SecretKey::generate().public()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("authority.sqlite");
    let f = Fixture::new(&path);
    let (original, patch) = f.operation(171, 41);
    let original_pins = f.pins();
    f.store
        .admit(&original, &patch, &original_pins, || Some(10), || Ok(()))
        .unwrap();
    let applied = f
        .store
        .complete_preinstall(
            &original,
            &original_pins,
            || Some(10),
            || Ok(true),
            |_| Ok(()),
        )
        .unwrap();
    assert_eq!(applied["state"], "applied");
    let original_bytes: (String, Vec<u8>, String, String, String, String) = f.authority.0.lock().unwrap().db.query_row(
        "SELECT request,patch,grant_generation,delegation_generation,device,receipt FROM proto_patch_operations WHERE operation_id=?1",
        [original.request()["correlation_id"].as_str().unwrap()],
        |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?))).unwrap();
    f.authority
        .revoke_delegation(original_pins.hub, &f.coglet)
        .unwrap();
    assert!(
        f.store
            .precheck(&original, &original_pins, || Some(10))
            .is_err()
    );
    let mut pins = f.pins();
    pins.device = iroh::SecretKey::from_bytes(&[8; 32]).public();
    pins.delegation_generation += 1;
    let signed = renewed(&f, &pins);
    f.authority
        .replace_delegation(pins.hub, pins.device, &f.coglet, &signed, || Some(10))
        .unwrap();
    // A changed local device binding is supported; it does not reset code CAS.
    assert_eq!(watermark_at(&f.authority, &pins, &f.coglet), "41");
    assert!(
        f.store
            .admit(
                &original,
                &patch,
                &pins,
                || Some(10),
                || panic!("old ID fence")
            )
            .is_err()
    );
    let hub = f.hub.clone();
    let target = f.coglet.clone();
    drop(f);
    let authority = Authority::open(&path).unwrap();
    let store = PatchStore::new(authority.clone()).unwrap();
    let f = Fixture {
        authority,
        store,
        hub,
        device: pins.device,
        coglet: target,
    };
    assert_eq!(watermark_at(&f.authority, &pins, &f.coglet), "41");
    for (id, generation) in [(172, 40), (173, 41)] {
        let (op, patch) = f.operation(id, generation);
        f.store
            .admit(&op, &patch, &pins, || Some(10), || Ok(()))
            .unwrap();
        let result = f
            .store
            .complete_preinstall(
                &op,
                &pins,
                || Some(10),
                || Ok(true),
                |_| panic!("stale generation reached verifier"),
            )
            .unwrap();
        assert_eq!(result["state"], "failed");
        assert_eq!(result["error"]["code"], "conflict");
        assert_eq!(result["error"]["message"], "generation");
        assert_eq!(watermark_at(&f.authority, &pins, &f.coglet), "41");
    }
    let (fresh, patch) = f.operation(174, 42);
    f.store
        .admit(&fresh, &patch, &pins, || Some(10), || Ok(()))
        .unwrap();
    assert_eq!(
        f.store
            .complete_preinstall(&fresh, &pins, || Some(10), || Ok(true), |_| Ok(()))
            .unwrap()["state"],
        "applied"
    );
    let saved: (String, Vec<u8>, String, String, String, String) = f.authority.0.lock().unwrap().db.query_row(
        "SELECT request,patch,grant_generation,delegation_generation,device,receipt FROM proto_patch_operations WHERE operation_id=?1",
        [original.request()["correlation_id"].as_str().unwrap()],
        |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?))).unwrap();
    assert_eq!(saved, original_bytes);
    assert_eq!(watermark_at(&f.authority, &pins, &f.coglet), "42");
    drop(f);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn generation_lifetime_uint64_exhaustion_fails_closed_after_authority_renewal_and_reopen() {
    let root = std::env::temp_dir().join(format!(
        "patch-exhaustion-{}",
        iroh::SecretKey::generate().public()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("authority.sqlite");
    let f = Fixture::new(&path);
    let (original, patch) = f.operation(181, u64::MAX);
    let mut pins = f.pins();
    f.store
        .admit(&original, &patch, &pins, || Some(10), || Ok(()))
        .unwrap();
    let result = f
        .store
        .complete_preinstall(&original, &pins, || Some(10), || Ok(true), |_| Ok(()))
        .unwrap();
    assert_eq!(result["state"], "applied");
    pins.delegation_generation += 1;
    f.authority
        .replace_delegation(
            pins.hub,
            pins.device,
            &f.coglet,
            &renewed(&f, &pins),
            || Some(10),
        )
        .unwrap();
    let hub = f.hub.clone();
    let coglet = f.coglet.clone();
    drop(f);
    let authority = Authority::open(&path).unwrap();
    let store = PatchStore::new(authority.clone()).unwrap();
    let f = Fixture {
        authority,
        store,
        hub,
        device: pins.device,
        coglet,
    };
    for (id, generation) in [(182, 1), (183, u64::MAX)] {
        let (op, patch) = f.operation(id, generation);
        f.store
            .admit(&op, &patch, &pins, || Some(10), || Ok(()))
            .unwrap();
        let refused = f
            .store
            .complete_preinstall(
                &op,
                &pins,
                || Some(10),
                || Ok(true),
                |_| panic!("exhausted generation verified"),
            )
            .unwrap();
        assert_eq!(refused["state"], "failed");
        assert_eq!(refused["error"]["code"], "conflict");
        assert_eq!(
            watermark_at(&f.authority, &pins, &f.coglet),
            u64::MAX.to_string()
        );
    }
    assert_eq!(
        f.store
            .staged(&pins.hub, &f.coglet)
            .unwrap()
            .unwrap()
            .generation(),
        u64::MAX
    );
    drop(f);
    std::fs::remove_dir_all(root).unwrap();
}
