use coglet_types::browser_work::*;
use serde_json::{Value, json};
#[test]
fn frozen_browser_command_vectors() {
    let cases: Vec<Value> = serde_json::from_str(include_str!(
        "../../../spec/fixtures/intent/browser-command.fixture"
    ))
    .unwrap();
    assert_eq!(cases.len(), 52);
    for c in cases {
        let text = c["text"].as_str().unwrap();
        assert_eq!(
            command_url(text).is_some(),
            c["valid"].as_bool().unwrap(),
            "{text:?}"
        );
    }
}
#[test]
fn binding_is_closed_complete_and_pin_exact_not_authority() {
    // Test-only principal strings, NOT enrolled executors or execution evidence.
    let b = json!({"role":ROLE,"browser_executor":format!("coglet:{}","a".repeat(64)),
        "wasm_sha256":"b".repeat(64),"browser_adapter":format!("surface:{}","c".repeat(64)),
        "intent_catalog_sha256":INTENT_PIN,"browser_catalog_sha256":BROWSER_PIN,"generation":1});
    assert!(
        serde_json::from_value::<BrowserBinding>(b.clone())
            .unwrap()
            .valid()
    );
    for key in b.as_object().unwrap().keys() {
        let mut v = b.clone();
        v.as_object_mut().unwrap().remove(key);
        assert!(
            serde_json::from_value::<BrowserBinding>(v).is_err(),
            "missing {key}"
        );
    }
    for (key, val) in [
        ("role", json!("browser-work/v2")),
        ("generation", json!(0)),
        ("browser_executor", json!("*")),
        ("browser_adapter", json!("surface:*")),
        ("wasm_sha256", json!("")),
        (
            "intent_catalog_sha256",
            json!("7deaacd8a9e63758a25a1a4c8ff47ec994ea104b826d734bd4419e9c12bbe346"),
        ),
        ("browser_catalog_sha256", json!("0".repeat(64))),
    ] {
        let mut v = b.clone();
        v[key] = val;
        assert!(
            !serde_json::from_value::<BrowserBinding>(v).unwrap().valid(),
            "{key}"
        );
    }
    let sequence = json!([
        b["role"],
        b["browser_executor"],
        b["wasm_sha256"],
        b["browser_adapter"],
        b["intent_catalog_sha256"],
        b["browser_catalog_sha256"],
        b["generation"]
    ]);
    assert!(
        serde_json::from_value::<BrowserBinding>(sequence).is_err(),
        "binding must be an object, not a positional array"
    );
    let mut v = b;
    v["grant"] = json!("browser.*");
    assert!(serde_json::from_value::<BrowserBinding>(v).is_err());
    assert_eq!(REQUIRED_OPERATIONS.len(), 5);
    assert!(
        !REQUIRED_OPERATIONS
            .iter()
            .any(|(op, _)| op == &"browser.sensitive" || op == &"browser.commit")
    );
}
#[test]
fn immutable_artifact_pins_are_literal() {
    assert_eq!(
        include_str!("../../../spec/catalogs/intent.catalog.v2.sha256").trim(),
        INTENT_PIN
    );
    assert_eq!(
        include_str!("../../../apps/softmax-mac/Resources/Catalogs/browser.catalog.v1.sha256")
            .trim(),
        BROWSER_PIN
    );
}

fn frame() -> BrowserFrameRef {
    BrowserFrameRef::new(&"a".repeat(32), &"b".repeat(64)).unwrap()
}

