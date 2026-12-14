use coglet_proto::speech_act::{self as act, Envelope, Error, Performative, *};
use serde_json::{json, Value};

fn envelope() -> Envelope {
    Envelope {
        performative: Performative::Request,
        correlation_id: "ab".repeat(16),
        sender: format!("coglet:{}", "01".repeat(32)),
        recipient: format!("coglet:{}", "fe".repeat(32)),
        payload: json!({"method":"example.call", "args":{}})
            .as_object()
            .unwrap()
            .clone(),
    }
}

fn wire(value: &Value) -> Vec<u8> {
    coglet_proto::wire::encode(value).unwrap()
}

#[test]
fn every_performative_round_trips_with_exact_names() {
    let cases = [
        (Performative::Request, "REQUEST"),
        (Performative::Agree, "AGREE"),
        (Performative::Refuse, "REFUSE"),
        (Performative::Inform, "INFORM"),
        (Performative::Propose, "PROPOSE"),
        (Performative::Accept, "ACCEPT"),
        (Performative::Reject, "REJECT"),
        (Performative::CounterPropose, "COUNTER_PROPOSE"),
        (Performative::Query, "QUERY"),
        (Performative::Subscribe, "SUBSCRIBE"),
        (Performative::Publish, "PUBLISH"),
    ];
    for (performative, name) in cases {
        let mut e = envelope();
        e.performative = performative;
        let bytes = act::encode(&e).unwrap();
        assert_eq!(
            coglet_proto::wire::decode(&bytes).unwrap()["performative"],
            name
        );
        assert_eq!(act::decode(&bytes).unwrap(), e);
        assert_eq!(act::encode(&act::decode(&bytes).unwrap()).unwrap(), bytes);
    }
}

#[test]
fn canonical_golden_and_full_precision_payload() {
    let mut e = envelope();
    e.payload = json!({}).as_object().unwrap().clone();
    let expected = format!(
        "a56673656e6465727847636f676c65743a{}677061796c6f6164a069726563697069656e747847636f676c65743a{}6c706572666f726d617469766567524551554553546e636f7272656c6174696f6e5f6964782061626162616261626162616261626162616261626162616261626162616261626162",
        hex::encode(e.sender.strip_prefix("coglet:").unwrap()),
        hex::encode(e.recipient.strip_prefix("coglet:").unwrap()),
    );
    assert_eq!(hex::encode(act::encode(&e).unwrap()), expected);
    e.payload =
        json!({"positive":u64::MAX,"negative":i64::MIN,"nested":[true,false,null,{"z":0,"aa":1}]})
            .as_object()
            .unwrap()
            .clone();
    let bytes = act::encode(&e).unwrap();
    assert_eq!(act::decode(&bytes).unwrap(), e);
    // Text-key core deterministic order is encoded-byte order: short key first.
    let nested = wire(&json!({"z":0,"aa":1}));
    assert_eq!(hex::encode(nested), "a2617a0062616101");
}

#[test]
fn unknown_performatives_and_closed_schema_are_refused() {
    for name in ["request", "UNKNOWN", "", "COUNTER-PROPOSE", "INFORM "] {
        let mut v = serde_json::to_value(envelope()).unwrap();
        v["performative"] = json!(name);
        assert_eq!(act::decode(&wire(&v)), Err(Error::UnknownPerformative));
    }
    let base = serde_json::to_value(envelope()).unwrap();
    for field in [
        "performative",
        "correlation_id",
        "sender",
        "recipient",
        "payload",
    ] {
        let mut v = base.clone();
        v.as_object_mut().unwrap().remove(field);
        assert!(act::decode(&wire(&v)).is_err(), "missing {field}");
        v = base.clone();
        v[field] = json!(42);
        assert!(act::decode(&wire(&v)).is_err(), "wrong type {field}");
    }
    let mut v = base;
    v["extra"] = json!(null);
    assert_eq!(act::decode(&wire(&v)), Err(Error::InvalidEnvelope));
}

#[test]
fn identity_grammar_is_checked_on_both_paths() {
    for field in ["sender", "recipient", "correlation_id"] {
        for bad in [
            "",
            "coglet:x",
            &"A".repeat(32),
            &"0".repeat(33),
            &format!("hub:{}", "0".repeat(64)),
        ] {
            let mut v = serde_json::to_value(envelope()).unwrap();
            v[field] = json!(bad);
            let e: Envelope = serde_json::from_value(v.clone()).unwrap();
            assert_eq!(act::encode(&e), Err(Error::InvalidEnvelope));
            assert_eq!(act::decode(&wire(&v)), Err(Error::InvalidEnvelope));
        }
    }
}

