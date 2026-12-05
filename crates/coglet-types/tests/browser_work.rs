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
