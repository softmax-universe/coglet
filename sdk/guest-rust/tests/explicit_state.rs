use coglet_guest_rust::explicit_state::{
    ExplicitState, MAX_BYTES, MAX_KEY_BYTES, PATH, StateError,
};
use coglet_guest_rust::{Context, Host, HostError, LlmRequest, Operation};
use coglet_types::Value;
use std::collections::BTreeMap;

#[derive(Default)]
struct Recorder {
    stored: Option<Vec<u8>>,
    read_error: Option<HostError>,
    llm: Vec<Vec<u8>>,
    llm_result: i32,
}
impl Host for Recorder {
    fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
        assert_eq!(op, Operation::Llm);
        self.llm.push(bytes.to_vec());
        self.llm_result
    }

    fn read_file(&mut self, _: &str) -> Result<Option<Vec<u8>>, HostError> {
        panic!("explicit state must never make an unbounded read")
    }

    fn read_file_range(
        &mut self,
        path: &str,
        offset: u64,
        limit: usize,
    ) -> Result<Option<Vec<u8>>, HostError> {
        assert_eq!((path, offset, limit), (PATH, 0, MAX_BYTES + 1));
        if let Some(error) = &self.read_error {
            return Err(error.clone());
        }
        Ok(self
            .stored
            .as_ref()
            .map(|bytes| bytes[..bytes.len().min(limit)].to_vec()))
    }

    fn write_file(&mut self, path: &str, bytes: &[u8]) -> Result<(), HostError> {
        assert_eq!(path, PATH);
        self.stored = Some(bytes.to_vec());
        Ok(())
    }
}

fn text(s: &str) -> Value {
    Value::Text(s.into())
}
fn request() -> LlmRequest {
    LlmRequest {
        id: "a".repeat(32),
        correlation_id: "a".repeat(32),
        capability: "llm.complete".into(),
        model: "mock".into(),
        input: BTreeMap::from([("prompt".into(), text("original prompt"))]),
    }
}

#[test]
fn encoding_is_canonical_independent_of_insertion_order() {
    let mut a = ExplicitState::new();
    a.set("zeta", text("z")).unwrap();
    a.set("alpha", Value::Integer(7.into())).unwrap();
    let mut b = ExplicitState::new();
    b.set("alpha", Value::Integer(7.into())).unwrap();
    b.set("zeta", text("z")).unwrap();
    assert_eq!(a.canonical().unwrap(), b.canonical().unwrap());
    // Canonical bytes match the shared deterministic profile encoder exactly.
    let expected = coglet_types::encode_profile(&Value::Map(vec![
        (text("alpha"), Value::Integer(7.into())),
        (text("zeta"), text("z")),
    ]))
    .unwrap();
    assert_eq!(a.canonical().unwrap(), expected);
}

#[test]
fn over_cap_write_is_refused_and_leaves_state_and_slot_unchanged() {
    let mut host = Recorder::default();
    let mut ctx = Context::new(&mut host, 1, 1, 1);
    let mut state = ExplicitState::new();
    state.set("k", text("small")).unwrap();
    ctx.save_explicit_state(&state).unwrap();
    let before = state.clone();

    let err = state.set("big", text(&"x".repeat(MAX_BYTES))).unwrap_err();
    assert!(matches!(err, StateError::TooLarge { len } if len > MAX_BYTES));
    assert_eq!(state, before);

    // Exactly at the cap is accepted; one byte over is refused.
    let mut exact = ExplicitState::new();
    // Map head (1), key (2), and text header (3).
    let n = MAX_BYTES - 6;
    exact.set("p", text(&"y".repeat(n))).unwrap();
    assert_eq!(exact.canonical().unwrap().len(), MAX_BYTES);
    assert!(exact.set("p", text(&"y".repeat(n + 1))).is_err());
    assert_eq!(exact.canonical().unwrap().len(), MAX_BYTES);

    // The stored slot is still the earlier committed one.
    let mut ctx = Context::new(&mut host, 2, 2, 2);
    assert_eq!(ctx.load_explicit_state().unwrap(), before);
}

