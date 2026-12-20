use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};

fn binary() -> &'static PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        // Cargo may relocate executables into its build directory. Use its
        // artifact receipt rather than guessing from the test executable path.
        let out = Command::new(env!("CARGO"))
            .args([
                "build",
                "--locked",
                "-p",
                "coglet-llm",
                "--example",
                "think_queue_replay",
                "--message-format=json",
            ])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output()
            .expect("build example");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .filter_map(|line| {
                let v: Value = serde_json::from_str(line).ok()?;
                (v["reason"] == "compiler-artifact" && v["target"]["name"] == "think_queue_replay")
                    .then(|| v["executable"].as_str().map(PathBuf::from))
                    .flatten()
            })
            .next()
            .expect("example executable receipt")
    })
}
struct Input(PathBuf);
impl Input {
    fn new(bytes: &[u8]) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "think-replay-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("recording.json");
        fs::write(&path, bytes).unwrap();
        Self(path)
    }
}
impl Drop for Input {
    fn drop(&mut self) {
        fs::remove_dir_all(self.0.parent().unwrap()).unwrap();
    }
}
fn run(input: &Value) -> Output {
    raw(&serde_json::to_vec(input).unwrap())
}
fn raw(bytes: &[u8]) -> Output {
    let input = Input::new(bytes);
    Command::new(binary()).arg(&input.0).output().unwrap()
}
fn report(input: &Value) -> Value {
    let out = run(input);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.stderr.is_empty());
    serde_json::from_slice(&out.stdout).unwrap()
}
fn reject(input: &Value) {
    let out = run(input);
    assert!(!out.status.success());
    assert!(out.stdout.is_empty(), "must not publish partial report");
    assert!(!out.stderr.is_empty());
}
fn recording(slots: usize, records: Vec<Value>) -> Value {
    json!({"version": 1, "config": {
        "max_queue": 100, "routes": {"a": slots}, "batch_wait_ms": 10,
        "epsilon": 0.1, "rethink_interval_ms": 100, "recency_floor": 0.51
    }, "records": records})
}
fn submit(at: u64, id: &str, coglet: &str, score: f64, rank: u64) -> Value {
    json!({"at_ms": at, "op": "submit", "id": id, "coglet": coglet,
        "route": "a", "score": score, "rank": rank, "why": "watch"})
}
fn poll(at: u64) -> Value {
    json!({"at_ms": at, "op": "poll"})
}
fn complete(at: u64, id: &str) -> Value {
    json!({"at_ms": at, "op": "complete", "id": id})
}
fn cancel(at: u64, id: &str) -> Value {
    json!({"at_ms": at, "op": "cancel", "id": id})
}
fn starts(v: &Value, index: usize) -> &Vec<Value> {
    v["events"][index]["starts"].as_array().unwrap()
}

#[test]
fn fifty_coglets_preserve_score_and_recency_order() {
    let mut records = vec![
        submit(0, "warmup", "c00", 1.0, 0),
        poll(0),
        complete(1, "warmup"),
    ];
    // Submit in reverse ID order: rank must win, not arrival or lexical ID.
    for n in (0..50).rev() {
        records.push(submit(
            1,
            &format!("request-{n}"),
            &format!("c{n:02}"),
            if n < 25 { 1.0 } else { 0.6 },
            n,
        ));
    }
    records.push(poll(1));
    let input = recording(50, records);
    let output = report(&input);
    let wave = starts(&output, 53);
    let expected: Vec<String> = (1..25)
        .chain(25..50)
        .chain([0])
        .map(|n| format!("c{n:02}"))
        .collect();
    assert_eq!(
        wave.iter()
            .map(|s| s["coglet"].as_str().unwrap())
            .collect::<Vec<_>>(),
        expected.iter().map(String::as_str).collect::<Vec<_>>()
    );
    assert_eq!(wave.last().unwrap()["effective_score"], 0.51);
    assert_eq!(output["counters"]["started"], 51);
    // Byte-for-byte stable output, including float serialization and object order.
    assert_eq!(run(&input).stdout, run(&input).stdout);
}

#[test]
fn recorded_completion_releases_batch_wave() {
    let input = recording(
        2,
        vec![
            submit(0, "r1", "one", 0.9, 0),
            submit(0, "r2", "two", 0.8, 0),
            submit(0, "r3", "three", 0.7, 0),
            submit(0, "r4", "four", 0.6, 0),
            poll(0),
            complete(5, "r1"),
            poll(14),
            poll(15),
            complete(16, "r2"),
            poll(25),
            poll(26),
        ],
    );
    let out = report(&input);
    assert_eq!(starts(&out, 4).len(), 2);
    assert_eq!(out["events"][5]["next_wake_ms"], 15);
    assert!(starts(&out, 6).is_empty());
    assert_eq!(starts(&out, 7)[0]["id"], "r3");
    assert_eq!(starts(&out, 7)[0]["ticket"], 2);
    assert_eq!(starts(&out, 7)[0]["reason"], "batch_wait");
    assert!(starts(&out, 9).is_empty());
    assert_eq!(starts(&out, 10)[0]["id"], "r4");
    assert_eq!(out["counters"]["completed"], 2);
    assert_eq!(out["counters"]["running"], 2);
}

