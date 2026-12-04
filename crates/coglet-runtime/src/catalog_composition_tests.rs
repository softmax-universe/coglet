//! Same-namespace units retain separate schema IR and exact WAL identities.
use super::*;
use serde_json::json;

fn artifact(family: &str) -> Value {
    let input = format!("https://product.invalid/{family}#input");
    let output = format!("https://product.invalid/{family}#output");
    let entry = format!("product.{family}");
    let resource = format!("product.{family}_resource");
    let operation = format!("product.{family}_read");
    json!({
        "version":1, "namespace":"product",
        "rules":{
            "input":{"op":"record","fields":[]},
            // Identical local rule names deliberately mean different things.
            "output":{"op":"literal","value":family}
        },
        "schemas":{input:"input", output.clone():"output"},
        "entries":{entry.clone():[resource.clone()]},
        "operations":{operation:{"entry":entry,"direction":"read",
            "input":format!("https://product.invalid/{family}#input"),
            "output":output,"resources":[resource],"single_owner":true}}
    })
}
fn load(v: &Value) -> TrustedExtensionCatalog {
    let raw = serde_json::to_vec(v).unwrap();
    TrustedExtensionCatalog::from_pinned_bytes(&raw, &digest(&raw)).unwrap()
}

#[test]
fn same_namespace_units_preserve_local_rules_and_canonical_pin() {
    let a = load(&artifact("camera"));
    let b = load(&artifact("airplay"));
    let both = TrustedExtensionCatalog::compose(vec![a.clone(), b.clone()]).unwrap();
    let reverse = TrustedExtensionCatalog::compose(vec![b.clone(), a.clone()]).unwrap();
    assert_eq!(both.pin(), reverse.pin());
    assert_eq!(
        TrustedExtensionCatalog::compose(vec![a.clone()])
            .unwrap()
            .pin(),
        a.pin()
    );
    assert_eq!(
        TrustedExtensionCatalog::compose(vec![both.clone()])
            .unwrap()
            .pin(),
        both.pin()
    );
    for (name, value) in [
        ("product.camera_read", "camera"),
        ("product.airplay_read", "airplay"),
    ] {
        both.check(name, "read", false, &json!({})).unwrap();
        both.check(name, "read", true, &json!(value)).unwrap();
        assert!(both.check(name, "read", true, &json!("sibling")).is_err());
        assert!(both.check(name, "action", false, &json!({})).is_err());
        assert_eq!(both.resources(name).len(), 1);
    }
    assert!(both.binding("product.unknown", "read").is_err());
    assert!(TrustedExtensionCatalog::compose(vec![a.clone(), both]).is_err());
    assert!(TrustedExtensionCatalog::compose(vec![a, b.clone(), b]).is_err());
}

#[test]
fn same_namespace_rejects_every_global_collision_even_if_identical() {
    let a = artifact("camera");
    let b = artifact("airplay");
    for kind in ["entries", "operations", "schemas"] {
        let mut collision = b.clone();
        for (k, v) in a[kind].as_object().unwrap() {
            collision[kind][k] = v.clone();
        }
        if kind == "operations" {
            collision["operations"] =
                json!({"product.camera_read": b["operations"]["product.airplay_read"]});
        }
        assert!(
            TrustedExtensionCatalog::compose(vec![load(&a), load(&collision)]).is_err(),
            "{kind}"
        );
    }
    // An entry name is distinct, but declaring another unit's exclusive resource
    // is still a collision. It cannot create a second resource owner.
    let mut collision = b;
    collision["entries"]["product.airplay"] = json!(["product.camera_resource"]);
    collision["operations"]["product.airplay_read"]["resources"] =
        json!(["product.camera_resource"]);
    assert!(TrustedExtensionCatalog::compose(vec![load(&a), load(&collision)]).is_err());
}

#[test]
fn different_namespace_composite_keeps_historical_pin_ordering() {
    let a = load(&artifact("camera"));
    let mut bv = artifact("airplay").to_string();
    bv = bv.replace("product", "another");
    let b = load(&serde_json::from_str(&bv).unwrap());
    let expected = digest(
        format!(
            "coglet-catalog-set-v1:{},{}",
            b.pin().unwrap(),
            a.pin().unwrap()
        )
        .as_bytes(),
    );
    assert_eq!(
        TrustedExtensionCatalog::compose(vec![a, b]).unwrap().pin(),
        Some(expected.as_str())
    );
}
