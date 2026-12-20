//! Black-box acceptance of the automatically discovered standalone executable.
use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

static SERIAL: AtomicUsize = AtomicUsize::new(0);
struct Fixture(PathBuf);
impl Fixture {
    fn new(bytes: &[u8]) -> Self {
        let path = std::env::temp_dir().join(format!(
            "coglet-retention-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        std::io::Write::write_all(&mut file, bytes).unwrap();
        Self(path)
    }
    fn run(&self) -> Output {
        Command::new(env!("CARGO_BIN_EXE_coglet-retention"))
            .arg(&self.0)
            .output()
            .unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_file(&self.0).unwrap();
    }
}
fn row(id: &str, kind: &str, weight: f64, last_use: f64, pinned: bool) -> Value {
    json!({"id":id,"kind":kind,"weight":weight,"last_use":last_use,"pinned":pinned})
}
fn input(now: f64, page_size: usize, records: Vec<Value>) -> Value {
    json!({"now":now,"page_size":page_size,"records":records})
}
fn run(value: Value) -> Value {
    let fixture = Fixture::new(&serde_json::to_vec(&value).unwrap());
    let result = fixture.run();
    assert!(result.status.success(), "{:?}", result.stderr);
    assert!(result.stderr.is_empty());
    serde_json::from_slice(&result.stdout).unwrap()
}
fn refuse(bytes: &[u8], diagnostic: &str) {
    let fixture = Fixture::new(bytes);
    let result = fixture.run();
    assert!(!result.status.success());
    assert!(result.stdout.is_empty(), "no partial stdout on refusal");
    assert_eq!(result.stderr, format!("{diagnostic}\n").as_bytes());
    assert_eq!(fs::read(&fixture.0).unwrap(), bytes, "input unchanged");
}
fn refuse_value(value: Value, diagnostic: &str) {
    refuse(&serde_json::to_vec(&value).unwrap(), diagnostic);
}

#[test]
fn initialization_pins_pagination_and_same_platform_replay() {
    let bytes = serde_json::to_vec(&input(
        100.0,
        1,
        vec![
            row("z", "episode", 1.0, 0.0, true),
            row("b", "fact", 1.0, 0.0, false),
            row("a", "episode", 1.0, 0.0, false),
        ],
    ))
    .unwrap();
    let fixture = Fixture::new(&bytes);
    let first = fixture.run();
    let second = fixture.run();
    assert!(first.status.success());
    assert_eq!(first.stdout, second.stdout);
    assert_eq!(first.stderr, second.stderr);
    assert_eq!(fs::read(&fixture.0).unwrap(), bytes);
    let result: Value = serde_json::from_slice(&first.stdout).unwrap();
    let evidence = result["records"].as_array().unwrap();
    assert_eq!(
        evidence
            .iter()
            .map(|r| r["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["a", "b", "z"]
    );
    assert_eq!(evidence[0]["stability"], 1.0);
    assert_eq!(evidence[1]["stability"], 4.0);
    assert_eq!(evidence[2]["retention"], 1.0);
    assert!(evidence[0]["retention"].as_f64().unwrap() < 0.25);
    assert!(evidence[1]["retention"].as_f64().unwrap() > 0.25);
    assert_eq!(result["faded_threshold"], 0.25);
    assert_eq!(
        result["pages"],
        json!([
            {"ids":["a"],"examined":1,"next_after":"a"},
            {"ids":[],"examined":1,"next_after":"b"},
            {"ids":[],"examined":1,"next_after":null}
        ])
    );
}

#[test]
fn threshold_equality_is_not_faded() {
    // Rounded inverse of the shipped coefficient evaluates the base to exactly 16.
    let result = run(input(
        15.0 / (19.0 / 81.0),
        2,
        vec![
            row("equal", "episode", 1.0, 0.0, false),
            row("below", "episode", 0.5, 0.0, false),
        ],
    ));
    assert_eq!(result["records"][1]["retention"], 0.25);
    assert_eq!(result["pages"][0]["ids"], json!(["below"]));
}

#[test]
fn exact_and_over_record_id_and_page_bounds() {
    let long_id = "é".repeat(64); // byte, not character bound
    let mut rows = vec![row(&long_id, "fact", 1.0, 0.0, false)];
    rows.extend((1..4096).map(|i| row(&format!("r{i:04}"), "episode", 1.0, 0.0, false)));
    let result = run(input(0.0, 4096, rows.clone()));
    assert_eq!(result["records"].as_array().unwrap().len(), 4096);
    assert_eq!(result["pages"][0]["examined"], 4096);
    rows.push(row("extra", "episode", 1.0, 0.0, false));
    refuse_value(input(0.0, 4096, rows), "retention: record limit");
    refuse_value(
        input(0.0, 1, vec![row(&(long_id + "x"), "fact", 1.0, 0.0, false)]),
        "retention: invalid records",
    );
    for size in [0, 4097] {
        refuse_value(input(0.0, size, vec![]), "retention: invalid sweep");
    }
    let empty = run(input(0.0, 4096, vec![]));
    assert_eq!(
        empty["pages"],
        json!([{"ids":[],"examined":0,"next_after":null}])
    );
}

#[test]
fn input_byte_limit_is_inclusive_and_precedes_decode() {
    let mut bytes = serde_json::to_vec(&input(0.0, 1, vec![])).unwrap();
    bytes.resize(1024 * 1024, b' ');
    assert!(Fixture::new(&bytes).run().status.success());
    bytes.push(b' ');
    refuse(&bytes, "retention: input limit");
}

#[test]
fn rejects_malformed_duplicate_unknown_utf8_and_trailing_data_atomically() {
    for bytes in [
        br#"{"now":0,"now":1,"page_size":1,"records":[]}"#.as_slice(),
        br#"[0,1,[]]"#,
        br#"{"now":0,"page_size":1,"records":[{"id":"x","kind":{"episode":null},"weight":1,"last_use":0,"pinned":false}]}"#,
        br#"{"now":0,"page_size":1,"records":[{"id":"x","kind":{"fact":null},"weight":1,"last_use":0,"pinned":false}]}"#,
        br#"{"now":0,"page_size":1,"records":[["x","fact",1,0,false]]}"#,
        br#"{"now":0,"page_size":1,"records":[],"secret":"payload"}"#,
        br#"{"now":0,"page_size":1,"records":[{"id":"x","id":"y","kind":"fact","weight":1,"last_use":0,"pinned":false}]}"#,
        br#"{"now":0,"page_size":1,"records":[{"id":"x","kind":"fact","weight":1,"last_use":0,"pinned":false,"text":"payload"}]}"#,
        br#"{"now":0,"page_size":1,"records":[{"id":"x","kind":"other","weight":1,"last_use":0,"pinned":false}]}"#,
        br#"{"now":1e999,"page_size":1,"records":[]}"#,
        br#"{"now":0,"page_size":18446744073709551616,"records":[]}"#,
        br#"{"now":0,"page_size":1,"records":[]} {}"#,
        br#"{"now":0,"page_size":1,"records":[]"#,
        br#"{"now":0,"records":[]}"#,
        b"\xff",
    ] {
        refuse(bytes, "retention: invalid input");
    }
    let duplicate = row("payload", "fact", 1.0, 0.0, false);
    refuse_value(
        input(0.0, 1, vec![duplicate.clone(), duplicate]),
        "retention: invalid records",
    );
}

#[test]
fn invalid_numbers_regression_overflow_and_late_failure_are_atomic() {
    for pinned in [false, true] {
        refuse_value(
            input(1.0, 1, vec![row("secret", "episode", 1.0, 2.0, pinned)]),
            "retention: invalid retention",
        );
    }
    for weight in [0.0, -1.0] {
        refuse_value(
            input(0.0, 1, vec![row("x", "episode", weight, 0.0, false)]),
            "retention: invalid records",
        );
    }
    refuse_value(
        input(0.0, 1, vec![row("x", "episode", 1.0, -1.0, false)]),
        "retention: invalid records",
    );
    refuse_value(input(-1.0, 1, vec![]), "retention: invalid sweep");
    refuse_value(
        input(0.0, 1, vec![row("x", "fact", f64::MAX, 0.0, false)]),
        "retention: invalid records",
    );
    // Largest episode weight is supported; fact scaling overflows above MAX/4.
    run(input(
        0.0,
        1,
        vec![row("x", "episode", f64::MAX, 0.0, false)],
    ));
    run(input(
        0.0,
        1,
        vec![row("x", "fact", f64::MAX / 4.0, 0.0, false)],
    ));
    refuse_value(
        input(
            f64::MAX,
            1,
            vec![
                row("a", "episode", 1.0, 0.0, false),
                row("z", "episode", f64::MIN_POSITIVE, 0.0, false),
            ],
        ),
        "retention: invalid retention",
    );
    // Pinning returns one even for an otherwise overflowing elapsed/stability.
    let result = run(input(
        f64::MAX,
        1,
        vec![row("x", "episode", f64::MIN_POSITIVE, 0.0, true)],
    ));
    assert_eq!(result["records"][0]["retention"], 1.0);
    for id in ["", "private\nvalue"] {
        refuse_value(
            input(0.0, 1, vec![row(id, "fact", 1.0, 0.0, false)]),
            "retention: invalid records",
        );
    }
}

#[test]
fn fixed_usage_and_io_diagnostics() {
    let binary = env!("CARGO_BIN_EXE_coglet-retention");
    for args in [vec![], vec!["secret", "secret"]] {
        let result = Command::new(binary).args(args).output().unwrap();
        assert!(!result.status.success());
        assert!(result.stdout.is_empty());
        assert_eq!(
            result.stderr,
            b"retention: usage: coglet-retention INPUT.json\n"
        );
    }
    let fixture = Fixture::new(b"");
    let missing = fixture.0.join("not-a-file");
    let result = Command::new(binary).arg(missing).output().unwrap();
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    assert_eq!(result.stderr, b"retention: input unavailable\n");
}