#[test]
fn wait_quantiles_are_grouped_by_route_and_reason() {
    let mut a = submit(0, "a", "a", 1.0, 0);
    a["why"] = json!("plan");
    let mut b = submit(0, "b", "b", 1.0, 0);
    b["route"] = json!("b");
    let mut input = recording(
        2,
        vec![
            a,
            b,
            submit(0, "c", "c", 1.0, 0),
            poll(4),
            complete(5, "a"),
            complete(5, "b"),
            complete(5, "c"),
            submit(6, "d", "d", 1.0, 0),
            poll(14),
        ],
    );
    input["config"]["routes"]["b"] = json!(1);
    let out = report(&input);
    assert_eq!(
        out["wait_quantiles"],
        json!([
            {"route":"a","why":"plan","samples":1,"p50_ms":4,"p99_ms":4},
            {"route":"a","why":"watch","samples":2,"p50_ms":4,"p99_ms":8},
            {"route":"b","why":"watch","samples":1,"p50_ms":4,"p99_ms":4}
        ])
    );
    assert_eq!(
        out["wait_telemetry"],
        json!({"dropped_keys":0,"evicted_samples":0})
    );
}

#[test]
fn regressed_clock_or_unknown_completion_emits_no_report() {
    reject(&recording(1, vec![submit(5, "a", "a", 1.0, 0), poll(4)]));
    reject(&recording(
        1,
        vec![submit(0, "a", "a", 1.0, 0), poll(0), complete(1, "unknown")],
    ));
    reject(&recording(
        1,
        vec![submit(0, "a", "a", 1.0, 0), complete(1, "a")],
    ));
    reject(&recording(
        1,
        vec![
            submit(0, "a", "a", 1.0, 0),
            poll(0),
            complete(1, "a"),
            complete(2, "a"),
        ],
    ));
}

#[test]
fn cancellation_drop_and_ticket_mapping_survive_coglet_reuse() {
    let out = report(&recording(
        1,
        vec![
            submit(0, "dropped", "low", 0.01, 0),
            submit(0, "old", "same", 1.0, 0),
            submit(0, "queued", "other", 1.0, 0),
            poll(0),
            cancel(1, "queued"),
            cancel(2, "old"),
            submit(2, "new", "same", 1.0, 0),
            poll(2),
            complete(3, "new"),
        ],
    ));
    assert_eq!(out["events"][0]["admission"], "dropped_below_epsilon");
    assert_eq!(out["events"][4]["cancelled"], "queued");
    assert_eq!(out["events"][5]["cancelled"], "running");
    assert_eq!(starts(&out, 7)[0]["ticket"], 1);
    assert_eq!(
        out["counters"],
        json!({"submitted":4,"dropped_below_epsilon":1,"started":2,
        "completed":1,"cancelled":2,"queued":0,"running":0})
    );
    reject(&recording(
        1,
        vec![
            submit(0, "a", "a", 1.0, 0),
            poll(0),
            cancel(1, "a"),
            complete(2, "a"),
        ],
    ));
    reject(&recording(
        1,
        vec![submit(0, "a", "a", 0.0, 0), complete(1, "a")],
    ));
}

#[test]
fn malformed_schema_and_sdk_refusals_emit_no_report() {
    let valid = recording(1, vec![submit(0, "a", "a", 1.0, 0), poll(0)]);
    for (pointer, value) in [
        ("/version", json!(2)),
        ("/config/epsilon", json!(2.0)),
        ("/config/routes/a", json!(0)),
        ("/records/0/at_ms", json!(-1)),
        ("/records/0/score", json!(1.1)),
        ("/records/0/score", json!("NaN")),
        ("/records/0/route", json!("missing")),
        ("/records/0/why", json!("x".repeat(65))),
        ("/records/0/coglet", json!("bad\n")),
        ("/records/0/id", json!("")),
        ("/records/0/op", json!("dispatch")),
    ] {
        let mut bad = valid.clone();
        *bad.pointer_mut(pointer).unwrap() = value;
        reject(&bad);
    }
    let mut bad = valid.clone();
    bad["config"]["extra"] = json!(1);
    reject(&bad);
    let mut bad = valid.clone();
    bad["records"][0].as_object_mut().unwrap().remove("rank");
    reject(&bad);
    reject(&recording(
        1,
        vec![
            submit(0, "a", "same", 1.0, 0),
            submit(0, "b", "same", 1.0, 0),
        ],
    ));
    reject(&recording(
        1,
        vec![
            submit(0, "a", "a", 1.0, 0),
            poll(0),
            complete(1, "a"),
            submit(1, "a", "b", 1.0, 0),
        ],
    ));
    let mut full = recording(
        1,
        vec![submit(0, "a", "a", 1.0, 0), submit(0, "b", "b", 1.0, 0)],
    );
    full["config"]["max_queue"] = json!(1);
    reject(&full);
    for bytes in [b"{".as_slice(), b"null", b"{} {}"] {
        let out = raw(bytes);
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
    }
}

#[test]
fn byte_record_and_argument_limits_are_enforced() {
    let mut exact = serde_json::to_vec(&recording(1, vec![poll(0)])).unwrap();
    exact.resize(1_048_576, b' ');
    assert!(raw(&exact).status.success());
    exact.push(b' ');
    let out = raw(&exact);
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    assert_eq!(
        report(&recording(1, vec![poll(0); 4096]))["events"]
            .as_array()
            .unwrap()
            .len(),
        4096
    );
    reject(&recording(1, vec![poll(0); 4097]));
    reject(&recording(1, vec![]));
    for args in [vec![], vec!["missing", "extra"]] {
        let out = Command::new(binary()).args(args).output().unwrap();
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
    }
    let out = Command::new(binary())
        .arg(std::env::temp_dir())
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
}

#[test]
fn committed_fixture_is_a_working_offline_recording() {
    let input: Value = serde_json::from_slice(
        &fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/think_queue_replay.json"
        ))
        .unwrap(),
    )
    .unwrap();
    let out = report(&input);
    assert_eq!(out["mode"], "offline_think_queue_replay");
    assert_eq!(out["counters"]["completed"], 3);
    assert_eq!(out["counters"]["running"], 0);
}
