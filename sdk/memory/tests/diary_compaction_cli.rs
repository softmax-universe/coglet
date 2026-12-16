//! Black-box example CLI acceptance, using only caller-owned offline recordings.
use coglet_memory::diary::{Diary, Outcome, RunCompletion, TRANSCRIPT_WINS_RULE, Trace};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::{
    OnceLock,
    atomic::{AtomicUsize, Ordering},
};

const FIXTURE: &str = include_str!("fixtures/diary_compaction.json");
static NEXT: AtomicUsize = AtomicUsize::new(0);

fn binary() -> &'static PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let root = manifest.parent().unwrap().parent().unwrap();
        let target = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| root.join("target"));
        let target = if target.is_absolute() {
            target
        } else {
            root.join(target)
        };
        let output = Command::new(env!("CARGO"))
            .current_dir(root)
            .args([
                "build",
                "--locked",
                "-p",
                "coglet-memory",
                "--example",
                "diary_compaction",
            ])
            .env("CARGO_TARGET_DIR", &target)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        target
            .join("debug/examples/diary_compaction")
            .with_extension(std::env::consts::EXE_EXTENSION)
    })
}

fn invoke_bytes(bytes: &[u8]) -> Output {
    let dir = std::env::temp_dir().join(format!(
        "diary-compaction-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("request.json");
    std::fs::write(&path, bytes).unwrap();
    let output = Command::new(binary()).arg(path).output().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    output
}

fn invoke(request: &Value) -> Output {
    invoke_bytes(&serde_json::to_vec(request).unwrap())
}

fn success(request: &Value) -> (Value, Vec<u8>) {
    let out = invoke(request);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.stderr.is_empty());
    let artifact = serde_json::from_slice(&out.stdout).unwrap();
    (artifact, out.stdout)
}

fn refuses(request: &Value) {
    let out = invoke(request);
    assert!(!out.status.success());
    assert!(out.stdout.is_empty(), "refusal emitted a partial artifact");
    assert!(!out.stderr.is_empty());
}

fn diary() -> Diary {
    let mut d = Diary::new();
    for (run, coglet, fact) in [
        ("old", "speaker", "said blue"),
        ("sibling", "builder", "built a bridge"),
    ] {
        d.record_run(&RunCompletion {
            run_id: run.into(),
            coglet: coglet.into(),
            outcome: Outcome::Completed,
            at_ms: d.len() as u64,
            facts: vec![fact.into()],
        })
        .unwrap();
    }
    d
}

fn request() -> Value {
    let mut value: Value = serde_json::from_str(FIXTURE).unwrap();
    value["diary_snapshot"] = String::from_utf8(diary().encode()).unwrap().into();
    value
}

fn replay_request(plan: &Value, artifact: &Value) -> Value {
    let mut request = plan.clone();
    request["mode"] = "replay".into();
    request["artifact"] = artifact.clone();
    request
}

#[test]
fn artifact_keeps_newest_run_whole_even_over_budget() {
    let req = request();
    let (artifact, bytes) = success(&req);
    assert_eq!(artifact["cut"], 2);
    assert_eq!(artifact["summarized_batches"], 2);
    assert_eq!(artifact["summarized_runs"], json!(["old"]));
    assert_eq!(
        artifact["retained_tail"],
        json!([
            {"run_id":"newest","seq":0,"cost":80,"text":"new run begins"},
            {"run_id":"newest","seq":1,"cost":80,"text":"new run still in flight"}
        ])
    );
    assert_eq!(artifact["retained_runs"], 1);
    assert_eq!(artifact["retained_cost"], 160);
    assert_eq!(bytes, success(&req).1, "output must be byte deterministic");
    let trace = Trace::thaw(artifact["frozen_trace"].as_str().unwrap().as_bytes()).unwrap();
    assert_eq!(trace.records().len(), 1);
    assert_eq!(trace.replay(&diary()).unwrap().len(), 1);
    assert_eq!(bytes.last(), Some(&b'\n'));
    let mut canonical =
        serde_json::to_vec(&serde_json::from_slice::<Value>(&bytes).unwrap()).unwrap();
    canonical.push(b'\n');
    // Struct serialization is canonical in declaration order, not map-key sort order.
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        serde_json::from_slice::<Value>(&canonical).unwrap()
    );
}