#[test]
fn oversized_and_invalid_slots_fail_closed() {
    // A hand-built oversized slot is refused on load, never truncated.
    let mut host = Recorder {
        stored: Some(vec![0xa0; MAX_BYTES * 2]),
        ..Recorder::default()
    };
    let mut ctx = Context::new(&mut host, 1, 1, 1);
    assert!(matches!(
        ctx.load_explicit_state(),
        Err(StateError::TooLarge { len }) if len == MAX_BYTES + 1
    ));

    // Non-canonical bytes (unsorted keys) and non-map values fail closed.
    for bad in [
        vec![0xa2, 0x61, b'b', 0x01, 0x61, b'a', 0x02],
        vec![0x80],
        vec![0xa1, 0x01, 0x01],
    ] {
        assert!(matches!(
            ExplicitState::from_canonical(&bad),
            Err(StateError::Invalid(_))
        ));
    }
    let mut state = ExplicitState::new();
    assert!(state.set("", text("v")).is_err());
    assert!(
        state
            .set(&"k".repeat(MAX_KEY_BYTES + 1), text("v"))
            .is_err()
    );
    assert!(state.set("f", Value::Float(1.5)).is_err());
    assert!(state.is_empty());
}

#[test]
fn stored_state_round_trips_with_unsigned_integers_intact() {
    let mut host = Recorder::default();
    let mut state = ExplicitState::new();
    state.set("pos", Value::Integer(u64::MAX.into())).unwrap();
    state
        .set(
            "bindings",
            Value::Array(vec![text("door"), Value::Bool(true), Value::Null]),
        )
        .unwrap();
    Context::new(&mut host, 5, 5, 5)
        .save_explicit_state(&state)
        .unwrap();
    let stored = host.stored.unwrap();
    let mut fresh = Recorder {
        stored: Some(stored.clone()),
        ..Recorder::default()
    };
    let loaded = Context::new(&mut fresh, 0, 0, 0)
        .load_explicit_state()
        .unwrap();
    assert_eq!(loaded, state);
    assert_eq!(loaded.canonical().unwrap(), stored);
    // Absent slot is the empty state, not an error.
    let empty = Context::new(&mut Recorder::default(), 0, 0, 0)
        .load_explicit_state()
        .unwrap();
    assert!(empty.is_empty());
}

fn suffix_bytes(value: &Value, original: &str) -> Vec<u8> {
    let Value::Text(prompt) = value else {
        panic!("provider input must be text")
    };
    let hex = prompt
        .strip_prefix(original)
        .unwrap()
        .strip_prefix("\n<explicit_state encoding=\"cbor-hex\">")
        .unwrap()
        .strip_suffix("</explicit_state>")
        .unwrap();
    let (pairs, remainder) = hex.as_bytes().as_chunks::<2>();
    assert!(remainder.is_empty());
    pairs
        .iter()
        .map(|pair| {
            assert!(
                pair.iter()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
            );
            u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap()
        })
        .collect()
}

