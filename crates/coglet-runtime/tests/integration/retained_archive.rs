//! Independent byte/provenance guards for the bounded retained archive.
use sha2::{Digest, Sha256};

#[test]
fn archived_producer_vectors_and_schema_keep_the_original_bytes() {
    for (bytes, expected) in [
        (
            &include_bytes!(
                "../../../../conformance/fixtures/hub0/local-producer/policy_local_replies.json"
            )[..],
            "0e3da00ac0a43ce7ce2e4b24f756e3faaa39ce0d520a67641e1f2febb6804973",
        ),
        (
            &include_bytes!(
                "../../../../conformance/fixtures/hub0/local-producer/policy_local_replies.schema.json"
            )[..],
            "502056fca1773cc345c9b9323e68c8d239c8803d1b9839bae01c0faeadec033c",
        ),
    ] {
        assert_eq!(hex::encode(Sha256::digest(bytes)), expected);
    }
}

#[cfg(feature = "device")]
#[test]
fn archive_method_identity_matches_independent_original_signed_specimen() {
    use coglet_proto::retired_method::RetiredMethod;
    let originals: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../tests/fixtures/history/pre-manage-signatures.json"
    ))
    .unwrap();
    // The original signed delegation, not the enum itself, fixes the spelling.
    let method = originals[0]["statement"]["methods"][1].as_str().unwrap();
    assert_eq!(RetiredMethod::parse(method), Some(RetiredMethod::CodePush));
    assert_eq!(RetiredMethod::CodePush.as_str(), method);
    assert!(coglet_runtime::validate("hub-method", &serde_json::json!(method)).is_err());
    assert!(coglet_runtime::validate("hub-method", &serde_json::json!("manage.patch")).is_ok());
}
