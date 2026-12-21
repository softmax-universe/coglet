//! Golden CBOR vectors for the guest L8 speech-act codec. Loads the SAME fixture
//! file as `crates/coglet-proto/tests/speech_act_golden.rs` (by path, not by a
//! crate dependency), so host/guest divergence in canonical key order, bounds or
//! unknown-performative refusal is caught.
use coglet_guest_rust::speech_act::{self as act, Envelope, Error};
use serde_json::Value;

const FIXTURE_PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../crates/coglet-proto/tests/fixtures/speech_act_golden.json"
);

fn fixture() -> Value {
    let text = std::fs::read_to_string(FIXTURE_PATH).expect("shared golden fixture is readable");
    serde_json::from_str(&text).expect("fixture is valid JSON")
}

fn cases<'a>(fixture: &'a Value, key: &str) -> &'a Vec<Value> {
    fixture[key].as_array().expect("vector list")
}

fn name(case: &Value) -> &str {
    case["name"].as_str().expect("vector name")
}

fn bytes_of(case: &Value) -> Vec<u8> {
    if let Some(h) = case.get("cbor_hex") {
        let h = h.as_str().expect("cbor_hex is text");
        assert_eq!(
            h,
            h.to_ascii_lowercase(),
            "{}: hex must be lowercase",
            name(case)
        );
        return hex::decode(h).expect("valid hex");
    }
    let r = &case["cbor_repeat"];
    let byte = hex::decode(r["byte_hex"].as_str().unwrap()).unwrap();
    assert_eq!(byte.len(), 1);
    vec![byte[0]; r["count"].as_u64().unwrap() as usize]
}

fn expected_error(case: &Value) -> Error {
    match case["expect_error"].as_str().expect("expect_error") {
        "Bounds" => Error::Bounds,
        "InvalidCbor" => Error::InvalidCbor,
        "InvalidEnvelope" => Error::InvalidEnvelope,
        "UnknownPerformative" => Error::UnknownPerformative,
        other => panic!("unknown expected error {other}"),
    }
}

#[test]
fn fixture_covers_every_performative_and_enough_negatives() {
    let f = fixture();
    let positive = cases(&f, "positive");
    for p in [
        "REQUEST",
        "AGREE",
        "REFUSE",
        "INFORM",
        "PROPOSE",
        "ACCEPT",
        "REJECT",
        "COUNTER_PROPOSE",
        "QUERY",
        "SUBSCRIBE",
        "PUBLISH",
    ] {
        assert!(
            positive.iter().any(|c| c["envelope"]["performative"] == p),
            "no positive vector for {p}"
        );
    }
    assert!(cases(&f, "negative").len() >= 6);
}

#[test]
fn golden_positive_vectors_encode_byte_for_byte_and_round_trip() {
    let f = fixture();
    for case in cases(&f, "positive") {
        let envelope: Envelope = serde_json::from_value(case["envelope"].clone()).unwrap();
        let expected = bytes_of(case);
        assert_eq!(act::encode(&envelope).unwrap(), expected, "{}", name(case));
        assert_eq!(act::decode(&expected).unwrap(), envelope, "{}", name(case));
    }
}

#[test]
fn golden_negative_vectors_fail_with_the_expected_variant() {
    let f = fixture();
    for case in cases(&f, "negative") {
        assert_eq!(
            act::decode(&bytes_of(case)),
            Err(expected_error(case)),
            "{}",
            name(case)
        );
    }
}
