//! Exercise the real automatically discovered example, not an in-process copy.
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
        let out = Command::new(env!("CARGO"))
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args([
                "build",
                "--locked",
                "-p",
                "coglet-surface-rust",
                "--example",
                "memory_view_replay",
                "--message-format=json",
            ])
            .output()
            .expect("build subprocess");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .find_map(|v| {
                (v["target"]["name"] == "memory_view_replay")
                    .then(|| v["executable"].as_str().map(PathBuf::from))
                    .flatten()
            })
            .expect("example executable")
    })
}
fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/memory_view_replay.json")).unwrap()
}
fn run(bytes: &[u8]) -> Output {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "memory-view-replay-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("input.json");
    std::fs::write(&path, bytes).unwrap();
    let output = Command::new(binary()).arg(path).output().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    output
}
fn refuse(bytes: &[u8]) {
    let out = run(bytes);
    assert!(!out.status.success(), "unexpected success");
    assert!(out.stdout.is_empty(), "partial stdout: {:?}", out.stdout);
    assert!(!out.stderr.is_empty());
}
fn reject(value: Value) {
    refuse(&serde_json::to_vec(&value).unwrap());
}

#[test]
fn shared_departure_one_hop_per_character_writer_and_raw_utf8_order() {
    let bytes = include_bytes!("fixtures/memory_view_replay.json");
    let first = run(bytes);
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    assert!(first.stderr.is_empty());
    let second = run(bytes);
    assert!(second.status.success());
    assert_eq!(
        first.stdout, second.stdout,
        "byte-identical repeated execution"
    );
    let report: Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(
        report,
        json!({
            "advisory": true, "provenance": "synthetic-caller-authorized-export",
            "snapshots": [
                {"id":"joined", "readers":[
                    {"reader_id":"alice", "visible_ids":["A","é","z"], "added_ids":["A","é","z"], "removed_ids":[]},
                    {"reader_id":"bob", "visible_ids":["A","é","z","é"], "added_ids":["A","é","z","é"], "removed_ids":[]}
                ]},
                {"id":"departed", "readers":[
                    {"reader_id":"alice", "visible_ids":["A","é"], "added_ids":[], "removed_ids":["z"]},
                    {"reader_id":"bob", "visible_ids":["é","z","é"], "added_ids":[], "removed_ids":["A"]}
                ]}
            ]
        })
    );
}
#[test]
fn duplicate_ids_in_every_collection_and_late_invalid_snapshot_refuse_atomically() {
    for field in ["records", "readers", "snapshots"] {
        let mut v = fixture();
        let duplicate = v[field][0].clone();
        v[field].as_array_mut().unwrap().push(duplicate);
        reject(v);
    }
    for field in ["witness_ids", "member_ids", "groups"] {
        let mut v = fixture();
        match field {
            "witness_ids" => v["records"][0][field] = json!(["alice", "alice"]),
            "member_ids" => v["snapshots"][1]["groups"][2][field] = json!(["unused", "unused"]),
            _ => {
                let g = v["snapshots"][1][field][0].clone();
                v["snapshots"][1][field].as_array_mut().unwrap().push(g);
            }
        }
        reject(v);
    }
    let mut v = fixture();
    v["snapshots"][1]["groups"][2]["member_ids"] = json!([""]);
    reject(v); // malformed unused PerCharacter group, after a valid snapshot
}
#[test]
fn duplicate_keys_unknown_fields_types_and_truncated_records_refuse() {
    let bytes = serde_json::to_string(&fixture()).unwrap();
    for (old, new) in [
        ("\"provenance\":", "\"provenance\":\"x\",\"provenance\":"),
        ("\"writer_id\":", "\"writer_id\":\"x\",\"writer_id\":"),
        ("\"sharing\":", "\"sharing\":\"Shared\",\"sharing\":"),
        ("\"groups\":", "\"groups\":[],\"groups\":"),
        ("\"id\":", "\"\\u0069d\":\"x\",\"id\":"),
    ] {
        refuse(bytes.replacen(old, new, 1).as_bytes());
    }
    for bad in [
        b"".as_slice(),
        b"null",
        b"[]",
        b"{}",
        b"{",
        b"\xff",
        b"{}{}",
    ] {
        refuse(bad);
    }
    for end in [1, bytes.len() / 2, bytes.len() - 1] {
        refuse(&bytes.as_bytes()[..end]);
    }
    for (field, value) in [
        ("provenance", json!(42)),
        ("readers", json!(null)),
        ("records", json!({})),
        ("extra", json!(true)),
    ] {
        let mut v = fixture();
        v[field] = value;
        reject(v);
    }
    for value in [json!(false), json!(1), json!(null), json!("shared")] {
        let mut v = fixture();
        v["snapshots"][1]["groups"][0]["sharing"] = value;
        reject(v);
    }
    let mut v = fixture();
    v["records"][0].as_object_mut().unwrap().remove("writer_id");
    reject(v);
    let mut invalid_utf8 = bytes.into_bytes();
    let pos = invalid_utf8.iter().position(|&b| b >= 128).unwrap();
    invalid_utf8[pos] = 255;
    refuse(&invalid_utf8);
}
#[test]
fn byte_depth_node_row_and_sdk_bounds_refuse() {
    refuse(&vec![b' '; 1_048_577]);
    refuse(format!("{}0{}", "[".repeat(9), "]".repeat(9)).as_bytes());
    refuse(format!("[{}0]", "0,".repeat(50_000)).as_bytes());
    for (field, count, item) in [
        (
            "records",
            513,
            json!({"id":"r","writer_id":"a","witness_ids":[]}),
        ),
        ("readers", 17, json!("a")),
        ("snapshots", 17, json!({"id":"s","groups":[]})),
    ] {
        let mut v = fixture();
        v[field] = Value::Array(vec![item; count]);
        reject(v);
    }
    for field in ["readers", "snapshots"] {
        let mut v = fixture();
        v[field] = json!([]);
        reject(v);
    }
    let mut v = fixture();
    v["readers"] = json!(["a", "b", "c", "d", "e"]);
    v["snapshots"] = Value::Array(
        (0..13)
            .map(|n| json!({"id":n.to_string(),"groups":[]}))
            .collect(),
    );
    reject(v);
    {
        let count = 65;
        let mut v = fixture();
        v["snapshots"][1]["groups"] = Value::Array(
            (0..count)
                .map(|n| json!({"id":n.to_string(),"sharing":"PerCharacter","member_ids":[]}))
                .collect(),
        );
        reject(v);
        let mut v = fixture();
        v["snapshots"][1]["groups"][2]["member_ids"] =
            Value::Array((0..count).map(|n| json!(n.to_string())).collect());
        reject(v);
    }
    // 64 explicit witnesses plus a distinct implicit writer exceed SDK bound.
    let mut v = fixture();
    v["records"][0]["witness_ids"] = Value::Array((0..64).map(|n| json!(n.to_string())).collect());
    reject(v);
    for value in ["".to_string(), "x".repeat(129), "bad\nID".to_string()] {
        for field in ["id", "writer_id"] {
            let mut v = fixture();
            v["records"][0][field] = json!(value);
            reject(v);
        }
        let mut v = fixture();
        v["readers"][0] = json!(value);
        reject(v);
        let mut v = fixture();
        v["provenance"] = json!(value);
        reject(v);
    }
}
#[test]
fn usage_and_missing_file_refuse_without_stdout() {
    for args in [vec![], vec!["does-not-exist"], vec!["one", "two"]] {
        let out = Command::new(binary()).args(args).output().unwrap();
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
    }
}
