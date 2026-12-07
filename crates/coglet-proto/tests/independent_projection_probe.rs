use coglet_proto::mcp_skill_patch::{encode_skill_segment, project_uri_paths};
use std::collections::BTreeMap;

#[test]
fn exhaustive_short_ascii_escape_injectivity() {
    let mut seen = BTreeMap::new();
    let mut values = vec![String::new()];
    for a in 0u8..=127 {
        values.push(String::from_utf8(vec![a]).unwrap());
        for b in 0u8..=127 {
            values.push(String::from_utf8(vec![a,b]).unwrap());
        }
    }
    for raw in values {
        let encoded = encode_skill_segment(&raw);
        assert!(seen.insert(encoded.clone(), raw.clone()).is_none(), "collision {raw:?} -> {encoded}");
        assert!(encoded.len() <= 128);
    }
}

#[test]
fn structured_uri_cross_product_is_unique_and_parent_free() {
    let components = ["", "a", ".", "..", ".git", "._value", "._empty", "._opaque", "_x2e", "%2f", "é"];
    let mut uris = Vec::new();
    for a in components {
        for b in components {
            for suffix in ["", "?q", "#f"] {
                uris.push(format!("s://{a}/{b}{suffix}"));
            }
        }
    }
    let paths = project_uri_paths(&uris).unwrap();
    assert_eq!(paths.len(), uris.len());
    for path in paths.values() {
        assert!(path.split('/').count() <= 32);
        assert!(path.split('/').all(|p| p.len() <= 128));
        assert!(!paths.values().any(|other| other.starts_with(&format!("{path}/"))));
    }
}