#[test]
fn injection_carries_every_canonical_byte_even_at_size_and_depth_limits() {
    let mut state = ExplicitState::new();
    let nested = (1..coglet_types::MAX_DEPTH).fold(Value::Integer(u64::MAX.into()), |v, _| {
        Value::Array(vec![v])
    });
    state.set("deep", nested.clone()).unwrap();
    assert!(state.set("deep", Value::Array(vec![nested])).is_err());
    state.set("padding", text(&"é".repeat(100))).unwrap();
    let remaining = MAX_BYTES - state.canonical().unwrap().len();
    state
        .set(
            "padding",
            text(&format!("{}{}", "é".repeat(100), "x".repeat(remaining - 1))),
        )
        .unwrap();
    let stored = state.canonical().unwrap();
    assert_eq!(stored.len(), MAX_BYTES);

    let mut host = Recorder {
        stored: Some(stored.clone()),
        ..Recorder::default()
    };
    let mut split = request();
    split.input = BTreeMap::from([
        ("system".into(), text("original system")),
        ("user".into(), text("original user")),
    ]);
    for (mut req, key, original) in [
        (request(), "prompt", "original prompt"),
        (split, "user", "original user"),
    ] {
        let old = req.clone();
        Context::new(&mut host, 1, 1, 1)
            .llm_with_explicit_state(&mut req)
            .unwrap();
        let decoded: LlmRequest =
            coglet_types::decode_typed("abi::llm-request", host.llm.last().unwrap()).unwrap();
        assert_eq!(
            serde_json::to_value(&decoded).unwrap(),
            serde_json::to_value(&req).unwrap()
        );
        assert_eq!(suffix_bytes(&decoded.input[key], original), stored);
        assert_eq!(decoded.input.len(), old.input.len());
        assert_eq!(decoded.input.get("system"), old.input.get("system"));
    }
    assert_eq!(host.llm.len(), 2);
}

#[test]
fn incompatible_inputs_are_refused_without_mutation_or_staging() {
    let mut host = Recorder::default();
    for input in [
        BTreeMap::new(),
        BTreeMap::from([("prompt".into(), Value::Null)]),
        BTreeMap::from([("explicit_state".into(), text("forged"))]),
        BTreeMap::from([
            ("system".into(), Value::Null),
            ("user".into(), text("user")),
        ]),
        BTreeMap::from([
            ("system".into(), text("system")),
            ("user".into(), Value::Null),
        ]),
        BTreeMap::from([
            ("prompt".into(), text("prompt")),
            ("user".into(), text("user")),
        ]),
        BTreeMap::from([
            ("system".into(), text("system")),
            ("user".into(), text("user")),
            ("extra".into(), text("extra")),
        ]),
    ] {
        let mut req = LlmRequest { input, ..request() };
        let original = req.clone();
        assert_eq!(
            Context::new(&mut host, 1, 1, 1).llm_with_explicit_state(&mut req),
            Err(StateError::IncompatibleInput)
        );
        assert_eq!(
            serde_json::to_value(&req).unwrap(),
            serde_json::to_value(&original).unwrap()
        );
    }
    assert!(host.llm.is_empty());
}

#[test]
fn bounded_read_errors_propagate_without_fallback_or_staging() {
    for error in [HostError::PermissionDenied, HostError::ResourceExhausted] {
        let mut host = Recorder {
            read_error: Some(error.clone()),
            ..Recorder::default()
        };
        let mut req = request();
        assert_eq!(
            Context::new(&mut host, 1, 1, 1).llm_with_explicit_state(&mut req),
            Err(StateError::Host(error))
        );
        assert_eq!(
            serde_json::to_value(&req).unwrap(),
            serde_json::to_value(request()).unwrap()
        );
        assert!(host.llm.is_empty());
    }
}

#[test]
fn staging_refusals_leave_request_unchanged() {
    let mut host = Recorder {
        llm_result: 3,
        ..Recorder::default()
    };
    let mut req = request();
    assert_eq!(
        Context::new(&mut host, 1, 1, 1).llm_with_explicit_state(&mut req),
        Err(StateError::Host(HostError::ResourceExhausted))
    );
    assert_eq!(
        serde_json::to_value(&req).unwrap(),
        serde_json::to_value(request()).unwrap()
    );
    assert_eq!(host.llm.len(), 1);

    req.id = "invalid".into();
    let original = req.clone();
    assert!(matches!(
        Context::new(&mut host, 1, 1, 1).llm_with_explicit_state(&mut req),
        Err(StateError::Host(HostError::Encoding(_)))
    ));
    assert_eq!(
        serde_json::to_value(&req).unwrap(),
        serde_json::to_value(&original).unwrap()
    );
    assert_eq!(host.llm.len(), 1);
}
