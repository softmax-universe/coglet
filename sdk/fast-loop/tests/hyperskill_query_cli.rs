use serde_json::{Value, json};
use std::{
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
        let result = Command::new(env!("CARGO"))
            .args([
                "build",
                "--locked",
                "-p",
                "coglet-fast-loop",
                "--example",
                "hyperskill_query",
                "--message-format=json",
            ])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8(result.stdout)
            .unwrap()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .find(|v| {
                v["reason"] == "compiler-artifact"
                    && v["target"]["name"] == "hyperskill_query"
                    && v["executable"].is_string()
            })
            .map(|v| PathBuf::from(v["executable"].as_str().unwrap()))
            .expect("Cargo did not report example executable")
    })
}
fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/hyperskill_query.json")).unwrap()
}
fn run_bytes(bytes: &[u8]) -> Output {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "hyperskill-query-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("input.json");
    fs::write(&path, bytes).unwrap();
    let output = Command::new(binary()).arg(&path).output().unwrap();
    assert_eq!(fs::read(&path).unwrap(), bytes, "input was modified");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "unexpected sidecar");
    fs::remove_dir_all(dir).unwrap();
    output
}
fn run(v: &Value) -> Value {
    let out = run_bytes(&serde_json::to_vec(v).unwrap());
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.stderr.is_empty());
    assert!(out.stdout.len() <= 128 * 1024);
    serde_json::from_slice(&out.stdout).unwrap()
}
fn rejected(bytes: &[u8]) {
    let out = run_bytes(bytes);
    assert!(!out.status.success());
    assert!(out.stdout.is_empty(), "partial output on invalid input");
    assert!(out.stderr.len() < 100);
    assert!(!String::from_utf8_lossy(&out.stderr).contains("private-payload"));
}

