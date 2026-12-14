//! Durable per-coglet ordered logical `/logs` stream (hub protocol `manage.tail_log`).
use coglet_runtime::{Engine, EngineReport, LogAppend, Runtime, RuntimeService, StepHost};
use serde_json::{Value, json};
use std::path::Path;

fn log_case() -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
    cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "log")
        .unwrap()["steps"][0]["send"]
        .clone()
}

enum Op {
    /// Append bytes to a /logs file through the guest filesystem seam.
    Append(&'static str, Vec<u8>),
    /// Host structured output (`log` import) appended to /logs/events.jsonl.
    Host(&'static str),
}

struct Script {
    ops: Vec<Op>,
    compute: u64,
    then_error: bool,
}
impl Script {
    fn new(ops: Vec<Op>) -> Self {
        Self {
            ops,
            compute: 10,
            then_error: false,
        }
    }
}
impl Engine for Script {
    fn execute(&mut self, _: &Value, host: &mut StepHost) -> Result<EngineReport, String> {
        for op in &self.ops {
            match op {
                Op::Append(path, bytes) => {
                    let mut file = host
                        .files
                        .files()
                        .get(*path)
                        .map(|h| hex::decode(h).unwrap())
                        .unwrap_or_default();
                    file.extend_from_slice(bytes);
                    host.guest_write(path, &file)?;
                }
                Op::Host(message) => {
                    let result = host.import_value(
                        "log",
                        &json!({"level":"info","message":message,"fields":{}}),
                    )?;
                    assert_eq!(result, 0);
                }
            }
        }
        if self.then_error {
            return Err("engine outcome unknown".into());
        }
        Ok(EngineReport {
            usage: json!({"compute":self.compute,"memory_pages":1,"wall_time_us":20,"host_bytes":0}),
            failure: None,
        })
    }
}

fn open(path: &Path, setup: &Value) -> RuntimeService {
    RuntimeService::open(path, setup, 8).unwrap()
}

fn run(service: &mut RuntimeService, setup: &Value, seq: u64, engine: &mut Script) -> Value {
    let mut event = setup["inputs"]["events"][0].clone();
    event["seq"] = json!(seq);
    event["logical_time"] = json!(10 + seq);
    service.enqueue(event).unwrap();
    let mut context = setup["inputs"].clone();
    context["logical_time"] = json!(10 + seq);
    service.run_next(&context, engine).unwrap().unwrap()
}

fn stream(service: &RuntimeService) -> Vec<u8> {
    service.read_log(0, 1 << 40).unwrap()
}

fn entries(service: &RuntimeService) -> Vec<Value> {
    let raw = stream(service);
    assert!(raw.is_empty() || raw.ends_with(b"\n"));
    raw.split_inclusive(|b| *b == b'\n')
        .map(|line| {
            let value: Value = serde_json::from_slice(&line[..line.len() - 1]).unwrap();
            // Canonical: compact, sorted keys, unescaped Unicode, one LF.
            assert_eq!(serde_json::to_vec(&value).unwrap(), line[..line.len() - 1]);
            value
        })
        .collect()
}

fn entry(path: &str, offset: u64, bytes: &[u8]) -> Value {
    json!({"file_offset":offset,"hex":hex::encode(bytes),"path":path})
}

#[test]
fn ordered_stream_spans_files_and_host_output_survives_restart_without_reassigning_offsets() {
    let dir = tempfile::tempdir().unwrap();
    let wal = dir.path().join("runtime.wal");
    let setup = log_case();
    let mut service = open(&wal, &setup);
    assert_eq!(service.log_highwater(), 0);
    let uni = "/logs/日本 語/é à.log";
    // Deliberately NOT sorted by path or by directory enumeration order.
    run(
        &mut service,
        &setup,
        0,
        &mut Script::new(vec![
            Op::Append("/logs/stdout", b"out1".to_vec()),
            Op::Append("/logs/stderr", b"err1".to_vec()),
            Op::Host("wake"),
            Op::Append(uni, "héllo".as_bytes().to_vec()),
            Op::Append("/logs/stdout", b"out2".to_vec()),
            Op::Append("/logs/a-last", b"z".to_vec()),
        ]),
    );
    let host_line = br#"{"fields":{},"level":"info","message":"wake"}"#.to_vec();
    let mut host_line_lf = host_line.clone();
    host_line_lf.push(b'\n');
    let expected = vec![
        entry("/logs/stdout", 0, b"out1"),
        entry("/logs/stderr", 0, b"err1"),
        entry("/logs/events.jsonl", 0, &host_line_lf),
        entry(uni, 0, "héllo".as_bytes()),
        entry("/logs/stdout", 4, b"out2"),
        entry("/logs/a-last", 0, b"z"),
    ];
    assert_eq!(entries(&service), expected);
    // Unicode is not escaped inside the stream bytes.
    assert!(
        std::str::from_utf8(&stream(&service))
            .unwrap()
            .contains(&format!("\"path\":\"{uni}\""))
    );
    let first = stream(&service);
    assert_eq!(service.log_highwater(), first.len() as u64);
    assert_eq!(
        service.log_paths(),
        [
            "/logs/a-last",
            "/logs/events.jsonl",
            "/logs/stderr",
            "/logs/stdout",
            uni
        ]
        .into_iter()
        .map(String::from)
        .collect()
    );
    drop(service);

    // Restart: same bytes, same highwater; new appends continue after it.
    let mut service = open(&wal, &setup);
    assert_eq!(stream(&service), first);
    run(
        &mut service,
        &setup,
        1,
        &mut Script::new(vec![
            Op::Append("/logs/stderr", b"E".to_vec()),
            Op::Append("/logs/stdout", b"O".to_vec()),
        ]),
    );
    let second = stream(&service);
    assert!(
        second.starts_with(&first),
        "history must never be rewritten"
    );
    let all = entries(&service);
    assert_eq!(all.len(), 8);
    assert_eq!(all[6], entry("/logs/stderr", 4, b"E"));
    assert_eq!(all[7], entry("/logs/stdout", 8, b"O"));
    // Offset-bounded reads and highwater edge semantics.
    let mid = first.len() as u64;
    assert_eq!(
        service.read_log(mid, 1 << 40).unwrap(),
        second[first.len()..]
    );
    assert_eq!(service.read_log(3, 5).unwrap(), second[3..8]);
    assert!(
        service
            .read_log(second.len() as u64, 10)
            .unwrap()
            .is_empty()
    );
    assert!(
        service
            .read_log(second.len() as u64 + 1, 10)
            .unwrap_err()
            .starts_with("invalid_argument")
    );
    assert!(service.read_log(u64::MAX, 1).is_err());
    drop(service);
    let service = open(&wal, &setup);
    assert_eq!(stream(&service), second);
}

#[test]
fn appends_over_32768_bytes_split_in_order_with_contiguous_offsets() {
    let dir = tempfile::tempdir().unwrap();
    let setup = log_case();
    let mut service = open(&dir.path().join("w.wal"), &setup);
    let big: Vec<u8> = (0..70000u32).map(|i| (i % 251) as u8).collect();
    run(
        &mut service,
        &setup,
        0,
        &mut Script::new(vec![
            Op::Append("/logs/stdout", big.clone()),
            Op::Append("/logs/stderr", b"x".to_vec()),
        ]),
    );
    let all = entries(&service);
    let offsets: Vec<u64> = all
        .iter()
        .map(|e| e["file_offset"].as_u64().unwrap())
        .collect();
    assert_eq!(offsets, [0, 32768, 65536, 0]);
    let mut joined = Vec::new();
    for e in &all[..3] {
        assert_eq!(e["path"], "/logs/stdout");
        let bytes = hex::decode(e["hex"].as_str().unwrap()).unwrap();
        assert!(!bytes.is_empty() && bytes.len() <= 32768);
        joined.extend(bytes);
    }
    assert_eq!(joined, big);
    // A bounded read may split a JSONL record; concatenation restores it.
    let whole = stream(&service);
    let mut stitched = Vec::new();
    let mut at = 0u64;
    while at < service.log_highwater() {
        let chunk = service.read_log(at, 32768).unwrap();
        at += chunk.len() as u64;
        stitched.extend(chunk);
    }
    assert_eq!(stitched, whole);
}

#[test]
fn failed_and_unknown_attempts_expose_no_log_entries() {
    let dir = tempfile::tempdir().unwrap();
    let wal = dir.path().join("w.wal");
    let setup = log_case();
    let mut service = open(&wal, &setup);
    // Recorded abort (budget): appends happened in the guest but never commit.
    let mut over = Script::new(vec![
        Op::Append("/logs/stdout", b"lost".to_vec()),
        Op::Host("lost"),
    ]);
    over.compute = 10_001;
    let record = run(&mut service, &setup, 0, &mut over);
    assert_eq!(record["journal"]["status"], "aborted");
    assert_eq!(service.log_highwater(), 0);
    assert!(service.log_paths().is_empty());
    // Unknown engine outcome after fence: nothing visible, before or after restart.
    let mut event = setup["inputs"]["events"][0].clone();
    event["seq"] = json!(1);
    event["logical_time"] = json!(11);
    service.enqueue(event).unwrap();
    let mut failing = Script::new(vec![Op::Append("/logs/stderr", b"lost".to_vec())]);
    failing.then_error = true;
    let mut context = setup["inputs"].clone();
    context["logical_time"] = json!(12);
    assert!(service.run_next(&context, &mut failing).is_err());
    assert_eq!(service.log_highwater(), 0);
    drop(service);
    let service = open(&wal, &setup);
    assert_eq!(service.log_highwater(), 0);
    assert!(stream(&service).is_empty());
}

#[test]
fn provisioned_log_bytes_are_a_legacy_prefix_and_never_reassigned_an_offset() {
    let dir = tempfile::tempdir().unwrap();
    let wal = dir.path().join("w.wal");
    let mut setup = log_case();
    // A provisioning that already holds log bytes the stream never saw: they
    // are legacy custody, never reassigned an offset or rewritten.
    setup["initial_files"]["/logs/stdout"] = json!(hex::encode(b"legacy"));
    let mut service = open(&wal, &setup);
    run(&mut service, &setup, 0, &mut Script::new(vec![]));
    assert_eq!(service.log_highwater(), 0);
    let raw = std::fs::read(&wal).unwrap();
    assert!(raw.windows(18).any(|w| w == b"log_stream_version"));
    run(
        &mut service,
        &setup,
        1,
        &mut Script::new(vec![Op::Append("/logs/stdout", b"new".to_vec())]),
    );
    assert_eq!(entries(&service), vec![entry("/logs/stdout", 6, b"new")]);
    drop(service);
    let service = open(&wal, &setup);
    assert_eq!(entries(&service), vec![entry("/logs/stdout", 6, b"new")]);
}

#[test]
fn tampered_or_truncated_stream_frames_fail_closed_on_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let wal = dir.path().join("w.wal");
    let setup = log_case();
    let mut service = open(&wal, &setup);
    run(
        &mut service,
        &setup,
        0,
        &mut Script::new(vec![Op::Append("/logs/stdout", b"abc".to_vec())]),
    );
    run(
        &mut service,
        &setup,
        1,
        &mut Script::new(vec![Op::Append("/logs/stdout", b"def".to_vec())]),
    );
    drop(service);
    let good = std::fs::read(&wal).unwrap();
    // Flip one hex digit inside the first persisted stream entry.
    let needle = b"\"hex\":\"";
    let at = good
        .windows(needle.len())
        .position(|w| w == needle)
        .unwrap()
        + needle.len();
    let mut tampered = good.clone();
    tampered[at] = if tampered[at] == b'6' { b'7' } else { b'6' };
    std::fs::write(&wal, &tampered).unwrap();
    assert!(RuntimeService::open(&wal, &setup, 8).is_err());
    // A torn tail frame recovers to the last complete commit: step 1's entry
    // is gone as a whole, step 0's stays.
    std::fs::write(&wal, &good[..good.len() - 7]).unwrap();
    let service = open(&wal, &setup);
    assert_eq!(entries(&service), vec![entry("/logs/stdout", 0, b"abc")]);
}

fn append(path: &str, offset: u64, bytes: &[u8]) -> LogAppend {
    LogAppend {
        path: path.into(),
        file_offset: offset,
        bytes: bytes.to_vec(),
    }
}

/// A fenced attempt (unknown outcome) plus the authenticated observation of
/// the very same step from an original worker's runtime.
fn fenced_with_observation(wal: &Path, setup: &Value, ops: Vec<Op>) -> (RuntimeService, Value) {
    let mut service = open(wal, setup);
    service
        .enqueue(setup["inputs"]["events"][0].clone())
        .unwrap();
    let mut failing = Script::new(vec![Op::Append("/logs/ignored", b"gone".to_vec())]);
    failing.then_error = true;
    assert!(service.run_next(&setup["inputs"], &mut failing).is_err());
    assert_eq!(service.queued(), 1);
    drop(service);
    let service = open(wal, setup);
    let observed = Runtime::from_fixture(setup)
        .unwrap()
        .step(&setup["inputs"], &mut Script::new(ops))
        .unwrap();
    (service, observed["journal"].clone())
}

#[test]
fn recover_attempt_with_logs_byte_validates_order_against_derived_output() {
    let dir = tempfile::tempdir().unwrap();
    let wal = dir.path().join("w.wal");
    let setup = log_case();
    let (mut service, record) = fenced_with_observation(
        &wal,
        &setup,
        vec![
            Op::Append("/logs/stdout", b"AB".to_vec()),
            Op::Append("/logs/stderr", b"E".to_vec()),
            Op::Append("/logs/stdout", b"C".to_vec()),
        ],
    );
    // Record-only recovery of a step that grew /logs fabricates nothing: refused.
    let error = service.recover_attempt(&record).unwrap_err();
    assert!(error.contains("does not account"), "{error}");
    for bad in [
        // Same length, wrong bytes.
        vec![
            append("/logs/stdout", 0, b"XB"),
            append("/logs/stderr", 0, b"E"),
            append("/logs/stdout", 2, b"C"),
        ],
        // Wrong file offset.
        vec![
            append("/logs/stdout", 1, b"AB"),
            append("/logs/stderr", 0, b"E"),
            append("/logs/stdout", 3, b"C"),
        ],
        // Missing entry.
        vec![
            append("/logs/stdout", 0, b"AB"),
            append("/logs/stderr", 0, b"E"),
        ],
        // An extra file nobody wrote.
        vec![
            append("/logs/stdout", 0, b"AB"),
            append("/logs/stderr", 0, b"E"),
            append("/logs/stdout", 2, b"C"),
            append("/logs/other", 0, b"?"),
        ],
    ] {
        assert!(service.recover_attempt_with_logs(&record, &bad).is_err());
        assert_eq!(service.queued(), 1, "failed recovery keeps the fence");
        assert_eq!(service.log_highwater(), 0);
    }
    service
        .recover_attempt_with_logs(
            &record,
            &[
                append("/logs/stdout", 0, b"AB"),
                append("/logs/stderr", 0, b"E"),
                append("/logs/stdout", 2, b"C"),
            ],
        )
        .unwrap();
    assert_eq!(service.queued(), 0);
    let expected = vec![
        entry("/logs/stdout", 0, b"AB"),
        entry("/logs/stderr", 0, b"E"),
        entry("/logs/stdout", 2, b"C"),
    ];
    assert_eq!(entries(&service), expected);
    drop(service);
    assert_eq!(entries(&open(&wal, &setup)), expected);
}

#[test]
fn recover_attempt_without_log_growth_stays_record_only() {
    let dir = tempfile::tempdir().unwrap();
    let wal = dir.path().join("w.wal");
    let setup = log_case();
    let (mut service, record) = fenced_with_observation(&wal, &setup, vec![]);
    // Logs for a step that wrote none are unexplained entries.
    assert!(
        service
            .recover_attempt_with_logs(&record, &[append("/logs/stdout", 0, b"x")])
            .is_err()
    );
    assert_eq!(service.queued(), 1);
    service.recover_attempt(&record).unwrap();
    assert_eq!(service.queued(), 0);
    assert_eq!(service.log_highwater(), 0);
    drop(service);
    assert_eq!(open(&wal, &setup).log_highwater(), 0);
}
