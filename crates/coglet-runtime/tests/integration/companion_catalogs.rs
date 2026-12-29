//! ADR-0049 companion catalogs: every reviewed artifact loads through the exact
//! supervisor pin path, and its embedded closed IR fails closed on floats, raw
//! byte strings, unknown fields and out-of-range milli coordinates. This does NOT
//! qualify any native adapter (ScreenCaptureKit, overlay, browser, MCP, GUI).
use coglet_runtime::{TrustedExtensionCatalog, digest};
use coglet_types::{Value, validate_with_schema};
use std::path::PathBuf;

const FAMILIES: [(&str, usize); 6] = [
    ("interaction_session", 2),
    ("screen", 5),
    ("overlay", 13),
    ("browser", 18), // ADR-0049: browser.eval is not a permitted operation.
    ("mcp", 5),
    ("macos", 5),
];

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../spec/catalogs")
}

fn artifact(family: &str) -> (Vec<u8>, String) {
    let raw = std::fs::read(dir().join(format!("{family}.catalog.v1.json"))).unwrap();
    let pin = std::fs::read_to_string(dir().join(format!("{family}.catalog.v1.sha256"))).unwrap();
    (raw, pin.trim().to_owned())
}

#[test]
fn every_companion_catalog_loads_with_its_reviewed_pin() {
    for (family, operations) in FAMILIES {
        let (raw, pin) = artifact(family);
        assert_eq!(digest(&raw), pin, "{family}: pin is for exact bytes");
        TrustedExtensionCatalog::from_pinned_bytes(&raw, &pin)
            .unwrap_or_else(|e| panic!("{family}: {e}"));
        let json: serde_json::Value = serde_json::from_slice(&raw).unwrap();
        // Named for the session it serves; its operations are `interaction.*`.
        let namespace = match family {
            "interaction_session" => "interaction",
            other => other,
        };
        assert_eq!(json["namespace"], namespace);
        assert_eq!(json["operations"].as_object().unwrap().len(), operations);
        if family == "browser" {
            assert!(json["operations"].get("browser.eval").is_none());
        }
        // A different pin or a single changed byte never enables the catalog.
        let wrong = digest(b"not the catalog");
        assert!(TrustedExtensionCatalog::from_pinned_bytes(&raw, &wrong).is_err());
        let mut changed = raw.clone();
        changed.push(b'\n');
        assert!(TrustedExtensionCatalog::from_pinned_bytes(&changed, &pin).is_err());
    }
}

fn rules(family: &str) -> String {
    let json: serde_json::Value = serde_json::from_slice(&artifact(family).0).unwrap();
    json["rules"].to_string()
}

fn text(s: &str) -> Value {
    Value::Text(s.into())
}

fn map(fields: Vec<(&str, Value)>) -> Value {
    Value::Map(fields.into_iter().map(|(k, v)| (text(k), v)).collect())
}

fn point(x: Value) -> Value {
    map(vec![
        ("id", text("o1")),
        ("display_id", Value::Integer(1.into())),
        ("x_milli", x),
        ("y_milli", Value::Integer(10000.into())),
        ("duration_ms", Value::Integer(500.into())),
    ])
}

#[test]
fn embedded_ir_fails_closed_on_floats_bytes_unknown_fields_and_milli_range() {
    let ir = rules("overlay");
    let ok = |v: &Value| validate_with_schema(&ir, "overlay-point", v);
    ok(&point(Value::Integer(0.into()))).unwrap();
    ok(&point(Value::Integer(10000.into()))).unwrap();
    assert!(ok(&point(Value::Integer(10001.into()))).is_err());
    assert!(ok(&point(Value::Integer((-1).into()))).is_err());
    assert!(ok(&point(Value::Float(0.5))).is_err());
    assert!(ok(&point(Value::Float(5000.0))).is_err());
    assert!(ok(&point(Value::Bytes(vec![0x89, b'P', b'N', b'G']))).is_err());
    let Value::Map(mut fields) = point(Value::Integer(1.into())) else {
        unreachable!()
    };
    fields.push((text("unknown_field"), text("no")));
    assert!(ok(&Value::Map(fields)).is_err());

    // No raw pixels on the control wire: a byte-string frame is refused.
    let ir = rules("screen");
    let frame = |sha: Value| {
        map(vec![
            ("frame_id", text(&"0".repeat(32))),
            ("sha256", sha),
            ("trigger", text("ptt")),
            (
                "bounds",
                map(vec![
                    ("display_id", Value::Integer(1.into())),
                    ("x", Value::Integer(0.into())),
                    ("y", Value::Integer(0.into())),
                    ("width", Value::Integer(1.into())),
                    ("height", Value::Integer(1.into())),
                    ("scale_milli", Value::Integer(2000.into())),
                ]),
            ),
            ("app_bundle_id", text("com.apple.Preview")),
            ("expires_ms", Value::Integer(300000.into())),
        ])
    };
    validate_with_schema(&ir, "screen-frame-ready", &frame(text(&"0".repeat(64)))).unwrap();
    assert!(
        validate_with_schema(&ir, "screen-frame-ready", &frame(Value::Bytes(vec![0; 32]))).is_err()
    );

    let ir = rules("macos");
    let step = |x: Value| {
        map(vec![
            ("target_bundle_id", text("com.apple.TextEdit")),
            ("description", text("Click Save")),
            ("kind", text("click")),
            ("display_id", Value::Integer(1.into())),
            ("x_milli", x),
            ("y_milli", Value::Integer(0.into())),
        ])
    };
    validate_with_schema(&ir, "macos-step-args", &step(Value::Integer(10000.into()))).unwrap();
    assert!(
        validate_with_schema(&ir, "macos-step-args", &step(Value::Integer(10001.into()))).is_err()
    );
    assert!(validate_with_schema(&ir, "macos-step-args", &step(Value::Float(0.25))).is_err());
}

#[test]
fn compose_combines_distinct_namespaces_and_rejects_collisions() {
    let (screen_raw, screen_pin) = artifact("screen");
    let (overlay_raw, overlay_pin) = artifact("overlay");
    let screen = TrustedExtensionCatalog::from_pinned_bytes(&screen_raw, &screen_pin).unwrap();
    let overlay = TrustedExtensionCatalog::from_pinned_bytes(&overlay_raw, &overlay_pin).unwrap();
    let single = TrustedExtensionCatalog::compose(vec![screen.clone()]).unwrap();
    let composed = TrustedExtensionCatalog::compose(vec![overlay.clone(), screen.clone()]).unwrap();
    assert!(composed.contract_profile() == coglet_runtime::ContractProfile::Surface01);
    assert!(TrustedExtensionCatalog::compose(vec![]).is_err());
    assert!(TrustedExtensionCatalog::compose(vec![screen.clone(), screen]).is_err());
    let overlay_v2 = TrustedExtensionCatalog::from_pinned_bytes_with_profile(
        &overlay_raw,
        &overlay_pin,
        coglet_runtime::ContractProfile::Surface02,
    )
    .unwrap();
    assert!(TrustedExtensionCatalog::compose(vec![single, overlay_v2]).is_err());
}
