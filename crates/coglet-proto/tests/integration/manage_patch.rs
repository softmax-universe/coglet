//! ADR-0031/0035 patch primitive tests. These are not receiver/ABI qualification.
use coglet_proto::{
    manage_patch::{Patch, PatchError, code_tree_hash},
    wire,
};
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn fixture() -> Value {
    serde_json::from_str(include_str!("../../../../spec/fixtures/hub/patch.json")).unwrap()
}
fn files(value: &Value) -> BTreeMap<String, String> {
    serde_json::from_value(value.clone()).unwrap()
}
fn signed(mut patch: Value, target: &str) -> Patch {
    let key = SigningKey::from_bytes(&[2; 32]);
    patch["signature"] = json!("00".repeat(64));
    let unsigned = Patch::from_value(patch.clone()).unwrap();
    patch["signature"] = json!(hex::encode(
        key.sign(
            &unsigned
                .preimage(&hex::encode(key.verifying_key().as_bytes()), target)
                .unwrap()
        )
        .to_bytes()
    ));
    Patch::from_value(patch).unwrap()
}

#[test]
fn frozen_patch_signature_and_git_tree_vector() {
    let v = fixture();
    let patch = Patch::decode(&wire::encode(&v["patch"]).unwrap()).unwrap();
    assert_eq!(
        hex::encode(
            patch
                .preimage(v["hub"].as_str().unwrap(), v["coglet"].as_str().unwrap())
                .unwrap()
        ),
        v["preimage_hex"]
    );
    patch
        .verify(v["hub"].as_str().unwrap(), v["coglet"].as_str().unwrap())
        .unwrap();
    assert_eq!(
        code_tree_hash(&files(&v["files"])).unwrap(),
        v["patch"]["revision"]
    );
    let candidate = patch
        .prepare(
            v["hub"].as_str().unwrap(),
            v["coglet"].as_str().unwrap(),
            &BTreeMap::new(),
            None,
            0,
            |_| Ok(()),
        )
        .unwrap();
    assert_eq!(candidate.files(), &files(&v["files"]));
    assert_eq!(candidate.generation(), 1);
    assert_eq!(candidate.revision(), v["patch"]["revision"]);
}

#[test]
fn frozen_patch_conflict_replay_paths_and_executable_gate() {
    let v = fixture();
    let cases: Vec<Value> = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/hub/patch-rejections.json"
    ))
    .unwrap();
    let base = files(&v["files"]);
    let hash = code_tree_hash(&base).unwrap();
    for case in cases {
        let patch = Patch::from_value(case["patch"].clone()).unwrap();
        let result = patch.prepare(
            v["hub"].as_str().unwrap(),
            v["coglet"].as_str().unwrap(),
            &base,
            Some(&hash),
            1,
            |candidate| {
                if candidate.contains_key("bin/step.wasm") {
                    Ok(())
                } else {
                    Err(PatchError::Invalid("executable"))
                }
            },
        );
        let error = result.unwrap_err();
        assert_eq!(error.code(), case["code"], "{}", case["name"]);
        assert_eq!(error.reason(), case["reason"], "{}", case["name"]);
        assert_eq!(base, files(&v["files"]));
    }
}

#[test]
fn signature_pins_router_target_and_every_patch_field() {
    let v = fixture();
    let patch = Patch::from_value(v["patch"].clone()).unwrap();
    assert_eq!(
        patch
            .verify(&"00".repeat(32), v["coglet"].as_str().unwrap())
            .unwrap_err()
            .code(),
        "unauthenticated"
    );
    assert!(
        patch
            .verify(
                v["hub"].as_str().unwrap(),
                &format!("coglet:{}", "11".repeat(32))
            )
            .is_err()
    );
    for (field, value) in [
        ("revision", json!("00".repeat(32))),
        ("generation", json!(2)),
        ("base", json!("00".repeat(32))),
        ("files", json!([{"path":"other","bytes":"00"}])),
    ] {
        let mut mutated = v["patch"].clone();
        mutated[field] = value;
        assert!(
            Patch::from_value(mutated)
                .unwrap()
                .verify(v["hub"].as_str().unwrap(), v["coglet"].as_str().unwrap())
                .is_err(),
            "{field}"
        );
    }
}