#[test]
fn summarizer_prompt_preserves_transcript_precedence() {
    let req = request();
    let (artifact, _) = success(&req);
    let prompt = artifact["summarizer_prompt"].as_str().unwrap();
    assert!(prompt.starts_with(TRANSCRIPT_WINS_RULE));
    assert!(prompt.contains("I finished run old in speaker: said blue. [transcript governs]"));
    assert!(prompt.contains("I finished run sibling in builder: built a bridge.\n"));
    assert!(!prompt.contains("built a bridge. [transcript governs]"));
    assert!(prompt.contains("## Transcript to summarize (authoritative)\n[run old batch 0] I actually said green\n[run old batch 1] old run ends\n"));
    assert!(!prompt.contains("new run begins"));
    assert_eq!(
        prompt,
        format!(
            "{TRANSCRIPT_WINS_RULE}\n\n## Recent cogent diary (context only)\n- [#0 t=0] I finished run old in speaker: said blue. [transcript governs]\n- [#1 t=1] I finished run sibling in builder: built a bridge.\n\n## Transcript to summarize (authoritative)\n[run old batch 0] I actually said green\n[run old batch 1] old run ends\n"
        )
    );
}

#[test]
fn frozen_boundary_replays_after_later_diary_growth() {
    let req = request();
    let (artifact, original) = success(&req);
    let mut grown = diary();
    grown
        .record_run(&RunCompletion {
            run_id: "later".into(),
            coglet: "builder".into(),
            outcome: Outcome::Completed,
            at_ms: 99,
            facts: vec!["later-only context".into()],
        })
        .unwrap();
    let mut replay = replay_request(&req, &artifact);
    replay["diary_snapshot"] = String::from_utf8(grown.encode()).unwrap().into();
    assert_eq!(success(&replay).1, original);
    // A new plan sees growth, replay does not.
    let mut fresh = req;
    fresh["diary_snapshot"] = replay["diary_snapshot"].clone();
    assert_ne!(success(&fresh).1, original);
}

#[test]
fn interleaved_runs_or_tampered_diary_emit_no_artifact() {
    let mut req = request();
    req["transcript"][2]["run_id"] = "interloper".into();
    req["transcript"][3]["run_id"] = "old".into();
    refuses(&req);
    let mut req = request();
    req["diary_snapshot"] = req["diary_snapshot"]
        .as_str()
        .unwrap()
        .replace("said blue", "said cyan")
        .into();
    refuses(&req);
    let req = request();
    let (artifact, _) = success(&req);
    let mut replay = replay_request(&req, &artifact);
    replay["diary_snapshot"] = "".into();
    refuses(&replay);
    // A valid, recomputed alternative chain also cannot satisfy the frozen range.
    let mut alternative = Diary::new();
    alternative
        .record_run(&RunCompletion {
            run_id: "old".into(),
            coglet: "speaker".into(),
            outcome: Outcome::Completed,
            at_ms: 0,
            facts: vec!["different".into()],
        })
        .unwrap();
    replay["diary_snapshot"] = String::from_utf8(alternative.encode()).unwrap().into();
    refuses(&replay);
}

