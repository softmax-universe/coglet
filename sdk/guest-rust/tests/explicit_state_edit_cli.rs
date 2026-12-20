use coglet_guest_rust::explicit_state::{ExplicitState, MAX_BYTES};
use coglet_types::{LlmRequest, Value};
use serde_json::{Value as Json, json};
use std::{
    collections::BTreeMap,
    fs,
    path::PathBuf,
    process::{Command, Output},
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

fn binary() -> &'static PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let output = Command::new(env!("CARGO"))
            .current_dir(&manifest)
            .args([
                "build",
                "--locked",
                "-p",
                "coglet-guest-rust",
                "--example",
                "explicit_state_edit",
                "--message-format=json",
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        // Use Cargo's actual artifact path: no assumptions about the calling
        // test's profile, target directory or platform executable suffix.
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .filter_map(|line| serde_json::from_str::<Json>(line).ok())
            .find_map(|message| {
                (message["reason"] == "compiler-artifact"
                    && message["target"]["name"] == "explicit_state_edit")
                    .then(|| message["executable"].as_str().map(PathBuf::from))
                    .flatten()
            })
            .expect("Cargo must report the built example executable")
    })
}
struct Fixture(PathBuf);
impl Fixture {
    fn new(slot: &[u8], edits: &str, request: Option<&[u8]>) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::var_os("TMPDIR")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let dir = root.join(format!(
            "explicit-state-edit-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("slot.cbor"), slot).unwrap();
        fs::write(dir.join("edits.jsonl"), edits).unwrap();
        if let Some(bytes) = request {
            fs::write(dir.join("request.cbor"), bytes).unwrap();
        }
        Self(dir)
    }
    fn run(&self, preview: bool) -> Output {
        let mut cmd = Command::new(binary());
        cmd.arg(self.0.join("slot.cbor"))
            .arg(self.0.join("edits.jsonl"));
        if preview {
            cmd.arg(self.0.join("request.cbor"));
        }
        cmd.output().unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn success(out: Output) -> Json {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.stderr.is_empty());
    assert!(out.stdout.len() <= 65536);
    serde_json::from_slice(&out.stdout).unwrap()
}
fn refused(out: Output) {
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    assert!(out.stderr.starts_with(b"explicit_state_edit: "));
    assert!(out.stderr.len() < 100);
}
fn set(key: &str, v: &Value) -> String {
    format!(
        "{}\n",
        json!({"op":"set", "key":key, "value_cbor_hex":hex::encode(coglet_types::encode_profile(v).unwrap())})
    )
}
fn slot(out: &Json) -> Vec<u8> {
    hex::decode(out["slot_cbor_hex"].as_str().unwrap()).unwrap()
}
fn request() -> LlmRequest {
    LlmRequest {
        id: "a".repeat(32),
        correlation_id: "b".repeat(32),
        capability: "llm.complete".into(),
        model: "offline".into(),
        input: BTreeMap::from([
            (
                "system".into(),
                Value::Text("system\0é\r\nunchanged".into()),
            ),
            ("user".into(), Value::Text("original user".into())),
        ]),
    }
}

#[test]
fn canonical_slot_roundtrip() {
    let mut state = ExplicitState::new();
    for (key, v) in [
        ("max", Value::Integer(u64::MAX.into())),
        ("min", Value::Integer(i64::MIN.into())),
        ("null", Value::Null),
        ("bool", Value::Bool(true)),
    ] {
        state.set(key, v).unwrap();
    }
    let bytes = state.canonical().unwrap();
    assert_eq!(
        slot(&success(Fixture::new(&bytes, "", None).run(false))),
        bytes
    );
}
#[test]
fn edits_reproduce_existing_state_api() {
    let mut state = ExplicitState::new();
    state.set("gone", Value::Null).unwrap();
    let initial = state.canonical().unwrap();
    let mut edits = String::from("{\"op\":\"remove\",\"key\":\"gone\"}\n");
    state.remove("gone");
    for (key, value) in [
        (
            "a",
            Value::Array(vec![
                Value::Integer(u64::MAX.into()),
                Value::Null,
                Value::Bool(false),
            ]),
        ),
        (
            "nested",
            Value::Map(vec![(Value::Text("é".into()), Value::Integer((-7).into()))]),
        ),
    ] {
        edits.push_str(&set(key, &value));
        state.set(key, value).unwrap();
    }
    assert_eq!(
        slot(&success(Fixture::new(&initial, &edits, None).run(false))),
        state.canonical().unwrap()
    );
}
#[test]
fn exact_cap_succeeds_over_cap_refuses() {
    let text = Value::Text("x".repeat(MAX_BYTES - 6));
    let out = success(Fixture::new(&[0xa0], &set("p", &text), None).run(false));
    assert_eq!(slot(&out).len(), MAX_BYTES);
    assert_eq!(
        slot(&success(Fixture::new(&slot(&out), "", None).run(false))),
        slot(&out)
    );
    refused(
        Fixture::new(
            &[0xa0],
            &set("p", &Value::Text("x".repeat(MAX_BYTES - 5))),
            None,
        )
        .run(false),
    );
    refused(Fixture::new(&vec![0xa0; MAX_BYTES + 1], "", None).run(false));
}
#[test]
fn malformed_final_edit_emits_no_partial_output() {
    for final_edit in [
        "not json",
        "{\"op\":\"set\",\"key\":\"secret-payload\",\"value_cbor_hex\":\"fb3ff0000000000000\"}",
        "{\"op\":\"remove\",\"key\":\"secret-payload\",\"extra\":true}",
    ] {
        let edits = format!("{}{final_edit}\n", set("ok", &Value::Null));
        let out = Fixture::new(&[0xa0], &edits, None).run(false);
        assert!(!String::from_utf8_lossy(&out.stderr).contains("secret-payload"));
        refused(out);
    }
}
#[test]
fn preview_preserves_system_and_contains_exact_canonical_hex() {
    let original = request();
    let edits = set("max", &Value::Integer(u64::MAX.into()));
    let out = success(Fixture::new(&[0xa0], &edits, Some(&original.to_cbor().unwrap())).run(true));
    let preview =
        LlmRequest::from_cbor(&hex::decode(out["preview_cbor_hex"].as_str().unwrap()).unwrap())
            .unwrap();
    assert_eq!(preview.input["system"], original.input["system"]);
    assert_eq!(
        preview.input["user"],
        Value::Text(format!(
            "original user\n<explicit_state encoding=\"cbor-hex\">{}</explicit_state>",
            out["slot_cbor_hex"].as_str().unwrap()
        ))
    );
    let mut expected = original;
    ExplicitState::from_canonical(&slot(&out))
        .unwrap()
        .inject(&mut expected)
        .unwrap();
    assert_eq!(preview.to_cbor().unwrap(), expected.to_cbor().unwrap());
}
#[test]
fn inputs_remain_unchanged() {
    let req = request().to_cbor().unwrap();
    for edits in [set("ok", &Value::Null), "malformed".into()] {
        let fixture = Fixture::new(&[0xa0], &edits, Some(&req));
        let _ = fixture.run(true);
        assert_eq!(fs::read(fixture.0.join("slot.cbor")).unwrap(), [0xa0]);
        assert_eq!(
            fs::read(fixture.0.join("edits.jsonl")).unwrap(),
            edits.as_bytes()
        );
        assert_eq!(fs::read(fixture.0.join("request.cbor")).unwrap(), req);
        assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 3);
    }
}
#[test]
fn bounds_and_profile_refusals() {
    for edits in [
        "{\"op\":\"remove\",\"key\":\"k\"}\n".repeat(65),
        " ".repeat(65537),
        set("", &Value::Null),
        set(&"x".repeat(129), &Value::Null),
    ] {
        refused(Fixture::new(&[0xa0], &edits, None).run(false));
    }
    for value in [
        "40",
        "c0f6",
        "a201010202",
        "1817",
        "3b8000000000000000",
        "9bffffffffffffffff",
        "01".repeat(4097).as_str(),
    ] {
        refused(
            Fixture::new(
                &[0xa0],
                &format!("{}\n", json!({"op":"set","key":"v","value_cbor_hex":value})),
                None,
            )
            .run(false),
        );
    }
    let nested = (1..coglet_types::MAX_DEPTH).fold(Value::Null, |v, _| Value::Array(vec![v]));
    success(Fixture::new(&[0xa0], &set("deep", &nested), None).run(false));
    // Standalone profile depth fits, but adding the state map exceeds it.
    refused(Fixture::new(&[0xa0], &set("deep", &Value::Array(vec![nested])), None).run(false));
    for bytes in [
        vec![0x80],
        vec![0xa1, 0x61, b'k', 0xfb, 0, 0, 0, 0, 0, 0, 0, 0],
        vec![0xa0, 0],
    ] {
        refused(Fixture::new(&bytes, "", None).run(false));
    }
    refused(Fixture::new(&[0xa0], "", Some(&vec![0; 16385])).run(true));
    let mut bad = request();
    bad.input.insert("extra".into(), Value::Null);
    refused(Fixture::new(&[0xa0], "", Some(&bad.to_cbor().unwrap())).run(true));
}
