use coglet_guest_rust::{
    Action, Context, Host, HostError, Operation,
    cbor::{Reader, Writer, events},
    chat::json_to_cbor,
};
use coglet_types::{Value, encode_profile};
use serde_json::json;

fn encode(json: serde_json::Value) -> Vec<u8> {
    encode_profile(&json_to_cbor(&json).unwrap()).unwrap()
}

#[derive(Default)]
struct Sent(Vec<Vec<u8>>);
impl Host for Sent {
    fn call(&mut self, operation: Operation, bytes: &[u8]) -> i32 {
        assert_eq!(operation, Operation::Emit);
        self.0.push(bytes.to_vec());
        0
    }
}

const COGLET: &str = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

#[test]
fn writer_matches_the_canonical_encoder() {
    let ints = [
        0,
        23,
        24,
        255,
        256,
        65535,
        65536,
        i64::MAX,
        -1,
        -24,
        -25,
        -257,
        i64::MIN,
    ];
    let mut writer = Writer::new();
    writer.map(3).text("a").array(ints.len());
    ints.iter().for_each(|n| {
        writer.int(*n);
    });
    writer.text("b").bool(true).text("big").uint(u64::MAX);
    let bytes = writer.into_bytes();
    assert_eq!(
        bytes,
        encode(json!({"a": ints, "b": true, "big": u64::MAX}))
    );

    let mut list = Reader::new(&bytes).get("a").unwrap().unwrap();
    assert_eq!(list.array().unwrap(), ints.len() as u64);
    ints.iter()
        .for_each(|n| assert_eq!(list.int().unwrap(), *n));
    assert!(list.is_empty());
    let read = |key| Reader::new(&bytes).get(key).unwrap();
    assert!(read("b").unwrap().bool().unwrap());
    assert_eq!(read("big").unwrap().uint().unwrap(), u64::MAX);
    assert_eq!(read("big").unwrap().int(), Err(HostError::InvalidArgument));
    assert!(read("c").is_none());
}

#[test]
fn events_are_read_in_place() {
    let event = |kind: &str, n: u64| {
        json!({"source": "game", "kind": kind, "seq": n, "logical_time": n,
            "payload": {"nested": [{"x": [1, 2]}, "t"], "n": n}, "correlation_id": "c"})
    };
    let bytes = encode(json!([event("a.b", 1), event("c.d", 2)]));
    let read: Vec<_> = events(&bytes).collect::<Result<_, _>>().unwrap();
    assert_eq!((read[0].kind, read[1].kind), ("a.b", "c.d"));
    assert_eq!(
        (read[1].source, read[1].correlation_id, read[1].logical_time),
        ("game", "c", 2)
    );
    let mut n = read[1].payload.get("n").unwrap().unwrap();
    assert_eq!(n.uint().unwrap(), 2);
}

#[test]
fn malformed_input_is_an_error_and_ends() {
    let bytes = encode(json!([{"kind": "a.b", "payload": {}}]));
    for len in 0..bytes.len() {
        let read: Vec<_> = events(&bytes[..len]).collect();
        assert!(read.len() == 1 && read[0].is_err(), "{len}");
    }
    // The first two have lengths far beyond the input.
    for bytes in [
        &[0x9b, 255, 255, 255, 255, 255, 255, 255, 255][..],
        &[0xbb, 128, 0, 0, 0, 0, 0, 0, 0],
        // A byte string and a tag, which the profile has no use for.
        &[0x42, 1, 2],
        &[0xc1, 1],
    ] {
        assert!(Reader::new(bytes).item().is_err());
    }
}

#[test]
fn emit_raw_sends_what_emit_would() {
    let mut args = Writer::new();
    args.map(1).text("walk").array(2).int(3).int(-4);
    let correlation = "c".repeat(32);
    let mut raw = Sent::default();
    let sent = Context::new(&mut raw, 5, 6, 7)
        .emit_raw(COGLET, "game.move", &args.into_bytes(), 9, &correlation)
        .unwrap();

    let mut typed = Sent::default();
    let mut ctx = Context::new(&mut typed, 5, 6, 7);
    let id = ctx.next_id().unwrap();
    assert_eq!(sent, id);
    ctx.emit(&Action {
        id,
        coglet: COGLET.into(),
        capability: "game.move".into(),
        args: [("walk".to_owned(), Value::Array(vec![3.into(), (-4).into()]))].into(),
        deadline: 9,
        correlation_id: correlation,
    })
    .unwrap();
    assert_eq!(raw.0, typed.0);
}