#[test]
fn closed_shape_hex_and_canonical_cbor_are_required() {
    let v = fixture();
    for (field, value) in [
        ("signature", json!("AA".repeat(64))),
        ("base", Value::Null),
        ("generation", json!(-1)),
        ("extra", json!(true)),
        ("files", json!([{"path":"ok","bytes":null}])),
        ("files", json!([{"path":"ok","bytes":"AA"}])),
        ("files", json!([{"path":"ok","bytes":"0"}])),
        ("files", json!([{"path":"ok","extra":0}])),
    ] {
        let mut mutated = v["patch"].clone();
        mutated[field] = value;
        assert!(Patch::from_value(mutated).is_err(), "{field}");
    }
    assert!(Patch::from_value(json!([])).is_err());
    let mut encoded = wire::encode(&v["patch"]).unwrap();
    encoded.push(0);
    assert!(Patch::decode(&encoded).is_err());
    assert!(Patch::check_size(0).is_err());
    assert!(Patch::check_size(67_108_864).is_ok());
    assert_eq!(
        Patch::check_size(67_108_865).unwrap_err().code(),
        "resource_exhausted"
    );
}

#[test]
fn candidate_rejects_unsafe_paths_sorting_collisions_and_missing_gate() {
    let v = fixture();
    let target = v["coglet"].as_str().unwrap();
    for path in [
        "/data/x", "../x", "a//b", "a/./b", "a/.GiT/b", "a\\b", "é", "a/", "",
    ] {
        let mut value = v["patch"].clone();
        value["files"] = json!([{"path":path,"bytes":"00"}]);
        let patch = signed(value, target);
        assert_eq!(
            patch
                .prepare(
                    v["hub"].as_str().unwrap(),
                    target,
                    &BTreeMap::new(),
                    None,
                    0,
                    |_| panic!("unsafe path reached gate")
                )
                .unwrap_err(),
            PatchError::Invalid("path")
        );
    }
    for changes in [
        json!([{"path":"b"},{"path":"a"}]),
        json!([{"path":"a"},{"path":"a"}]),
    ] {
        let mut value = v["patch"].clone();
        value["files"] = changes;
        assert_eq!(
            signed(value, target)
                .prepare(
                    v["hub"].as_str().unwrap(),
                    target,
                    &BTreeMap::new(),
                    None,
                    0,
                    |_| panic!()
                )
                .unwrap_err(),
            PatchError::Invalid("path")
        );
    }
    let mut collision = v["patch"].clone();
    collision["files"] = json!([{"path":"a","bytes":"00"},{"path":"a/b","bytes":"01"}]);
    assert_eq!(
        signed(collision, target)
            .prepare(
                v["hub"].as_str().unwrap(),
                target,
                &BTreeMap::new(),
                None,
                0,
                |_| panic!()
            )
            .unwrap_err(),
        PatchError::Invalid("file_directory_collision")
    );
    let patch = Patch::from_value(v["patch"].clone()).unwrap();
    assert_eq!(
        patch
            .prepare(
                v["hub"].as_str().unwrap(),
                target,
                &BTreeMap::new(),
                None,
                0,
                |_| Err(PatchError::Invalid("provenance"))
            )
            .unwrap_err(),
        PatchError::Invalid("provenance")
    );
}

#[test]
fn installed_base_and_watermark_are_independent_from_candidate_generation() {
    let v = fixture();
    let base = files(&v["files"]);
    let hash = code_tree_hash(&base).unwrap();
    let mut value = v["patch"].clone();
    value["base"] = json!(hash);
    value["generation"] = json!(u64::MAX);
    let patch = signed(value, v["coglet"].as_str().unwrap());
    assert!(
        patch
            .prepare(
                v["hub"].as_str().unwrap(),
                v["coglet"].as_str().unwrap(),
                &base,
                Some(&hash),
                u64::MAX - 1,
                |_| Ok(())
            )
            .is_ok()
    );
    assert_eq!(
        patch
            .prepare(
                v["hub"].as_str().unwrap(),
                v["coglet"].as_str().unwrap(),
                &base,
                Some(&hash),
                u64::MAX,
                |_| panic!()
            )
            .unwrap_err(),
        PatchError::Conflict("generation")
    );
    assert_eq!(
        patch
            .prepare(
                v["hub"].as_str().unwrap(),
                v["coglet"].as_str().unwrap(),
                &base,
                None,
                0,
                |_| panic!()
            )
            .unwrap_err(),
        PatchError::Conflict("stale_base")
    );
}