#[test]
fn replay_rejects_tampered_artifact_and_transcript() {
    let req = request();
    let (artifact, _) = success(&req);
    for field in [
        "cut",
        "summarized_batches",
        "retained_runs",
        "retained_cost",
        "version",
    ] {
        let mut altered = artifact.clone();
        altered[field] = 99.into();
        refuses(&replay_request(&req, &altered));
    }
    for field in ["summarized_runs", "retained_tail"] {
        let mut altered = artifact.clone();
        altered[field] = json!([]);
        refuses(&replay_request(&req, &altered));
    }
    for field in ["summarizer_prompt", "frozen_trace"] {
        let mut altered = artifact.clone();
        altered[field] = "tampered".into();
        refuses(&replay_request(&req, &altered));
    }
    for index in [0, 3] {
        let mut replay = replay_request(&req, &artifact);
        replay["transcript"][index]["text"] = "different transcript".into();
        refuses(&replay);
    }
    let mut replay = replay_request(&req, &artifact);
    replay["step"] = 8.into();
    refuses(&replay);
    let mut replay = replay_request(&req, &artifact);
    replay["policy"]["runs_kept"] = 2.into();
    replay["policy"]["budget"] = 1000.into();
    refuses(&replay);
}

#[test]
fn empty_and_single_run_are_explicit_noops() {
    let mut req = request();
    for transcript in [
        json!([]),
        json!([{"run_id":"only","seq":0,"cost":100,"text":"one"}]),
    ] {
        req["transcript"] = transcript.clone();
        let (artifact, original) = success(&req);
        assert_eq!(artifact["cut"], 0);
        assert_eq!(artifact["summarizer_prompt"], Value::Null);
        assert_eq!(artifact["frozen_trace"], "");
        assert_eq!(artifact["retained_tail"], transcript);
        assert_eq!(success(&replay_request(&req, &artifact)).1, original);
    }
}

#[test]
fn policy_and_batch_boundary_checks() {
    let base = request();
    for (field, value) in [("runs_kept", 0), ("runs_kept", 8193), ("diary_lines", 51)] {
        let mut req = base.clone();
        req["policy"][field] = value.into();
        refuses(&req);
    }
    for id in ["", "control\n", &"x".repeat(129)] {
        let mut req = base.clone();
        req["transcript"][0]["run_id"] = id.into();
        refuses(&req);
    }
    let mut req = base.clone();
    req["transcript"][1]["seq"] = 0.into();
    refuses(&req);
    let mut req = base.clone();
    req["policy"]["diary_lines"] = 0.into();
    let (artifact, original) = success(&req);
    assert_eq!(success(&replay_request(&req, &artifact)).1, original);
    let mut req = base;
    req["policy"]["runs_kept"] = 2.into();
    req["policy"]["budget"] = 180.into();
    assert_eq!(success(&req).0["cut"], 0);
    req["policy"]["budget"] = 179.into();
    assert_eq!(success(&req).0["cut"], 2);
}

#[test]
fn byte_and_count_limits_and_malformed_input_are_atomic() {
    let base = request();
    let mut req = base.clone();
    req["transcript"][0]["text"] = "x".repeat(64 * 1024).into();
    success(&req);
    req["transcript"][0]["text"] = "x".repeat(64 * 1024 + 1).into();
    refuses(&req);
    let batch = json!({"run_id":"r","seq":0,"cost":0,"text":""});
    let mut req = base.clone();
    req["transcript"] = (0..8192)
        .map(|i| {
            let mut b = batch.clone();
            b["seq"] = i.into();
            b
        })
        .collect();
    success(&req);
    req["transcript"].as_array_mut().unwrap().push(batch);
    refuses(&req);
    let mut req = base.clone();
    req["transcript"] = (0..65)
        .map(|i| json!({"run_id":"r","seq":i,"cost":0,"text":"x".repeat(64 * 1024)}))
        .collect();
    refuses(&req);
    let mut req = base.clone();
    req["diary_snapshot"] = "x".repeat(16 * 1024 * 1024 + 1).into();
    refuses(&req);
    for bytes in [b"{".as_slice(), b"{}", b"[]", b"null", b"\xff", b"{} {}"] {
        let out = invoke_bytes(bytes);
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
    }
    let mut req = base;
    req["extra"] = true.into();
    refuses(&req);
    let out = invoke_bytes(&vec![b' '; 32 * 1024 * 1024 + 1]);
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    let out = Command::new(binary()).output().unwrap();
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
}
