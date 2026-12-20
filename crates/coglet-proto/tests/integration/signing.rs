use coglet_proto::signing::{preimage, verify};
use serde_json::Value;

#[test]
fn frozen_signatures_are_verified_with_pinned_authority_and_domain() {
    let vectors: Vec<Value> = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/hub/signatures.json"
    ))
    .unwrap();
    assert!(!vectors.is_empty());
    verify_vectors(vectors);
}

#[test]
fn historical_ref_signatures_remain_verifiable_but_removed_delegations_are_not_current_authority() {
    let vectors: Vec<Value> = serde_json::from_str(include_str!(
        "../../../../tests/fixtures/history/pre-manage-signatures.json"
    ))
    .unwrap();
    let mut refs = Vec::new();
    for mut vector in vectors {
        if vector["statement"]["purpose"] == "delegation" {
            vector.as_object_mut().unwrap().remove("preimage_hex");
            assert!(verify(&vector, "delegation", vector["signer"].as_str().unwrap()).is_err());
        } else {
            refs.push(vector);
        }
    }
    assert_eq!(refs.len(), 3);
    verify_vectors(refs);
}

fn verify_vectors(vectors: Vec<Value>) {
    for vector in vectors {
        let purpose = vector["statement"]["purpose"].as_str().unwrap();
        let signer = vector["signer"].as_str().unwrap();
        assert_eq!(
            hex::encode(preimage(purpose, &vector["statement"]).unwrap()),
            vector["preimage_hex"]
        );
        let mut signed = vector.clone();
        signed.as_object_mut().unwrap().remove("preimage_hex");
        verify(&signed, purpose, signer).unwrap();
        assert!(verify(&signed, "foreign-purpose", signer).is_err());
        assert!(verify(&signed, purpose, &"00".repeat(32)).is_err());
        signed["statement"]["generation"] = 2.into();
        assert!(verify(&signed, purpose, signer).is_err());
    }
}
