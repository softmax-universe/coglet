use super::*;
use crate::ContractProfile;
use serde_json::json;

#[test]
fn installed_profile_manifest_multicomponent_preserves_authority() {
    let mut manifest = json!({"version":"1.0","id":format!("coglet:{}","11".repeat(32)),
        "subscriptions":["softmax.app.focus_changed"],"required_capabilities":["softmax.app.read"],
        "exclusive_outputs":["softmax.app.owner"],"budgets":{"compute":1000,"compute_mode":"host_calls",
        "memory_pages":2,"wall_time_us":1000,"max_events":16,"host_bytes":65536}});
    let catalog = json!([{"events":["softmax.app.focus_changed"],"reads":["softmax.app.read"],"actions":[],"exclusive":["softmax.app.owner"]}]);
    let grant = json!({"coglet":manifest["id"],"operations":["softmax.app.focus_changed","softmax.app.read"],"resources":["softmax.app.owner"]});
    let admit = |m: &Value, c: &Value, g: &Value| {
        admit_manifest_with_profile(m, c, g, ContractProfile::Surface02)
    };
    admit(&manifest, &catalog, &grant).unwrap();
    assert!(admit_manifest(&manifest, &catalog, &grant).is_err());
    let mut bad = grant.clone();
    bad["operations"] = json!([]);
    assert_eq!(
        admit(&manifest, &catalog, &bad).unwrap_err(),
        "missing operation grant"
    );
    bad = grant.clone();
    bad["resources"] = json!([]);
    assert_eq!(
        admit(&manifest, &catalog, &bad).unwrap_err(),
        "missing resource lease"
    );
    bad = grant.clone();
    bad["coglet"] = json!(format!("coglet:{}", "22".repeat(32)));
    assert_eq!(
        admit(&manifest, &catalog, &bad).unwrap_err(),
        "missing operation grant"
    );
    for field in ["events", "reads", "exclusive"] {
        let mut unknown = catalog.clone();
        unknown[0][field] = json!([]);
        assert!(
            admit(&manifest, &unknown, &grant)
                .unwrap_err()
                .starts_with("unknown")
        );
    }
    let mut outside = manifest.clone();
    outside["required_capabilities"] = json!(["memory.item.read"]);
    assert!(admit(&outside, &catalog, &grant).is_err());
    let mut invalid = catalog.clone();
    invalid[0]["reads"] = json!(["memory..read"]);
    assert!(admit(&manifest, &invalid, &grant).is_err());
    manifest["version"] = json!("1.1");
    manifest["database"] = json!({"schema_min":1,"schema_max":1,"catalog_hash":"33".repeat(32)});
    assert!(
        admit(&manifest, &catalog, &grant)
            .unwrap_err()
            .contains("authenticated Database/Catalog")
    );
}
#[test]
fn authenticated_database_permissions_keep_operation_resource_and_owner_checks() {
    let manifest = json!({"version":"1.1","id":format!("coglet:{}","11".repeat(32)),
        "subscriptions":["mail.snapshot"],"required_capabilities":["db.read","db.write"],
        "exclusive_outputs":["speaker.output"],"database":{"schema_min":1,"schema_max":1,"catalog_hash":"33".repeat(32)},
        "budgets":{"compute":1000,"compute_mode":"host_calls","memory_pages":2,
            "wall_time_us":1000,"max_events":16,"host_bytes":65536}});
    let catalog = json!([{"events":["mail.snapshot"],"reads":[],"actions":[],"exclusive":["speaker.output"]}]);
    let grant = json!({"coglet":manifest["id"],"operations":["mail.snapshot","db.read","db.write"],"resources":["speaker.output"]});
    let admit =
        |g: &Value| admit_manifest_permissions(&manifest, &catalog, g, ContractProfile::Surface01);
    ContractProfile::Surface01
        .validate_manifest(&manifest)
        .unwrap();
    admit(&grant).unwrap();
    for field in ["operations", "resources", "coglet"] {
        let mut bad = grant.clone();
        bad[field] = if field == "coglet" {
            json!(format!("coglet:{}", "22".repeat(32)))
        } else {
            json!([])
        };
        assert!(
            matches!(
                admit(&bad),
                Err(ManifestAdmissionError::PermissionDenied(_))
            ),
            "{field}"
        );
    }
    // Neither the common permissions helper nor a DB grant widens stock admission.
    assert!(
        admit_manifest(&manifest, &catalog, &grant)
            .unwrap_err()
            .contains("authenticated Database/Catalog")
    );
}
