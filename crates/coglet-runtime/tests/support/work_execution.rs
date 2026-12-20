//! Shared, test-only compiled Work guest and native schedule fixtures.
use serde_json::{Value, json};
pub fn fixture<T: serde::de::DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).unwrap()
}
pub fn schedule<T: serde::de::DeserializeOwned>(setup: &Value) -> T {
    fixture(json!({"trace_id":setup["inputs"]["trace_id"],"seed":7,
        "runtime_bytes":128 * 1024 * 1024,"stack_bytes":256 * 1024}))
}
pub fn guest() -> Vec<u8> {
    let path = std::env::var("COGLET_WORK_JOIN_WASM").expect("compiled Work guest path");
    let code = std::fs::read(path).unwrap();
    let pins = coglet_transform::Pins {
        max_bytes: 8 * 1024 * 1024,
        max_ops: 5_000_000,
        ..Default::default()
    };
    coglet_transform::rewrite(&code, &pins)
        .expect("qualify compiled scalar guest")
        .output
}
// Each row expands to its own assertion, preserving evaluation order and checks.
macro_rules! equal {
    ($($actual:expr => $expected:expr;)*) => { $(assert_eq!($actual, $expected);)* };
}
macro_rules! refused {
    ($($call:expr;)*) => { $(assert!($call.is_err(), "{}", stringify!($call));)* };
}
macro_rules! applied {
    ($($call:expr;)*) => { $($call.unwrap();)* };
}