#[test]
fn cli_returns_ordered_bundle() {
    let mut v = fixture();
    // Fewest members, then edge id; member order follows positions, not rows.
    v["tables"]["edges"].as_array_mut().unwrap().extend([
        json!(["z-short", "b".repeat(64)]),
        json!(["a-short", "c".repeat(64)]),
    ]);
    for id in ["z-short", "a-short"] {
        v["tables"]["atoms"]
            .as_array_mut()
            .unwrap()
            .push(json!([id, "postcondition", "done"]));
        v["tables"]["members"]
            .as_array_mut()
            .unwrap()
            .push(json!([id, 0, "finish", 2]));
    }
    let output = run(&v);
    assert_eq!(output["version"], 1);
    assert_eq!(output["store_digest"].as_str().unwrap().len(), 64);
    assert_eq!(
        output["grounding_status"],
        "caller_supplied_not_independently_verified"
    );
    let bundles = output["retrieval"]["bundles"].as_array().unwrap();
    assert_eq!(
        bundles
            .iter()
            .map(|b| b["edge"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["a-short", "z-short", "workflow"]
    );
    assert_eq!(bundles[2]["capsules"], json!(["prepare", "finish"]));
    for rows in v["tables"].as_object_mut().unwrap().values_mut() {
        rows.as_array_mut().unwrap().reverse();
    }
    assert_eq!(run(&v), output);
    v["query"]["max_bundles"] = json!(1);
    let truncated = run(&v);
    assert_eq!(
        truncated["retrieval"]["bundles"].as_array().unwrap().len(),
        1
    );
    assert_eq!(truncated["retrieval"]["truncated"], true);
}
#[test]
fn cli_refuses_entire_out_of_scope_bundle() {
    let mut v = fixture();
    v["tables"]["scope"][3][2] = json!("other-domain");
    let out = run(&v);
    assert_eq!(out["retrieval"]["bundles"], json!([]));
    assert_eq!(
        out["retrieval"]["refused"],
        json!([{"edge":"workflow","reason":{"domain_mismatch":{"id":"finish"}}}])
    );
    assert_eq!(out["retrieval"]["truncated"], false);
}
#[test]
fn cli_preserves_stale_edge_refusal() {
    let mut v = fixture();
    v["tables"]["capsules"][1][1] = json!(3);
    let out = run(&v);
    assert_eq!(out["retrieval"]["bundles"], json!([]));
    assert_eq!(
        out["retrieval"]["refused"][0]["reason"],
        json!({"stale":{"id":"finish","pinned":2,"current":3}})
    );
}
#[test]
fn cli_rejects_corrupt_tables_without_output() {
    for (field, row) in [
        ("capsules", json!(["prepare", 1])),
        ("scope", json!(["private-payload", "adapter_kind", "robot"])),
        ("scope", json!(["prepare", "unknown", "robot"])),
        ("scope", json!(["prepare", "adapter_kind", "robot"])),
        ("edges", json!(["bad", "private-payload"])),
        ("atoms", json!(["workflow", "unknown", "done"])),
        ("requirements", json!(["workflow", "tool", "gripper"])),
        ("members", json!(["workflow", 3, "prepare", 1])),
        ("members", json!(["workflow", 2, "private-payload", 1])),
    ] {
        let mut v = fixture();
        v["tables"][field].as_array_mut().unwrap().push(row);
        rejected(&serde_json::to_vec(&v).unwrap());
    }
    let mut v = fixture();
    v["tables"]["members"][1][3] = json!(999);
    rejected(&serde_json::to_vec(&v).unwrap());
}
#[test]
fn cli_bounds_and_input_immutability() {
    let base = serde_json::to_vec(&fixture()).unwrap();
    let mut tail = base.clone();
    tail.extend_from_slice(b" private-payload");
    rejected(&tail);
    let mut oversized = base.clone();
    oversized.resize(4 * 1024 * 1024 + 1, b' ');
    rejected(&oversized);
    let mut exact = base.clone();
    exact.resize(4 * 1024 * 1024, b' ');
    assert!(run_bytes(&exact).status.success());
    rejected(format!("{}0{}", "[".repeat(17), "]".repeat(17)).as_bytes());
    for (path, value) in [
        (vec!["version"], json!(2)),
        (vec!["extra"], json!("private-payload")),
        (vec!["tables", "extra"], json!(true)),
        (vec!["context", "extra"], json!(true)),
        (vec!["query", "extra"], json!(true)),
        (vec!["query", "max_bundles"], json!(0)),
        (vec!["query", "max_bundles"], json!(17)),
        (vec!["query", "wanted"], json!([])),
        (vec!["query", "wanted"], json!(["done", "done"])),
        (vec!["context", "tools"], json!(["gripper", "gripper"])),
        (vec!["context", "facts"], json!(vec!["ready"; 17])),
        (vec!["context", "adapter_kind"], json!("private-payload!")),
        (
            vec!["tables", "capsules"],
            json!(vec![json!(["a", 1]); 257]),
        ),
    ] {
        let mut v = fixture();
        let mut slot = &mut v;
        for key in path {
            slot = &mut slot[key];
        }
        *slot = value;
        rejected(&serde_json::to_vec(&v).unwrap());
    }
    // All four record wrappers require named objects, never positional arrays.
    for key in ["tables", "context", "query"] {
        let mut v = fixture();
        v[key] = match key {
            "tables" => json!([
                v[key]["capsules"],
                v[key]["scope"],
                v[key]["edges"],
                v[key]["atoms"],
                v[key]["requirements"],
                v[key]["members"]
            ]),
            "context" => json!([
                "robot",
                [],
                ["workshop"],
                ["planner"],
                ["gripper"],
                ["ready"]
            ]),
            _ => json!([["done"], 16]),
        };
        rejected(&serde_json::to_vec(&v).unwrap());
    }
    let v = fixture();
    rejected(&serde_json::to_vec(&json!([1, v["tables"], v["context"], v["query"]])).unwrap());
    let text = String::from_utf8(base).unwrap();
    for key in [
        "version",
        "tables",
        "context",
        "query",
        "adapter_kind",
        "wanted",
        "capsules",
    ] {
        let needle = format!("\"{key}\":");
        let bad = text.replacen(&needle, &format!("\"{key}\":null,{needle}"), 1);
        rejected(bad.as_bytes());
    }
    // Escaped duplicate keys must also be rejected by the typed decoder.
    rejected(
        text.replacen("\"version\":", "\"vers\\u0069on\":1,\"version\":", 1)
            .as_bytes(),
    );
    assert!(run_bytes(text.as_bytes()).status.success());
    #[cfg(unix)]
    {
        let dir = std::env::temp_dir().join(format!("hyperskill-fifo-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let fifo = dir.join("input.json");
        assert!(
            Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success()
        );
        let mut child = Command::new(binary())
            .arg(&fifo)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if child.try_wait().unwrap().is_some() {
                break;
            }
            if std::time::Instant::now() >= deadline {
                child.kill().unwrap();
                child.wait().unwrap();
                fs::remove_dir_all(&dir).unwrap();
                panic!("special-file input blocked");
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let output = child.wait_with_output().unwrap();
        fs::remove_dir_all(dir).unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert_eq!(output.stderr, b"hyperskill_query: expected regular file\n");
    }
}
