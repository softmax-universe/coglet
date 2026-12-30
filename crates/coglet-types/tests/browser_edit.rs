use coglet_types::{BrowserBrowserEdit, BrowserEdit};
use serde_json::{Value, json};

fn wire(value: &Value) -> Vec<u8> {
    fn profile(value: &Value) -> ciborium::Value {
        match value {
            Value::String(s) => ciborium::Value::Text(s.clone()),
            Value::Number(n) => ciborium::Value::Integer(n.as_u64().unwrap().into()),
            Value::Object(map) => ciborium::Value::Map(
                map.iter()
                    .map(|(k, v)| (ciborium::Value::Text(k.clone()), profile(v)))
                    .collect(),
            ),
            other => panic!("unsupported test value: {other}"),
        }
    }
    coglet_types::encode_profile(&profile(value)).unwrap()
}

#[test]
fn label_targeted_undo_selects_its_variant_in_both_enums() {
    let value = json!({"kind": "undo", "label": "Grey"});
    let raw = wire(&value);
    for edit in [
        serde_json::from_value::<BrowserEdit>(value.clone()).unwrap(),
        coglet_types::decode_typed::<BrowserEdit>("browser-edit", &raw).unwrap(),
    ] {
        let BrowserEdit::Variant11(target) = edit else {
            panic!("label-targeted undo decoded as another edit: {edit:?}");
        };
        assert_eq!(target.kind, "undo");
        assert_eq!(target.label, "Grey");
        assert_eq!(serde_json::to_value(&target).unwrap(), value);
    }
    for edit in [
        serde_json::from_value::<BrowserBrowserEdit>(value.clone()).unwrap(),
        coglet_types::decode_typed::<BrowserBrowserEdit>("browser-edit", &raw).unwrap(),
    ] {
        let BrowserBrowserEdit::Variant11(target) = edit else {
            panic!("label-targeted undo decoded as another edit: {edit:?}");
        };
        assert_eq!(target.kind, "undo");
        assert_eq!(target.label, "Grey");
        assert_eq!(serde_json::to_value(&target).unwrap(), value);
    }
}

#[test]
fn removal_legacy_undo_and_id_undo_remain_distinct() {
    for (value, expected) in [
        (json!({"kind": "remove", "label": "Grey"}), 7),
        (json!({"kind": "undo"}), 9),
        (json!({"kind": "undo", "steps": 2}), 9),
        (
            json!({"kind": "undo", "change_id": "0123456789abcdef0123456789abcdef"}),
            10,
        ),
    ] {
        let raw = wire(&value);
        let edit: BrowserEdit = coglet_types::decode_typed("browser-edit", &raw)
            .unwrap_or_else(|err| panic!("{value}: {err}"));
        let branch = match edit {
            BrowserEdit::Variant7(_) => 7,
            BrowserEdit::Variant9(_) => 9,
            BrowserEdit::Variant10(_) => 10,
            other => panic!("unexpected edit: {other:?}"),
        };
        assert_eq!(branch, expected);
        let edit: BrowserBrowserEdit = coglet_types::decode_typed("browser-edit", &raw).unwrap();
        let branch = match edit {
            BrowserBrowserEdit::Variant7(_) => 7,
            BrowserBrowserEdit::Variant9(_) => 9,
            BrowserBrowserEdit::Variant10(_) => 10,
            other => panic!("unexpected edit: {other:?}"),
        };
        assert_eq!(branch, expected);
    }
}

#[test]
fn literal_kind_cannot_be_spoofed_by_shape() {
    let wrong = json!({"kind": "unknown", "label": "Grey"});
    assert!(serde_json::from_value::<BrowserEdit>(wrong.clone()).is_err());
    assert!(serde_json::from_value::<BrowserBrowserEdit>(wrong).is_err());
    let undo = json!({"kind": "undo", "label": "Grey"});
    assert!(serde_json::from_value::<coglet_types::BrowserEdit7>(undo.clone()).is_err());
    assert!(serde_json::from_value::<coglet_types::BrowserBrowserEdit7>(undo).is_err());
}
