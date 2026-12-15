use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn executable() -> &'static Path {
    static EXE: OnceLock<PathBuf> = OnceLock::new();
    EXE.get_or_init(|| {
        let build = Command::new(env!("CARGO"))
            .current_dir(root())
            .args([
                "build",
                "--locked",
                "-p",
                "coglet-surface-rust",
                "--example",
                "paired_choice_export",
                "--message-format=json",
            ])
            .output()
            .unwrap();
        assert!(
            build.status.success(),
            "{}",
            String::from_utf8_lossy(&build.stderr)
        );
        String::from_utf8(build.stdout)
            .unwrap()
            .lines()
            .filter_map(|line| {
                let artifact: Value = serde_json::from_str(line).ok()?;
                if artifact["target"]["name"] == "paired_choice_export" {
                    artifact["executable"].as_str().map(PathBuf::from)
                } else {
                    None
                }
            })
            .next()
            .expect("cargo must produce the actual example executable")
    })
}

struct Fixture(PathBuf);
impl Fixture {
    fn new(bytes: &[u8]) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "paired-choice-export-{}-{}.json",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        use std::io::Write;
        f.write_all(bytes).unwrap();
        Self(path)
    }
    fn run(&self) -> Output {
        Command::new(executable()).arg(&self.0).output().unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        std::fs::remove_file(&self.0).unwrap();
    }
}

fn pair(id: &str) -> Value {
    let presentation = json!({
        "case_id": id, "input": [0, 255, 10, 128],
        "candidates": ["wait", "go"],
        "answer": {"choice": "wait", "confidence": 0,
                   "probabilities": [["go", 500000], ["wait", 500000]]}
    });
    let mut reverse = presentation.clone();
    reverse["candidates"] = json!(["go", "wait"]);
    reverse["answer"]["choice"] = json!("go");
    json!({"correct": "wait", "forward": presentation, "reverse": reverse})
}

fn successful(value: &Value) -> Vec<Value> {
    let out = Fixture::new(&serde_json::to_vec(value).unwrap()).run();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.stderr.is_empty());
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect()
}

fn refused(bytes: &[u8]) {
    let out = Fixture::new(bytes).run();
    assert!(!out.status.success());
    assert!(
        out.stdout.is_empty(),
        "invalid batch must have empty stdout"
    );
    assert_eq!(out.stderr, b"paired_choice_export: refused\n");
}

#[test]
fn actual_export_feeds_existing_reporter() {
    let first = pair("case-1");
    let mut second = pair("case-2");
    second["reverse"]["answer"]["choice"] = json!("wait");
    let fixture = Fixture::new(&serde_json::to_vec(&json!([first, second])).unwrap());
    let mut export = Command::new(executable())
        .arg(&fixture.0)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let report = Command::new("python3")
        .current_dir(root())
        .args(["-B", "-m", "tools.offline", "decision", "eval", "-"])
        .stdin(Stdio::from(export.stdout.take().unwrap()))
        .output()
        .unwrap();
    let exported = export.wait_with_output().unwrap();
    assert!(exported.status.success());
    assert!(exported.stderr.is_empty());
    assert!(
        report.status.success(),
        "{}",
        String::from_utf8_lossy(&report.stderr)
    );
    let result: Value = serde_json::from_slice(&report.stdout).unwrap();
    assert_eq!(
        result["summary"],
        json!({
            "records":4, "cases":2, "complete_pairs":2, "forward_records":2,
            "reverse_records":2, "worse_correct_cases":1, "worse_accuracy":0.5, "disagreements":1
        })
    );
}

#[test]
fn reordered_menu_preserves_choice_identity() {
    let rows = successful(&json!([pair("case-1")]));
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["choice"], "wait");
    assert_eq!(rows[1]["choice"], "go");
    assert_eq!(rows[0]["candidates"], json!(["wait", "go"]));
    assert_eq!(rows[1]["candidates"], json!(["go", "wait"]));
    // Tied distributions and confidence zero do not trigger fallback/argmax.
    for row in rows {
        assert_eq!(row.as_object().unwrap().len(), 5);
        assert!(row.get("input").is_none());
        assert!(row.get("answer").is_none());
    }
    let mut p = pair("unicode");
    p["forward"]["candidates"] = json!(["é", "e\u{301}"]);
    p["reverse"]["candidates"] = json!(["e\u{301}", "é"]);
    p["correct"] = json!("é");
    for side in ["forward", "reverse"] {
        p[side]["answer"]["choice"] = json!("e\u{301}");
        p[side]["answer"]["probabilities"] = json!([["é", 500000], ["e\u{301}", 500000]]);
    }
    let rows = successful(&json!([p]));
    assert_eq!(rows[0]["correct"], "é");
    assert_eq!(rows[0]["choice"], "e\u{301}");
}

#[test]
fn mismatched_case_input_or_menu_refuses() {
    for (field, value) in [
        ("case_id", json!("other")),
        ("input", json!([0, 255, 10, 129])),
        ("candidates", json!(["wait", "go"])),
        ("candidates", json!(["go", "absent"])),
    ] {
        let mut p = pair("case-1");
        p["reverse"][field] = value;
        refused(&serde_json::to_vec(&json!([p])).unwrap());
    }
}

