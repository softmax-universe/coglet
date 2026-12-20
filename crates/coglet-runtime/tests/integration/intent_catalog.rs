//! Production Rust loader/IR parity for the finite intent catalog.
//! These are contract tests, not real executor/peering qualification.
use coglet_runtime::TrustedExtensionCatalog;
use serde_json::Value;

const RAW: &[u8] = include_bytes!("../../../../spec/catalogs/intent.catalog.v1.json");
const PIN: &str = include_str!("../../../../spec/catalogs/intent.catalog.v1.sha256");

#[test]
fn intent_catalog_fixtures_validate_with_production_rust_ir() {
    // The shared fixture inventory describes the new catalog. Historical pinned
    // sessions stay on v1 and are checked separately below, never upgraded.
    let raw = include_bytes!("../../../../spec/catalogs/intent.catalog.v2.json");
    let pin = include_str!("../../../../spec/catalogs/intent.catalog.v2.sha256");
    TrustedExtensionCatalog::from_pinned_bytes(raw, pin.trim()).unwrap();
    let catalog: Value = serde_json::from_slice(raw).unwrap();
    let rules = serde_json::to_string(&catalog["rules"]).unwrap();
    let cases: Value =
        serde_json::from_str(include_str!("../../../../spec/fixtures/intent/cases.json")).unwrap();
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
    assert_eq!(counts, [187, 48]);
    assert_eq!(
        outside_catalog, 4,
        "schema-only public-root fixtures must be accounted separately"
    );
}

#[test]
fn historical_intent_catalog_still_accepts_legacy_and_refuses_browser_do() {
    TrustedExtensionCatalog::from_pinned_bytes(RAW, PIN.trim()).unwrap();
    let catalog: Value = serde_json::from_slice(RAW).unwrap();
    let rules = serde_json::to_string(&catalog["rules"]).unwrap();
    let cases: Value =
        serde_json::from_str(include_str!("../../../../spec/fixtures/intent/cases.json")).unwrap();
    let mut browser_requests = 0;
    let mut legacy_requests = 0;
    for case in cases
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["type"] == "intent-request" && c["valid"] == true)
    {
        let value = serde_json::from_value(case["value"].clone()).unwrap();
        let accepted = coglet_types::validate_with_schema(&rules, "intent-request", &value).is_ok();
        if case["value"]["kind"] == "do" {
            browser_requests += 1;
            assert!(!accepted, "v1 must refuse do: {}", case["name"]);
        } else {
            legacy_requests += 1;
            assert!(accepted, "v1 legacy interpretation: {}", case["name"]);
        }
    }
    assert!(browser_requests > 0);
    assert!(legacy_requests > 0);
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