#[test]
fn frame_handle_binds_id_and_sha256() {
    let reference = frame();
    assert_eq!(reference.frame_id(), "a".repeat(32));
    assert_eq!(reference.sha256(), "b".repeat(64));
    assert_eq!(
        BrowserFrameHandle::new(reference.clone(), 100).resolve(&reference, 99),
        Ok(reference.clone())
    );
    let value = serde_json::to_value(&reference).unwrap();
    assert_eq!(
        value,
        json!({"frame_id":"a".repeat(32), "sha256":"b".repeat(64)})
    );
    assert_eq!(
        serde_json::from_value::<BrowserFrameRef>(value).unwrap(),
        reference
    );
    for (id, sha) in [
        ("a".repeat(31), "b".repeat(64)),
        ("A".repeat(32), "b".repeat(64)),
        ("a".repeat(32), "b".repeat(63)),
        ("a".repeat(32), "B".repeat(64)),
    ] {
        assert!(BrowserFrameRef::new(&id, &sha).is_err());
        assert!(
            serde_json::from_value::<BrowserFrameRef>(json!({"frame_id":id,"sha256":sha})).is_err()
        );
    }
}

#[test]
fn expired_or_mismatched_handle_refuses_without_pixels() {
    let reference = frame();
    for now in [100, 101, u64::MAX] {
        assert_eq!(
            BrowserFrameHandle::new(reference.clone(), 100).resolve(&reference, now),
            Err(BrowserFrameError::Expired)
        );
    }
    assert_eq!(
        BrowserFrameHandle::new(reference.clone(), 0).resolve(&reference, 0),
        Err(BrowserFrameError::Expired)
    );
    for expected in [
        BrowserFrameRef::new(&"c".repeat(32), reference.sha256()).unwrap(),
        BrowserFrameRef::new(reference.frame_id(), &"d".repeat(64)).unwrap(),
    ] {
        assert_eq!(
            BrowserFrameHandle::new(reference.clone(), 100).resolve(&expected, 1),
            Err(BrowserFrameError::Mismatched)
        );
    }
    // Neither success nor failure owns a pixel buffer; retention is not part
    // of the handle API. Persisted metadata survives expiry without pixels.
    let record = BrowserEpisodeRecord::new(&"e".repeat(32), vec![reference.clone()]).unwrap();
    assert_eq!(record.frames(), &[reference]);
    assert_eq!(
        serde_json::to_value(record).unwrap()["frames"][0]
            .as_object()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn episode_record_cannot_embed_raw_frame_bytes() {
    let record = BrowserEpisodeRecord::new(&"e".repeat(32), vec![frame()]).unwrap();
    let value = serde_json::to_value(&record).unwrap();
    assert_eq!(
        serde_json::from_value::<BrowserEpisodeRecord>(value.clone()).unwrap(),
        record
    );
    let jpeg = json!([255, 216, 255, 224]);
    for key in ["pixels", "jpeg", "bytes", "data", "expires_at_ms"] {
        let mut bad = value.clone();
        bad[key] = jpeg.clone();
        assert!(serde_json::from_value::<BrowserEpisodeRecord>(bad).is_err());
        let mut bad = value.clone();
        bad["frames"][0][key] = jpeg.clone();
        assert!(serde_json::from_value::<BrowserEpisodeRecord>(bad).is_err());
    }
    for bad_frame in [
        jpeg.clone(),
        json!({"frame_id":jpeg,"sha256":"b".repeat(64)}),
        json!({"frame_id":"a".repeat(32),"sha256":[255,216]}),
        json!(["a".repeat(32), "b".repeat(64)]),
        json!({"frame_id":"a".repeat(32)}),
    ] {
        let mut bad = value.clone();
        bad["frames"][0] = bad_frame;
        assert!(serde_json::from_value::<BrowserEpisodeRecord>(bad).is_err());
    }
    assert!(
        serde_json::from_value::<BrowserEpisodeRecord>(json!([
            value["episode_id"],
            value["frames"]
        ]))
        .is_err()
    );
    assert!(BrowserEpisodeRecord::new(&"e".repeat(32), vec![frame(); 256]).is_ok());
    assert!(BrowserEpisodeRecord::new(&"e".repeat(32), vec![frame(); 257]).is_err());
    let mut bad = value;
    bad["frames"] = json!(vec![frame(); 257]);
    assert!(serde_json::from_value::<BrowserEpisodeRecord>(bad).is_err());
}
