//! Production Rust loader/IR parity for the finite intent catalog.
//! These are contract tests, not real executor/peering qualification.
use coglet_runtime::TrustedExtensionCatalog;
use serde_json::Value;

const RAW: &[u8] = include_bytes!("../../../spec/catalogs/intent.catalog.v1.json");
const PIN: &str = include_str!("../../../spec/catalogs/intent.catalog.v1.sha256");

#[test]
fn intent_catalog_fixtures_validate_with_production_rust_ir() {
    TrustedExtensionCatalog::from_pinned_bytes(RAW, PIN.trim()).unwrap();
    let catalog: Value = serde_json::from_slice(RAW).unwrap();
    let rules = serde_json::to_string(&catalog["rules"]).unwrap();
    let cases: Value =
        serde_json::from_str(include_str!("../../../spec/fixtures/intent/cases.json")).unwrap();
    let mut counts = [0; 2];
    let mut outside_catalog = 0;
    for case in cases.as_array().unwrap() {
        let rule = case["type"].as_str().unwrap();
        if catalog["rules"].get(rule).is_none() {
            outside_catalog += 1;
            continue;
        }
        let value = serde_json::from_value(case["value"].clone()).unwrap();
        let accepted = coglet_types::validate_with_schema(&rules, rule, &value).is_ok();
        assert_eq!(
            accepted,
            case["valid"].as_bool().unwrap(),
            "{}",
            case["name"]
        );
        counts[usize::from(accepted)] += 1;
    }
    assert_eq!(counts, [147, 44]);
    assert_eq!(
        outside_catalog, 4,
        "schema-only public-root fixtures must be accounted separately"
    );
}

#[test]
fn intent_catalog_fixed_width_id_intersections_refuse_prefix_suffix_and_unicode() {
    let catalog: Value = serde_json::from_slice(RAW).unwrap();
    let rules = serde_json::to_string(&catalog["rules"]).unwrap();
    for (rule, prefix, width) in [
        ("intent-id", "", 32),
        ("intent-owner", "coglet:", 64),
        ("intent-executor", "coglet:", 64),
    ] {
        let valid = format!("{prefix}{}", "a".repeat(width));
        let validate = |s: &str| {
            coglet_types::validate_with_schema(
                &rules,
                rule,
                &serde_json::from_value(serde_json::json!(s)).unwrap(),
            )
            .is_ok()
        };
        assert!(validate(&valid));
        for bad in [
            format!("{valid}\n"),
            format!("{valid}\r"),
            format!(" {valid}"),
            format!("{valid}x"),
            format!("{valid}é"),
            valid.replacen('a', "é", 1),
            valid[..valid.len() - 1].to_owned(),
        ] {
            assert!(!validate(&bad), "{rule}: {bad:?}");
        }
    }
}
