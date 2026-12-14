use coglet_guest_rust::explicit_state::{
    ExplicitState, INPUT_KEY, MAX_BYTES, MAX_KEY_BYTES, PATH, StateError,
};
use coglet_guest_rust::{Context, Host, HostError, LlmRequest, Operation};
use coglet_types::Value;
use std::collections::BTreeMap;

/// Namespaced file host: each coglet owns one root; every other path is denied.
/// All accesses are recorded so tests can prove which paths the SDK touched.
#[derive(Default)]
struct Overlay {
    files: BTreeMap<String, Vec<u8>>,
    others: BTreeMap<String, Vec<u8>>,
    accessed: Vec<String>,
    llm: Vec<Vec<u8>>,
    ranged: bool,
}
impl Overlay {
    fn own(path: &str) -> bool {
        path.starts_with("/data/")
    }
}
impl Host for Overlay {
    fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
        assert_eq!(op, Operation::Llm);
        self.llm.push(bytes.to_vec());
        0
    }
    fn read_file(&mut self, path: &str) -> Result<Option<Vec<u8>>, HostError> {
        self.accessed.push(path.to_owned());
        if !Self::own(path) {
            return Err(HostError::PermissionDenied);
        }
        Ok(self.files.get(path).cloned())
    }
    fn read_file_range(
        &mut self,
        path: &str,
        offset: u64,
        limit: usize,
    ) -> Result<Option<Vec<u8>>, HostError> {
        if !self.ranged {
            return Err(HostError::PermissionDenied);
        }
        self.accessed.push(path.to_owned());
        if !Self::own(path) {
            return Err(HostError::PermissionDenied);
        }
        Ok(self.files.get(path).map(|b| {
            b.iter()
                .skip(offset as usize)
                .take(limit)
                .copied()
                .collect()
        }))
    }
    fn write_file(&mut self, path: &str, bytes: &[u8]) -> Result<(), HostError> {
        self.accessed.push(path.to_owned());
        if !Self::own(path) {
            return Err(HostError::PermissionDenied);
        }
        self.files.insert(path.to_owned(), bytes.to_vec());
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
        input: Default::default(),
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
    let expected = coglet_types::encode_profile(&a.as_value()).unwrap();
    assert_eq!(a.canonical().unwrap(), expected);
}

#[test]
fn over_cap_write_is_refused_and_leaves_state_and_slot_unchanged() {
    let mut host = Overlay::default();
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
    // CBOR text length head grows at 256; grow until exactly MAX_BYTES.
    let mut n = 0;
    while exact.canonical().unwrap().len() < MAX_BYTES {
        n += 1;
        exact.set("p", text(&"y".repeat(n))).unwrap();
    }
    assert_eq!(exact.canonical().unwrap().len(), MAX_BYTES);
    assert!(exact.set("p", text(&"y".repeat(n + 1))).is_err());
    assert_eq!(exact.canonical().unwrap().len(), MAX_BYTES);

    // The stored slot is still the earlier committed one.
    let mut ctx = Context::new(&mut host, 2, 2, 2);
    assert_eq!(ctx.load_explicit_state().unwrap(), before);
}

#[test]
fn oversized_state_cannot_reach_the_host_and_oversized_slot_fails_closed() {
    let mut host = Overlay::default();
    // A hand-built oversized slot is refused on load, never truncated.
    host.files.insert(PATH.into(), vec![0xa0; MAX_BYTES + 1]);
    host.ranged = true;
    let mut ctx = Context::new(&mut host, 1, 1, 1);
    assert!(matches!(
        ctx.load_explicit_state(),
        Err(StateError::TooLarge { .. })
    ));
    host.ranged = false;
    let mut ctx = Context::new(&mut host, 1, 1, 1);
    assert!(matches!(
        ctx.load_explicit_state(),
        Err(StateError::TooLarge { .. })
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
fn state_round_trips_across_restart_with_unsigned_integers_intact() {
    let mut host = Overlay::default();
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
    let stored = host.files[PATH].clone();

    // "Restart": a brand-new Context and a host rebuilt from only the bytes.
    for ranged in [true, false] {
        let mut fresh = Overlay {
            ranged,
            ..Overlay::default()
        };
        fresh.files.insert(PATH.into(), stored.clone());
        let loaded = Context::new(&mut fresh, 0, 0, 0)
            .load_explicit_state()
            .unwrap();
        assert_eq!(loaded, state);
        assert_eq!(loaded.canonical().unwrap(), stored);
    }
    // Absent slot is the empty state, not an error.
    let empty = Context::new(&mut Overlay::default(), 0, 0, 0)
        .load_explicit_state()
        .unwrap();
    assert!(empty.is_empty());
}

#[test]
fn injection_is_verbatim_and_never_summarized() {
    let mut host = Overlay::default();
    let mut state = ExplicitState::new();
    for (k, v) in [("a", "first"), ("b", "second"), ("c", "third")] {
        state.set(k, text(&v.repeat(200))).unwrap();
    }
    let mut ctx = Context::new(&mut host, 1, 1, 1);
    ctx.save_explicit_state(&state).unwrap();
    let mut req = request();
    ctx.llm_with_explicit_state(&mut req).unwrap();
    assert_eq!(req.input[INPUT_KEY], state.as_value());

    // The bytes the host received carry exactly the stored entries.
    assert_eq!(host.llm.len(), 1);
    let decoded: LlmRequest = coglet_types::decode_typed("abi::llm-request", &host.llm[0]).unwrap();
    assert_eq!(decoded.input[INPUT_KEY], state.as_value());
}

#[test]
fn injection_refuses_reserved_key_collision_without_staging() {
    let mut host = Overlay::default();
    let mut ctx = Context::new(&mut host, 1, 1, 1);
    let mut req = request();
    req.input.insert(INPUT_KEY.into(), text("forged"));
    assert_eq!(
        ctx.llm_with_explicit_state(&mut req),
        Err(StateError::Reserved)
    );
    assert!(host.llm.is_empty());
    assert_eq!(req.input[INPUT_KEY], text("forged"));
}

#[test]
fn guest_reaches_only_its_own_namespace() {
    // Another coglet's slot exists on the same machine but outside this host's
    // namespace; the SDK exposes no way to name it and only ever uses PATH.
    let mut host = Overlay::default();
    host.others
        .insert("/peer/data/explicit_state.cbor".into(), vec![0xa0]);
    host.ranged = true;
    let mut ctx = Context::new(&mut host, 1, 1, 1);
    let mut state = ExplicitState::new();
    state.set("mine", text("1")).unwrap();
    ctx.save_explicit_state(&state).unwrap();
    ctx.load_explicit_state().unwrap();
    ctx.llm_with_explicit_state(&mut request()).unwrap();
    assert!(!host.accessed.is_empty());
    assert!(host.accessed.iter().all(|p| p == PATH));

    // A host denying the slot surfaces PermissionDenied; nothing is invented.
    struct Denied;
    impl Host for Denied {
        fn call(&mut self, _: Operation, _: &[u8]) -> i32 {
            panic!("no effect without state")
        }
    }
    let mut denied = Denied;
    let mut ctx = Context::new(&mut denied, 1, 1, 1);
    assert_eq!(
        ctx.load_explicit_state(),
        Err(StateError::Host(HostError::PermissionDenied))
    );
    assert_eq!(
        ctx.save_explicit_state(&state),
        Err(StateError::Host(HostError::PermissionDenied))
    );
    assert_eq!(
        ctx.llm_with_explicit_state(&mut request()),
        Err(StateError::Host(HostError::PermissionDenied))
    );
}