#[test]
fn invalid_last_pair_has_empty_stdout() {
    for answer in [
        json!({"choice":"go", "confidence":1000001, "probabilities":[["wait",500000],["go",500000]]}),
        json!({"choice":"absent", "confidence":0, "probabilities":[["wait",500000],["go",500000]]}),
        json!({"choice":"go", "confidence":0, "probabilities":[["wait",1000000]]}),
        json!({"choice":"go", "confidence":0, "probabilities":[["wait",499999],["go",500000]]}),
        json!({"choice":"go", "confidence":0, "probabilities":[["go",500000],["go",500000]]}),
        json!("backend failed"),
    ] {
        let mut last = pair("last");
        last["reverse"]["answer"] = answer;
        refused(&serde_json::to_vec(&json!([pair("first"), last])).unwrap());
    }
    refused(&serde_json::to_vec(&json!([pair("same"), pair("same")])).unwrap());
}

#[test]
fn bounds_and_duplicate_fields_refuse() {
    refused(b"[]");
    refused(&vec![b' '; 4 * 1024 * 1024 + 1]);
    refused(&serde_json::to_vec(&vec![pair("x"); 5001]).unwrap());
    let source = serde_json::to_string(&json!([pair("x")])).unwrap();
    for field in [
        "confidence",
        "choice",
        "case_id",
        "input",
        "candidates",
        "answer",
        "correct",
        "probabilities",
        "forward",
        "reverse",
    ] {
        let value = match field {
            "confidence" => "0",
            "input" | "candidates" | "probabilities" => "[]",
            "answer" | "forward" | "reverse" => "{}",
            _ => "\"private sentinel\"",
        };
        let bad = source.replacen(
            &format!("\"{field}\":"),
            &format!("\"{field}\":{value},\"{field}\":"),
            1,
        );
        refused(bad.as_bytes());
    }
    for missing in ["confidence", "choice", "probabilities"] {
        let mut p = pair("x");
        p["reverse"]["answer"]
            .as_object_mut()
            .unwrap()
            .remove(missing);
        refused(&serde_json::to_vec(&json!([p])).unwrap());
    }
    for raw in [
        "-1",
        "0.5",
        "NaN",
        "Infinity",
        "1e999",
        "4294967296",
        "null",
    ] {
        refused(
            source
                .replacen("\"confidence\":0", &format!("\"confidence\":{raw}"), 1)
                .as_bytes(),
        );
    }
    let mut p = pair("x");
    p["forward"]["private_context"] = json!("must not echo");
    refused(&serde_json::to_vec(&json!([p])).unwrap());
    for size in [0, 1, 256] {
        let mut p = pair("x");
        p["forward"]["candidates"] = json!(vec!["x"; size]);
        refused(&serde_json::to_vec(&json!([p])).unwrap());
    }
    refused(format!("{}0", source).as_bytes());
    refused(format!("{}0{}", "[".repeat(129), "]".repeat(129)).as_bytes());
    let fixture = Fixture::new(source.as_bytes());
    for args in [vec![], vec![fixture.0.as_os_str(), fixture.0.as_os_str()]] {
        let out = Command::new(executable()).args(args).output().unwrap();
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
    }
}

#[test]
fn positional_objects_refuse() {
    let p = pair("case-1");
    let mut bad = p.clone();
    bad["reverse"]["answer"] = json!(["go", 0, [["wait", 500000], ["go", 500000]]]);
    refused(&serde_json::to_vec(&json!([bad])).unwrap());
    let r = &p["reverse"];
    let mut bad = p.clone();
    bad["reverse"] = json!([r["case_id"], r["input"], r["candidates"], r["answer"]]);
    refused(&serde_json::to_vec(&json!([bad])).unwrap());
    refused(&serde_json::to_vec(&json!([[p["correct"], p["forward"], p["reverse"]]])).unwrap());
}

#[cfg(unix)]
#[test]
fn fifo_refuses_without_waiting_for_writer() {
    use std::os::unix::ffi::OsStrExt;
    use std::time::{Duration, Instant};
    let fixture = Fixture::new(b"");
    std::fs::remove_file(&fixture.0).unwrap();
    let path = std::ffi::CString::new(fixture.0.as_os_str().as_bytes()).unwrap();
    // SAFETY: the NUL-terminated path remains live for the call.
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    let mut child = Command::new(executable())
        .arg(&fixture.0)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("exporter blocked opening FIFO");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let out = child.wait_with_output().unwrap();
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    assert_eq!(out.stderr, b"paired_choice_export: refused\n");
}

#[test]
fn input_unchanged() {
    let bytes = serde_json::to_vec_pretty(&json!([pair("case-1")])).unwrap();
    let fixture = Fixture::new(&bytes);
    let first = fixture.run();
    assert!(first.status.success());
    assert_eq!(std::fs::read(&fixture.0).unwrap(), bytes);
    assert_eq!(first.stdout, fixture.run().stdout);
    let mut bad = pair("bad");
    bad["correct"] = json!("unoffered");
    let bytes = serde_json::to_vec(&json!([bad])).unwrap();
    let fixture = Fixture::new(&bytes);
    assert!(!fixture.run().status.success());
    assert_eq!(std::fs::read(&fixture.0).unwrap(), bytes);
}
