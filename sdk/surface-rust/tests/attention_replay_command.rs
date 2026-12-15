use coglet_surface_rust::attention_context::*;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::{Command, Output as ProcessOutput};
use std::sync::{
    OnceLock,
    atomic::{AtomicU64, Ordering},
};

fn executable() -> &'static PathBuf {
    static EXE: OnceLock<PathBuf> = OnceLock::new();
    EXE.get_or_init(|| {
        let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let build = Command::new(env!("CARGO"))
            .current_dir(&manifest)
            .args([
                "build",
                "--locked",
                "-p",
                "coglet-surface-rust",
                "--example",
                "attention_replay",
                "--message-format=json",
            ])
            .output()
            .unwrap();
        assert!(
            build.status.success(),
            "{}",
            String::from_utf8_lossy(&build.stderr)
        );
        // Use Cargo's artifact path, not the test runner's path: CI wrappers
        // may relocate integration binaries under build/<package>/out.
        String::from_utf8(build.stdout)
            .unwrap()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .find_map(|message| {
                (message["reason"] == "compiler-artifact"
                    && message["target"]["name"] == "attention_replay")
                    .then(|| message["executable"].as_str().map(PathBuf::from))
                    .flatten()
            })
            .expect("Cargo example executable")
    })
}
struct Fixture {
    dir: PathBuf,
    file: PathBuf,
}
impl Fixture {
    fn new(bytes: &[u8]) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "attention-replay-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("recording.json");
        std::fs::write(&file, bytes).unwrap();
        Self { dir, file }
    }
    fn run(&self) -> ProcessOutput {
        Command::new(executable()).arg(&self.file).output().unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.dir).unwrap();
    }
}
fn f(text: &str) -> Fragment {
    Fragment {
        text: text.into(),
        tokens: 1,
    }
}
fn fragment(v: &Fragment) -> Value {
    json!({"text":v.text,"tokens":v.tokens})
}
fn p(v: &Prompt) -> Value {
    json!({"text":v.text,"tokens":v.tokens})
}
fn n(v: &Note) -> Value {
    json!({"generation":v.generation,"first":v.first,"through":v.through,"fragment":fragment(&v.fragment)})
}
fn limits() -> Limits {
    Limits {
        notes_max: 1,
        ..Limits::default()
    }
}
fn config(l: &Limits, operations: Vec<Value>) -> Value {
    json!({"limits":{"recent_us":l.recent_us,"recent_bytes":l.recent_bytes,
        "recent_tokens":l.recent_tokens,"recent_max":l.recent_max,"notes_max":l.notes_max,
        "note_bytes":l.note_bytes,"note_tokens":l.note_tokens},
        "system":fragment(&f("sys\n")),"presence":fragment(&f("here\n")),"operations":operations})
}
fn wire(input: &Input) -> Value {
    match input {
        Input::Event {
            fragment: v,
            completed,
        } => json!({"event":{"fragment":fragment(v),"completed":completed}}),
        Input::Complete { seq } => json!({"complete":{"seq":seq}}),
        Input::Presence(v) => json!({"presence":{"fragment":fragment(v)}}),
        Input::Begin => json!({"begin":{}}),
        Input::Note {
            generation,
            fragment: v,
        } => json!({"note":{"generation":generation,"fragment":fragment(v)}}),
        Input::Acknowledge {
            evicted_generation,
            replacement_generation,
            persisted,
        } => json!({"acknowledge":{
            "evicted_generation":evicted_generation,"replacement_generation":replacement_generation,"persisted":persisted}}),
        Input::Prompt => json!({"prompt":{}}),
    }
}
fn output(v: Output) -> Value {
    match v {
        Output::Event { seq } => json!({"event":{"seq":seq}}),
        Output::Completed => json!({"completed":{}}),
        Output::PresenceUpdated => json!({"presence_updated":{}}),
        Output::Summarize(s) => {
            json!({"summarize":{"generation":s.generation,"first":s.first,"through":s.through,"prompt":p(&s.prompt)}})
        }
        Output::Noted { generation } => json!({"noted":{"generation":generation}}),
        Output::AwaitingPersistence { generation } => {
            json!({"awaiting_persistence":{"generation":generation}})
        }
        Output::Prompt(v) => json!({"prompt":p(&v)}),
    }
}
fn recording(l: &Limits, ops: &[(u64, Input)]) -> Value {
    config(
        l,
        ops.iter()
            .map(|(t, i)| json!({"logical_us":t,"input":wire(i)}))
            .collect(),
    )
}
fn compare(l: Limits, ops: Vec<(u64, Input)>) -> Value {
    let mut sdk = Attention::new(l.clone(), f("sys\n"), f("here\n")).unwrap();
    let expected: Vec<_> = ops.iter().enumerate().map(|(index, (t, i))| {
        let result = output(sdk.apply(*t, i.clone()).unwrap());
        json!({"index":index,"logical_us":t,"result":result,"prompt":p(&sdk.prompt()),
            "recent_sequences":sdk.recent_sequences(),"notes":sdk.notes().iter().map(n).collect::<Vec<_>>(),
            "pending":sdk.pending().map(n),"eviction":sdk.eviction().map(n)})
    }).collect();
    let fixture = Fixture::new(&serde_json::to_vec(&recording(&l, &ops)).unwrap());
    let first = fixture.run();
    assert!(first.status.success(), "{:?}", first.stderr);
    assert!(first.stderr.is_empty());
    assert_eq!(first.stdout, fixture.run().stdout, "deterministic bytes");
    let actual: Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(actual, json!({"checkpoints":expected}));
    actual
}
fn event(text: &str) -> Input {
    Input::Event {
        fragment: f(text),
        completed: true,
    }
}
fn note(generation: u64, text: &str) -> Input {
    Input::Note {
        generation,
        fragment: f(text),
    }
}
fn pending_ops() -> Vec<(u64, Input)> {
    vec![
        (0, event("one\n")),
        (1, Input::Begin),
        (2, note(1, "old\n")),
        (3, event("two\n")),
        (4, Input::Begin),
        (5, note(2, "replacement\n")),
        (6, Input::Prompt),
    ]
}
fn rejects(bytes: &[u8]) {
    let fixture = Fixture::new(bytes);
    let result = fixture.run();
    assert!(!result.status.success());
    assert!(result.stdout.is_empty(), "refusal must publish nothing");
    let stderr = String::from_utf8(result.stderr).unwrap();
    assert!(stderr.starts_with("attention_replay: "));
    assert!(!stderr.contains("PRIVATE"));
    assert!(!stderr.contains(fixture.file.to_str().unwrap()));
}
#[test]
fn late_note_preserves_new_events() {
    let result = compare(
        limits(),
        vec![
            (0, event("a\r\nλ\u{0} ")),
            (1, Input::Begin),
            (
                2,
                Input::Event {
                    fragment: f("new\n"),
                    completed: false,
                },
            ),
            (3, note(1, "summary\n")),
            (4, Input::Complete { seq: 2 }),
            (5, Input::Presence(f("elsewhere\n"))),
            (6, Input::Prompt),
        ],
    );
    assert_eq!(
        result["checkpoints"][1]["result"]["summarize"]["prompt"]["text"],
        "a\r\nλ\u{0} "
    );
    assert_eq!(
        result["checkpoints"][6]["prompt"]["text"],
        "sys\nelsewhere\nsummary\nnew\n"
    );
}
#[test]
fn eviction_requires_exact_recorded_ack() {
    let pending = compare(limits(), pending_ops());
    let last = &pending["checkpoints"][6];
    assert_eq!(last["eviction"]["fragment"]["text"], "old\n");
    assert_eq!(last["pending"]["generation"], 2);
    for (old, new, persisted) in [(2, 2, true), (1, 1, true), (1, 2, false)] {
        let mut ops = pending_ops();
        let ack = Input::Acknowledge {
            evicted_generation: old,
            replacement_generation: new,
            persisted,
        };
        let mut sdk = Attention::new(limits(), f("sys\n"), f("here\n")).unwrap();
        for (t, i) in &ops {
            sdk.apply(*t, i.clone()).unwrap();
        }
        let before = sdk.clone();
        assert!(sdk.apply(7, ack.clone()).is_err());
        assert_eq!(sdk, before);
        ops.push((7, ack));
        rejects(&serde_json::to_vec(&recording(&limits(), &ops)).unwrap());
    }
    let mut ops = pending_ops();
    ops.push((
        7,
        Input::Acknowledge {
            evicted_generation: 1,
            replacement_generation: 2,
            persisted: true,
        },
    ));
    let result = compare(limits(), ops);
    assert!(result["checkpoints"][7]["pending"].is_null());
    assert_eq!(result["checkpoints"][7]["notes"][0]["generation"], 2);
}
#[test]
fn replay_two_hours_respects_bounds() {
    let mut ops = Vec::new();
    for second in (0..=7200).step_by(5) {
        ops.push((second * 1_000_000, event("tick\n")));
        if second % 60 == 0 {
            let generation = second / 60 + 1;
            ops.push((second * 1_000_000, Input::Begin));
            ops.push((second * 1_000_000, note(generation, "goal\n")));
            if generation > 1 {
                ops.push((
                    second * 1_000_000,
                    Input::Acknowledge {
                        evicted_generation: generation - 1,
                        replacement_generation: generation,
                        persisted: true,
                    },
                ));
            }
        }
    }
    let result = compare(limits(), ops);
    for checkpoint in result["checkpoints"].as_array().unwrap() {
        assert!(checkpoint["recent_sequences"].as_array().unwrap().len() <= 24);
        assert!(checkpoint["notes"].as_array().unwrap().len() <= 1);
        assert!(checkpoint["prompt"]["text"].as_str().unwrap().len() <= 512 + 64 + 9);
        assert!(checkpoint["prompt"]["tokens"].as_u64().unwrap() <= 512 + 64 + 2);
    }
    // TTL inclusive boundary and one microsecond beyond, using the real SDK.
    compare(
        limits(),
        vec![
            (0, event("raw")),
            (24_000_000, Input::Prompt),
            (24_000_001, Input::Prompt),
        ],
    );
}
#[test]
fn malformed_final_operation_publishes_nothing() {
    let mut value = recording(&limits(), &[(0, event("PRIVATE")), (1, Input::Prompt)]);
    value["operations"][1]["input"] = json!({"prompt":{"PRIVATE":true}});
    rejects(&serde_json::to_vec(&value).unwrap());
    rejects(br#"{"limits":{"PRIVATE":0},"limits":{}}"#);
}
#[test]
fn recorded_null_and_missing_remain_distinct_where_applicable() {
    // No nullable input fields/defaults: neither null nor absence may become
    // false, zero, an empty string, or a default operation/configuration.
    let original = recording(&limits(), &[(0, event("PRIVATE"))]);
    for field in ["completed", "fragment"] {
        let mut missing = original.clone();
        missing["operations"][0]["input"]["event"]
            .as_object_mut()
            .unwrap()
            .remove(field);
        rejects(&serde_json::to_vec(&missing).unwrap());
        let mut null = original.clone();
        null["operations"][0]["input"]["event"][field] = Value::Null;
        rejects(&serde_json::to_vec(&null).unwrap());
    }
    let actual = compare(limits(), vec![(0, event("null"))]);
    assert!(actual["checkpoints"][0].get("pending").unwrap().is_null());
    assert!(actual["checkpoints"][0].get("eviction").unwrap().is_null());
    assert_eq!(
        actual["checkpoints"][0]["prompt"]["text"],
        "sys\nhere\nnull"
    );
}
#[test]
fn input_files_unchanged() {
    for bytes in [
        serde_json::to_vec(&recording(&limits(), &pending_ops())).unwrap(),
        b"PRIVATE invalid".to_vec(),
    ] {
        let fixture = Fixture::new(&bytes);
        let before = std::fs::metadata(&fixture.file).unwrap();
        fixture.run();
        assert_eq!(std::fs::read(&fixture.file).unwrap(), bytes);
        assert_eq!(
            std::fs::metadata(&fixture.file)
                .unwrap()
                .modified()
                .unwrap(),
            before.modified().unwrap()
        );
        assert_eq!(std::fs::read_dir(&fixture.dir).unwrap().count(), 1);
    }
}
#[test]
fn positional_arrays_are_not_recorded_objects() {
    let original = recording(&limits(), &[(0, event("PRIVATE")), (1, Input::Prompt)]);
    rejects(
        &serde_json::to_vec(&json!([
            original["limits"],
            original["system"],
            original["presence"],
            original["operations"]
        ]))
        .unwrap(),
    );
    for pointer in [
        "/limits",
        "/system",
        "/presence",
        "/operations/0",
        "/operations/0/input/event",
        "/operations/0/input/event/fragment",
        "/operations/1/input/prompt",
    ] {
        let mut value = original.clone();
        *value.pointer_mut(pointer).unwrap() = json!([]);
        rejects(&serde_json::to_vec(&value).unwrap());
    }
    let mut value = original.clone();
    value["system"] = json!(["PRIVATE", 1]);
    rejects(&serde_json::to_vec(&value).unwrap());
    value = original;
    value["operations"][0] = json!([0, value["operations"][0]["input"]]);
    rejects(&serde_json::to_vec(&value).unwrap());
}
#[test]
fn strict_schema_clocks_and_budgets() {
    let bytes = serde_json::to_string(&recording(
        &limits(),
        &[(1, event("PRIVATE")), (2, Input::Prompt)],
    ))
    .unwrap();
    for (from, to) in [
        ("\"tokens\":1", "\"tokens\":1,\"tokens\":2"),
        ("\"tokens\":1", "\"tokens\":18446744073709551616"),
        ("\"tokens\":1", "\"tokens\":1.0"),
        ("\"logical_us\":2", "\"logical_us\":0"),
        ("\"recent_max\":24", "\"recent_max\":0"),
        ("\"recent_bytes\":512", "\"recent_bytes\":1"),
        ("\"completed\":true", "\"completed\":true,\"extra\":false"),
        ("\"prompt\":{}", "\"prompt\":{},\"begin\":{}"),
    ] {
        assert!(bytes.contains(from), "{from}");
        rejects(bytes.replace(from, to).as_bytes());
    }
    let mut v = config(
        &limits(),
        vec![json!({"logical_us":0,"input":{"prompt":{}}}); 8193],
    );
    rejects(&serde_json::to_vec(&v).unwrap());
    v["operations"] = json!([]);
    v["system"]["text"] = json!("PRIVATE".repeat(700_000));
    rejects(&serde_json::to_vec(&v).unwrap());
    // Bounded output fails atomically even after many valid checkpoints.
    let mut l = limits();
    l.recent_max = 256;
    l.recent_bytes = 32768;
    let mut ops = vec![(0, event(&"x".repeat(8192))); 4];
    ops.extend(vec![(0, Input::Prompt); 600]);
    rejects(&serde_json::to_vec(&recording(&l, &ops)).unwrap());
}
