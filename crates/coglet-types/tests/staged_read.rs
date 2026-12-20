use coglet_types::{Value, staged_read::Request};
use serde_json::{Value as Json, json};
fn fixture() -> Json {
    serde_json::from_str(include_str!("../../../conformance/abi-1.2/request.json")).unwrap()
}
fn encode(v: &Json) -> Vec<u8> {
    // serde_json's arbitrary_precision numbers have a private map representation
    // when serialized generically. Convert the language-neutral fixture explicitly.
    fn value(v: &Json) -> Value {
        match v {
            Json::Null => Value::Null,
            Json::Bool(b) => Value::Bool(*b),
            Json::String(s) => Value::Text(s.clone()),
            Json::Number(n) => Value::Integer(if let Some(u) = n.as_u64() {
                u.into()
            } else {
                n.as_i64().unwrap().into()
            }),
            Json::Array(a) => Value::Array(a.iter().map(value).collect()),
            Json::Object(m) => Value::Map(
                m.iter()
                    .map(|(k, v)| (Value::Text(k.clone()), value(v)))
                    .collect(),
            ),
        }
    }
    coglet_types::encode_profile(&value(v)).unwrap()
}
#[test]
fn request_roundtrip_retains_uint64_unicode_and_no_owner() {
    let bytes = encode(&fixture());
    let request = Request::decode(&bytes).unwrap();
    assert_eq!(request.deadline, u64::MAX);
    assert_eq!(request.encode().unwrap(), bytes);
    assert_eq!(request.args["query"], Value::Text("café".into()));
}
#[test]
fn closed_request_denies_authority_fields_and_array_structs() {
    for key in [
        "owner",
        "coglet",
        "grant_epoch",
        "source",
        "revision",
        "epoch",
        "resources",
    ] {
        let mut v = fixture();
        v[key] = json!("injected");
        assert!(Request::decode(&encode(&v)).is_err(), "{key}");
    }
    let v = fixture();
    let a = json!([
        v["id"],
        v["surface"],
        v["capability"],
        v["args"],
        v["deadline"],
        v["correlation_id"]
    ]);
    assert!(Request::decode(&encode(&a)).is_err());
}
#[test]
fn malformed_identifiers_types_missing_fields_and_caps_fail_closed() {
    for (key, bad) in [
        ("id", json!("x")),
        ("surface", json!("surface:unknown")),
        ("capability", json!("test.read.extra")),
        ("correlation_id", json!("A".repeat(32))),
        ("deadline", json!(-1)),
        ("args", json!([])),
    ] {
        let mut v = fixture();
        v[key] = bad;
        assert!(Request::decode(&encode(&v)).is_err(), "{key}");
    }
    for key in [
        "id",
        "surface",
        "capability",
        "args",
        "deadline",
        "correlation_id",
    ] {
        let mut v = fixture();
        v.as_object_mut().unwrap().remove(key);
        assert!(Request::decode(&encode(&v)).is_err(), "missing {key}");
    }
    let mut v = fixture();
    v["args"]["large"] = json!("x".repeat(65536));
    assert!(Request::decode(&encode(&v)).is_err());
    let r: Request = serde_json::from_value(v).unwrap();
    assert!(r.encode().is_err());
    let mut trailing = encode(&fixture());
    trailing.push(0);
    assert!(Request::decode(&trailing).is_err());
}
#[test]
fn encoded_request_byte_limit_is_inclusive() {
    let mut request = Request::decode(&encode(&fixture())).unwrap();
    request
        .args
        .insert("large".into(), Value::Text("x".repeat(65_000)));
    let allowance = coglet_types::staged_read::MAX_REQUEST_BYTES - request.encode().unwrap().len();
    request
        .args
        .insert("large".into(), Value::Text("x".repeat(65_000 + allowance)));
    let exact = request.encode().unwrap();
    assert_eq!(exact.len(), coglet_types::staged_read::MAX_REQUEST_BYTES);
    assert!(Request::decode(&exact).is_ok());
    request
        .args
        .insert("large".into(), Value::Text("x".repeat(65_001 + allowance)));
    assert!(request.encode().is_err());
}
