#[allow(dead_code)]
#[path = "../examples/trim_replay.rs"]
mod cli;

use serde_json::{Value, json};
use std::process::Command;

const FIXTURE: &str = include_str!("fixtures/trim_replay.json");

fn fixture() -> Value {
    serde_json::from_str(FIXTURE).unwrap()
}
fn refuses(input: &[u8]) {
    assert_eq!(
        cli::process(input),
        Err("trim replay refused"),
        "accepted input: {}",
        String::from_utf8_lossy(&input[..input.len().min(2000)])
    );
}
fn refuses_edit(edit: impl FnOnce(&mut Value)) {
    let mut v = fixture();
    edit(&mut v);
    refuses(&serde_json::to_vec(&v).unwrap());
}

#[test]
fn candidates_are_compared_by_reason() {
    let report: Value = serde_json::from_slice(&cli::process(FIXTURE.as_bytes()).unwrap()).unwrap();
    let rows = report["candidates"].as_array().unwrap();
    let summary: Vec<_> = rows
        .iter()
        .map(|r| json!([r["name"], r["bytes_before"], r["bytes_after"], r["trimmed"]]))
        .collect();
    assert_eq!(
        json!(summary),
        json!([
            ["default", 16500, 11651,
             {"duplicate": [2], "superseded": [3], "folded": []}],
            ["fold-search", 16500, 10475,
             {"duplicate": [2], "superseded": [3], "folded": [4]}],
            ["keep-six", 16500, 12525,
             {"duplicate": [2], "superseded": [], "folded": []}],
        ])
    );
    let lines: Vec<_> = rows[1]["rendering"].as_str().unwrap().lines().collect();
    assert_eq!(lines.len(), 8);
    assert_eq!(lines[0], format!("#1 read {}", "a".repeat(64)));
    assert_eq!(
        lines[1..4],
        [
            "[trimmed duplicate of #5]",
            "[trimmed superseded by #6]",
            "[trimmed folded into #7]",
        ]
    );
}

#[test]
fn closed_and_bounded_input_refuses() {
    for input in [b"".as_slice(), b"{}", b"[]", b"null", b"{", b"\xff"] {
        refuses(input);
    }
    for (from, to) in [
        ("\"version\": 1,", "\"version\": 1, \"version\": 1,"),
        ("\"version\": 1,", "\"version\": 1, \"ver\\u0073ion\": 1,"),
        ("\"id\": 1,", "\"id\": 1, \"id\": 1,"),
        (
            "\"name\": \"default\",",
            "\"name\": \"default\", \"name\": \"default\",",
        ),
    ] {
        assert!(FIXTURE.contains(from));
        refuses(FIXTURE.replacen(from, to, 1).as_bytes());
    }
    refuses(format!("{FIXTURE} {{}}").as_bytes());

    refuses_edit(|v| v["extra"] = json!(1));
    refuses_edit(|v| v["entries"][0]["extra"] = json!(1));
    refuses_edit(|v| v["candidates"][0]["extra"] = json!(1));
    refuses_edit(|v| {
        v["entries"][0].as_object_mut().unwrap().remove("trimmed");
    });
    refuses_edit(|v| v["entries"][0] = json!([1, "t", "a", "b", 1, 1, false, [], false]));
    refuses_edit(|v| v["candidates"][0] = json!(["n", 0, []]));
    refuses_edit(|v| v["version"] = json!(2));
    refuses_edit(|v| v["entries"][1]["id"] = json!(1));
    refuses_edit(|v| v["entries"][0]["tool"] = json!("a\nb"));
    refuses_edit(|v| v["entries"][0]["tool"] = json!("x".repeat(129)));
    refuses_edit(|v| v["entries"][0]["args_sha256"] = json!("A".repeat(64)));
    refuses_edit(|v| v["entries"][0]["output_sha256"] = json!("a".repeat(63)));
    refuses_edit(|v| v["entries"][0]["output_bytes"] = json!(u64::MAX));
    refuses_edit(|v| v["entries"][0]["result_ids"] = json!(vec![0; cli::MAX_RESULT_IDS + 1]));
    refuses_edit(|v| {
        for i in 0..2 {
            v["entries"][i]["result_ids"] = json!(vec![0; cli::MAX_RESULT_IDS / 2 + 1]);
        }
    });
    refuses_edit(|v| {
        let mut row = v["entries"][0].clone();
        let rows: Vec<_> = (0..=cli::MAX_ENTRIES)
            .map(|i| {
                row["id"] = json!(i);
                row.clone()
            })
            .collect();
        v["entries"] = json!(rows);
    });
    refuses_edit(|v| v["candidates"] = json!([]));
    refuses_edit(|v| v["candidates"][1]["name"] = json!("default"));
    refuses_edit(|v| v["candidates"][0]["keep_recent"] = json!(u64::MAX));
    refuses_edit(|v| v["candidates"][0]["fold_tools"] = json!(["a", "a"]));
    refuses_edit(|v| {
        let row = v["candidates"][0].clone();
        let rows: Vec<_> = (0..=cli::MAX_CANDIDATES)
            .map(|i| {
                let mut row = row.clone();
                row["name"] = json!(format!("c{i}"));
                row
            })
            .collect();
        v["candidates"] = json!(rows);
    });

    let mut padded = FIXTURE.as_bytes().to_vec();
    padded.resize(cli::MAX_INPUT_BYTES, b' ');
    assert!(cli::process(&padded).is_ok());
    padded.push(b' ');
    refuses(&padded);
}

#[test]
fn cli_is_deterministic_and_refusals_are_payload_free() {
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let built = Command::new(env!("CARGO"))
        .args([
            "build",
            "--locked",
            "-p",
            "coglet-memory",
            "--example",
            "trim_replay",
        ])
        .current_dir(manifest)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| manifest.join("../../target"));
    let binary = target.join("debug/examples/trim_replay");
    let path = std::env::temp_dir().join(format!("trim-replay-{}.json", std::process::id()));
    let run = || Command::new(&binary).arg(&path).output().unwrap();

    std::fs::write(&path, FIXTURE).unwrap();
    let (first, second) = (run(), run());
    for out in [&first, &second] {
        assert!(out.status.success());
        assert!(out.stderr.is_empty());
    }
    assert_eq!(first.stdout, second.stdout);
    assert_eq!(first.stdout, cli::process(FIXTURE.as_bytes()).unwrap());
    assert_eq!(std::fs::read(&path).unwrap(), FIXTURE.as_bytes());

    std::fs::write(&path, "{\"PRIVATE\":1}").unwrap();
    let out = run();
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    assert_eq!(out.stderr, b"trim replay refused\n");
    std::fs::remove_file(path).unwrap();
}