fn check_bounds(e: &Envelope, valid: bool) {
    assert_eq!(act::encode(e).is_ok(), valid);
    let raw = wire(&serde_json::to_value(e).unwrap());
    assert_eq!(act::decode(&raw).is_ok(), valid);
}

#[test]
fn text_key_value_count_and_depth_boundaries() {
    let mut e = envelope();
    e.payload.clear();
    e.payload
        .insert("k".repeat(MAX_KEY_BYTES), json!("t".repeat(MAX_TEXT_BYTES)));
    check_bounds(&e, true);
    e.payload
        .insert("over".into(), json!("t".repeat(MAX_TEXT_BYTES + 1)));
    check_bounds(&e, false);
    e.payload.clear();
    e.payload.insert("k".repeat(MAX_KEY_BYTES + 1), Value::Null);
    check_bounds(&e, false);
    e.payload = json!({"a":vec![Value::Null; MAX_PAYLOAD_VALUES - 2]})
        .as_object()
        .unwrap()
        .clone();
    check_bounds(&e, true);
    e.payload["a"].as_array_mut().unwrap().push(Value::Null);
    check_bounds(&e, false);
    let mut nested = Value::Null;
    for _ in 1..MAX_PAYLOAD_DEPTH {
        nested = json!([nested]);
    }
    e.payload = json!({"a":nested}).as_object().unwrap().clone();
    check_bounds(&e, true);
    e.payload["a"] = json!([e.payload["a"].clone()]);
    check_bounds(&e, false);
}

#[test]
fn complete_frame_size_boundary_and_encode_budget() {
    let mut e = envelope();
    e.payload.clear();
    for i in 0..7 {
        e.payload
            .insert(i.to_string(), json!("x".repeat(MAX_TEXT_BYTES)));
    }
    // Fill the final string to land exactly on the complete encoded size cap.
    e.payload.insert("last".into(), json!("x".repeat(1000)));
    let current = act::encode(&e).unwrap().len();
    e.payload.insert(
        "last".into(),
        json!("x".repeat(1000 + MAX_ENVELOPE_BYTES - current)),
    );
    assert_eq!(act::encode(&e).unwrap().len(), MAX_ENVELOPE_BYTES);
    check_bounds(&e, true);
    e.payload["last"] = json!(format!("{}x", e.payload["last"].as_str().unwrap()));
    check_bounds(&e, false);
    assert_eq!(
        act::decode(&vec![0; MAX_ENVELOPE_BYTES + 1]),
        Err(Error::Bounds)
    );
    e.payload = json!({"bad":1.5}).as_object().unwrap().clone();
    assert_eq!(act::encode(&e), Err(Error::InvalidEnvelope));
}

#[test]
fn malformed_cbor_cannot_be_normalized_into_an_envelope() {
    let bytes = act::encode(&envelope()).unwrap();
    for len in 0..bytes.len() {
        assert!(act::decode(&bytes[..len]).is_err());
    }
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert_eq!(act::decode(&trailing), Err(Error::InvalidCbor));
    let mut nonshortest = vec![0xb8, 5];
    nonshortest.extend_from_slice(&bytes[1..]);
    assert_eq!(act::decode(&nonshortest), Err(Error::InvalidCbor));
    // Replace final payload-free value in an otherwise valid record using
    // ciborium solely as a malformed fixture writer, never as the strict reader.
    let value: ciborium::Value = ciborium::de::from_reader(bytes.as_slice()).unwrap();
    let ciborium::Value::Map(map) = value else {
        panic!()
    };
    let mut duplicate = map.clone();
    duplicate.push(map[0].clone());
    let mut reversed = map.clone();
    reversed.reverse();
    let mut variants = vec![
        ciborium::Value::Map(duplicate),
        ciborium::Value::Map(reversed),
    ];
    for bad in [
        ciborium::Value::Bytes(vec![1]),
        ciborium::Value::Float(1.0),
        ciborium::Value::Tag(0, Box::new(ciborium::Value::Null)),
    ] {
        let mut m = map.clone();
        m.iter_mut()
            .find(|(k, _)| k.as_text() == Some("payload"))
            .unwrap()
            .1 = ciborium::Value::Map(vec![(ciborium::Value::Text("bad".into()), bad)]);
        variants.push(ciborium::Value::Map(m));
    }
    for v in variants {
        let mut b = Vec::new();
        ciborium::ser::into_writer(&v, &mut b).unwrap();
        assert_eq!(act::decode(&b), Err(Error::InvalidCbor));
    }
    for raw in [
        vec![0xbf, 0xff],
        vec![0x7f, 0xff],
        vec![0x61, 0xff],
        vec![0xa1, 0, 0],
        vec![0x9b, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff],
    ] {
        assert_eq!(act::decode(&raw), Err(Error::InvalidCbor));
    }
}
