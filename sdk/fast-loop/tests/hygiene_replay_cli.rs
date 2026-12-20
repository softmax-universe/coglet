use serde_json::{Value, json};
use std::{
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
        let output = Command::new(env!("CARGO"))
            .args([
                "build",
                "--locked",
                "-p",
                "coglet-fast-loop",
                "--example",
                "hygiene_replay",
                "--message-format=json",
            ])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        // Cargo may use a nonstandard artifact layout; consume its public receipt.
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .find_map(|v| {
                (v["reason"] == "compiler-artifact" && v["target"]["name"] == "hygiene_replay")
                    .then(|| v["executable"].as_str().map(PathBuf::from))
                    .flatten()
            })
            .expect("Cargo example executable receipt")
    })
}
fn raw(bytes: &[u8]) -> Output {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let path = std::env::temp_dir().join(format!(
        "hygiene-replay-{}-{}.jsonl",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::write(&path, bytes).unwrap();
    let output = Command::new(binary()).arg(&path).output().unwrap();
    std::fs::remove_file(path).unwrap();
    output
}
fn records(records: &[Value]) -> Vec<Value> {
    let input = records
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    let output = raw(input.as_bytes());
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect()
}
fn begin(budget: u64) -> Value {
    json!({"op":"begin_think","budget":budget})
}
fn tool(args: Value) -> Value {
    json!({"op":"tool_proposal","tool":"x","args":args})
}
fn chunk(s: &str) -> Value {
    json!({"op":"reply_chunk","chunk":s})
}
fn state(v: &Value) -> Value {
    json!([v["used"], v["calls"], v["history_bytes"], v["stopped"]])
}

#[test]
fn cli_duplicate_has_zero_simulated_dispatch() {
    let input = [
        begin(10000),
        tool(json!({"a":1,"b":[true,null]})),
        json!({"op":"tool_proposal","tool":"x","args":{"b":[true,null],"a":1}}),
    ];
    let rows = records(&input);
    assert_eq!(rows[1]["decision"], "admitted");
    assert_eq!(rows[2]["reason"], "duplicate_tool");
    assert_eq!(state(&rows[1]), state(&rows[2]));
    assert!(rows.iter().all(|r| r["simulated_dispatches"] == 0));
    assert_eq!(rows, records(&input));
}

#[test]
fn cli_budget_spans_repair_turns() {
    let rows = records(&[
        begin(25),
        json!({"op":"thinking_charge","units":3}),
        tool(Value::Null),
        json!({"op":"recall_count","count":0}),
        json!({"op":"thinking_charge","units":10}),
        tool(json!(1)),
        json!({"op":"thinking_charge","units":1}),
        begin(25),
        tool(json!(1)),
    ]);
    assert_eq!(rows[4]["used"], 25);
    assert_eq!(rows[3]["decision"], "found_nothing");
    for row in &rows[5..7] {
        assert_eq!(row["reason"], "budget");
        assert_eq!(state(row), state(&rows[4]));
    }
    assert_eq!(rows[8]["decision"], "admitted");
}

#[test]
fn cli_streaming_stop_latches_until_new_think() {
    let rows = records(&[
        begin(100000),
        chunk("xy"),
        chunk("xy"),
        chunk("xy"),
        chunk("other"),
        tool(Value::Null),
        json!({"op":"recall_count","count":0}),
        json!({"op":"thinking_charge","units":0}),
        begin(10000),
        chunk("ok"),
        tool(Value::Null),
    ]);
    assert_eq!(rows[2]["decision"], "continue");
    assert_eq!(rows[3]["decision"], "stop");
    for row in &rows[4..8] {
        assert_eq!(row["reason"], "stopped");
        assert_eq!(state(row), state(&rows[3]));
    }
    assert_eq!(rows[9]["decision"], "continue");
    assert_eq!(rows[10]["decision"], "admitted");
}

#[test]
fn cli_refusal_preserves_state() {
    let rows = records(&[
        begin(100000),
        tool(json!(1.0)),
        tool(json!(null)),
        json!({"op":"recall_count","count":u64::MAX}),
        chunk(&"z".repeat(4097)),
        tool(json!(null)),
        json!({"op":"thinking_charge","units":u64::MAX}),
        tool(json!(1)),
    ]);
    assert_eq!(rows[1]["reason"], "invalid_call");
    assert_eq!(state(&rows[0]), state(&rows[1]));
    for (i, reason) in [
        (3, "limit"),
        (4, "limit"),
        (5, "duplicate_tool"),
        (6, "budget"),
    ] {
        assert_eq!(rows[i]["reason"], reason);
        assert_eq!(state(&rows[2]), state(&rows[i]));
    }
    assert_eq!(rows[7]["decision"], "admitted");
    // A rejected chunk must not contaminate the accumulated reply on a later retry.
    let rows = records(&[begin(500), chunk("xy"), chunk("xyxy"), chunk("")]);
    assert_eq!(rows[2]["reason"], "budget");
    assert_eq!(state(&rows[1]), state(&rows[2]));
    assert_eq!(rows[3]["decision"], "continue");
    assert_eq!(rows[3]["stopped"], false);
}

#[test]
fn cli_malformed_tail_emits_nothing() {
    let prefix = "{\"op\":\"begin_think\",\"budget\":10000}\n";
    for tail in [
        "private malformed payload",
        "{\"op\":\"tool_proposal\",\"tool\":\"secret\"}",
        "{\"op\":\"thinking_charge\",\"units\":1,\"secret\":true}",
        "{\"op\":\"begin_think\",\"budget\":1.0}",
    ] {
        let output = raw(format!("{prefix}{tail}").as_bytes());
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert_eq!(output.stderr, b"hygiene_replay: invalid_record\n");
    }
    assert!(
        raw(b"{\"op\":\"recall_count\",\"count\":0}")
            .stdout
            .is_empty()
    );
}

#[test]
fn cli_bounds_and_private_output() {
    let prefix = "{\"op\":\"begin_think\",\"budget\":10000000}\n";
    for input in [
        vec![b' '; 1024 * 1024 + 1],
        format!("{prefix}{}", " ".repeat(16385)).into_bytes(),
        prefix.repeat(257).into_bytes(),
        format!("{prefix}{}0{}", "[".repeat(25), "]".repeat(25)).into_bytes(),
        vec![255],
    ] {
        let output = raw(&input);
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert!(output.stderr.len() < 50);
    }
    let secret = "PRIVATE_PAYLOAD_é";
    let rows = records(&[
        begin(u64::MAX),
        tool(json!({"key":secret})),
        chunk(secret),
        json!({"op":"recall_count","count":2}),
    ]);
    assert!(!serde_json::to_string(&rows).unwrap().contains(secret));
    assert_eq!(rows[3]["decision"], "found");
    let rows = records(&vec![begin(0); 256]);
    assert_eq!(rows.len(), 256);
    assert_eq!(rows[255]["index"], 255);
}
