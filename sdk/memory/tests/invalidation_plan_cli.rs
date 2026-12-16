#[allow(dead_code)]
#[path = "../examples/invalidation_plan.rs"]
mod cli;

use serde_json::{Value, json};
use std::io::Write;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/invalidation_plan.json")).unwrap()
}
fn bytes(v: &Value) -> Vec<u8> {
    serde_json::to_vec(v).unwrap()
}
fn report(v: &Value) -> Value {
    serde_json::from_slice(&cli::process(&bytes(v)).unwrap()).unwrap()
}
fn refuses(input: &[u8]) {
    let before = input.to_vec();
    assert_eq!(
        cli::process(input).unwrap_err(),
        "invalidation plan refused",
        "accepted input: {}",
        String::from_utf8_lossy(input)
    );
    assert_eq!(input, before);
}
fn link(from: &str, to: &str, kind: &str) -> Value {
    json!({"from":from,"to":to,"kind":kind})
}
fn empty() -> Value {
    let mut v = fixture();
    v["nodes"] = json!([]);
    v["edges"] = json!([]);
    v["invalidated"] = json!([]);
    v
}

#[test]
fn supersedes_chain_and_exact_invalidation_preserve_receipts() {
    let v = fixture();
    let input = bytes(&v);
    let before = input.clone();
    assert_eq!(
        report(&v),
        json!({
            "version":1,
            "targets":[["draft","current"],["draft","summary"],
                       ["revision","current"],["revision","summary"]],
            "heads":[["current","current"],["draft","current"],
                     ["revision","current"],["summary","summary"],["unrelated","unrelated"]]
        })
    );
    assert_eq!(input, before);
    let mut invalid_terminal = v;
    invalid_terminal["invalidated"] = json!(["current"]);
    let r = report(&invalid_terminal);
    assert_eq!(r["heads"][0], json!(["current", null]));
    assert_eq!(r["heads"][1], json!(["draft", null]));
    assert_eq!(r["targets"], json!([["current", "summary"]]));
}

#[test]
fn replay_is_identical_across_input_order_and_whitespace() {
    let mut v = fixture();
    let expected = cli::process(&bytes(&v)).unwrap();
    for key in ["nodes", "edges", "invalidated"] {
        v[key].as_array_mut().unwrap().reverse();
    }
    assert_eq!(cli::process(&bytes(&v)).unwrap(), expected);
    assert_eq!(
        cli::process(serde_json::to_string_pretty(&v).unwrap().as_bytes()).unwrap(),
        expected
    );
    assert_eq!(cli::process(&bytes(&v)).unwrap(), expected);
}

#[test]
fn graph_refusals_are_atomic() {
    let base = fixture();
    let mut cases = Vec::new();
    for edge in [
        link("summary", "draft", "reachability"),
        link("missing", "draft", "provenance"),
        link("draft", "revision", "supersedes"),
        link("draft", "unrelated", "supersedes"),
    ] {
        let mut v = base.clone();
        v["edges"].as_array_mut().unwrap().push(edge);
        cases.push(v);
    }
    let mut duplicate = base.clone();
    duplicate["nodes"]
        .as_array_mut()
        .unwrap()
        .push(json!("draft"));
    cases.push(duplicate);
    for ids in [json!(["draft", "draft"]), json!(["missing"])] {
        let mut v = base.clone();
        v["invalidated"] = ids;
        cases.push(v);
    }
    // Disconnected cycles still refuse, as does ambiguity at an invalid head.
    let mut cycle = base.clone();
    cycle["edges"]
        .as_array_mut()
        .unwrap()
        .push(link("unrelated", "unrelated", "provenance"));
    cases.push(cycle);
    let mut ambiguous = base;
    ambiguous["edges"]
        .as_array_mut()
        .unwrap()
        .push(link("draft", "unrelated", "supersedes"));
    ambiguous["invalidated"] = json!(["current", "unrelated"]);
    cases.push(ambiguous);
    for v in cases {
        refuses(&bytes(&v));
    }
}

#[test]
fn converging_supersedes_diamond_is_unambiguous() {
    let mut v = empty();
    v["nodes"] = json!(["a", "b", "c", "d"]);
    v["edges"] = json!([
        link("a", "b", "supersedes"),
        link("a", "c", "supersedes"),
        link("b", "d", "supersedes"),
        link("c", "d", "supersedes")
    ]);
    assert_eq!(
        report(&v)["heads"],
        json!([["a", "d"], ["b", "d"], ["c", "d"], ["d", "d"]])
    );
}

#[test]
fn strict_json_and_numeric_types() {
    for input in [b"{}".as_slice(), b"null", b"[]", b"{", b"\xff"] {
        refuses(input);
    }
    let raw = String::from_utf8(bytes(&fixture())).unwrap();
    for bad in [
        format!("{raw} {{}}"),
        format!("{raw}garbage"),
        raw.replacen("\"version\":1", "\"version\":1,\"version\":1", 1),
        raw.replacen(
            "\"from\":\"draft\"",
            "\"from\":\"draft\",\"from\":\"draft\"",
            1,
        ),
        raw.replacen("\"nodes\":2048", "\"nodes\":2048,\"nodes\":2048", 1),
        raw.replacen("\"version\":1", "\"version\":1,\"ver\\u0073ion\":1", 1),
    ] {
        refuses(bad.as_bytes());
    }
    for value in [
        json!(-1),
        json!(1.0),
        json!("1"),
        json!(true),
        Value::Null,
        json!(18446744073709551615u64),
    ] {
        let mut v = fixture();
        v["version"] = value.clone();
        refuses(&bytes(&v));
        for field in ["nodes", "edges", "depth", "work", "output"] {
            let mut v = fixture();
            v["limits"][field] = value.clone();
            refuses(&bytes(&v));
        }
    }
    for field in ["extra", "payload", "grant"] {
        let mut v = fixture();
        v[field] = json!("PRIVATE");
        refuses(&bytes(&v));
        let mut v = fixture();
        v["limits"][field] = json!(1);
        refuses(&bytes(&v));
        let mut v = fixture();
        v["edges"][0][field] = json!(1);
        refuses(&bytes(&v));
    }
    for key in ["version", "nodes", "edges", "invalidated", "limits"] {
        let mut v = fixture();
        v.as_object_mut().unwrap().remove(key);
        refuses(&bytes(&v));
    }
    for kind in [
        json!("unknown"),
        json!("Supersedes"),
        json!(1),
        json!({"supersedes":null}),
    ] {
        let mut v = fixture();
        v["edges"][0]["kind"] = kind;
        refuses(&bytes(&v));
    }
    let mut v = fixture();
    v["version"] = json!(2);
    refuses(&bytes(&v));
    let mut v = fixture();
    v["limits"] = json!([2048, 8192, 256, 1000000, 16384]);
    refuses(&bytes(&v));
    let mut v = fixture();
    v["edges"][0] = json!(["draft", "revision", "supersedes"]);
    refuses(&bytes(&v));
    let v = fixture();
    refuses(&bytes(&json!([
        v["version"],
        v["nodes"],
        v["edges"],
        v["invalidated"],
        v["limits"]
    ])));
    for number in ["1e0", "1.0", "-0", "18446744073709551616"] {
        refuses(
            raw.replacen("\"version\":1", &format!("\"version\":{number}"), 1)
                .as_bytes(),
        );
    }
}

#[test]
fn id_boundaries_cover_nodes_edges_and_invalidations() {
    let id = "é".repeat(coglet_memory::MAX_ID_BYTES / 2);
    let mut v = empty();
    v["nodes"] = json!([id]);
    v["invalidated"] = v["nodes"].clone();
    assert!(cli::process(&bytes(&v)).is_ok());
    for bad in [String::new(), "x".repeat(coglet_memory::MAX_ID_BYTES + 1)] {
        for slot in ["node", "from", "to", "invalidated"] {
            let mut v = fixture();
            match slot {
                "node" => v["nodes"][0] = json!(bad),
                "from" => v["edges"][0]["from"] = json!(bad),
                "to" => v["edges"][0]["to"] = json!(bad),
                _ => v["invalidated"][0] = json!(bad),
            }
            refuses(&bytes(&v));
        }
    }
}

#[test]
fn finite_budget_exact_boundaries() {
    // One node consumes one validation + one topological work unit and one head.
    let mut v = empty();
    v["nodes"] = json!(["a"]);
    v["limits"] = json!({"nodes":1,"edges":0,"depth":0,"work":2,"output":1});
    assert!(cli::process(&bytes(&v)).is_ok());
    for (key, n) in [("nodes", 0), ("work", 1), ("output", 0)] {
        let mut bad = v.clone();
        bad["limits"][key] = json!(n);
        refuses(&bytes(&bad));
    }
    v["nodes"] = json!(["a", "b"]);
    v["edges"] = json!([link("a", "b", "supersedes")]);
    v["limits"] = json!({"nodes":2,"edges":1,"depth":1,"work":7,"output":2});
    assert!(cli::process(&bytes(&v)).is_ok());
    for (key, n) in [("edges", 0), ("depth", 0), ("work", 6), ("output", 1)] {
        let mut bad = v.clone();
        bad["limits"][key] = json!(n);
        refuses(&bytes(&bad));
    }
    for (key, max) in [
        ("nodes", 2048),
        ("edges", 8192),
        ("depth", 256),
        ("work", 1000000),
        ("output", 16384),
    ] {
        let mut bad = empty();
        bad["limits"][key] = json!(max + 1);
        refuses(&bytes(&bad));
    }
    let mut zero = empty();
    zero["limits"] = json!({"nodes":0,"edges":0,"depth":0,"work":0,"output":0});
    assert_eq!(report(&zero), json!({"version":1,"heads":[],"targets":[]}));
}

#[test]
fn hard_record_depth_and_byte_boundaries() {
    let mut v = empty();
    v["nodes"] = json!((0..2048).map(|i| format!("n{i:04}")).collect::<Vec<_>>());
    assert!(cli::process(&bytes(&v)).is_ok());
    v["invalidated"] = v["nodes"].clone();
    assert!(cli::process(&bytes(&v)).is_ok());
    v["invalidated"]
        .as_array_mut()
        .unwrap()
        .push(json!("overflow"));
    refuses(&bytes(&v));
    v["invalidated"] = json!([]);
    v["nodes"].as_array_mut().unwrap().push(json!("overflow"));
    refuses(&bytes(&v));
    let mut v = empty();
    v["nodes"] = json!((0..129).map(|i| format!("n{i}")).collect::<Vec<_>>());
    let edges: Vec<_> = (0..128)
        .flat_map(|a| {
            (a + 1..129).map(move |b| link(&format!("n{a}"), &format!("n{b}"), "provenance"))
        })
        .take(8193)
        .collect();
    v["edges"] = json!(&edges[..8192]);
    assert!(cli::process(&bytes(&v)).is_ok());
    v["edges"] = json!(edges);
    refuses(&bytes(&v));
    let mut v = empty();
    v["nodes"] = json!((0..258).map(|i| format!("n{i}")).collect::<Vec<_>>());
    v["edges"] = json!(
        (0..256)
            .map(|i| link(&format!("n{i}"), &format!("n{}", i + 1), "reachability"))
            .collect::<Vec<_>>()
    );
    assert!(cli::process(&bytes(&v)).is_ok());
    v["edges"]
        .as_array_mut()
        .unwrap()
        .push(link("n256", "n257", "reachability"));
    refuses(&bytes(&v));
    let mut input = bytes(&empty());
    input.resize(cli::MAX_INPUT_BYTES, b' ');
    assert!(cli::process(&input).is_ok());
    input.push(b' ');
    refuses(&input);
    let input = bytes(&fixture());
    let len = cli::process(&input).unwrap().len();
    assert_eq!(
        cli::process_with_output_limit(&input, len).unwrap().len(),
        len
    );
    assert_eq!(
        cli::process_with_output_limit(&input, len - 1).unwrap_err(),
        "invalidation plan refused"
    );
}

static NEXT: AtomicUsize = AtomicUsize::new(0);
#[test]
fn cli_refusal_has_empty_stdout_and_payload_free_stderr() {
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let built = Command::new("cargo")
        .args([
            "build",
            "--locked",
            "-p",
            "coglet-memory",
            "--example",
            "invalidation_plan",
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
    let binary = target.join("debug/examples/invalidation_plan");
    let dir = std::env::var_os("TMPDIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let path = dir.join(format!(
        "invalidation-{}-{}.json",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let input = b"{\"PRIVATE-PAYLOAD\":\"PRIVATE-PAYLOAD\"}";
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    file.write_all(input).unwrap();
    drop(file);
    for args in [
        vec![path.as_os_str()],
        vec![],
        vec![path.as_os_str(), path.as_os_str()],
    ] {
        let out = Command::new(&binary).args(args).output().unwrap();
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
        assert_eq!(out.stderr, b"invalidation plan refused\n");
    }
    assert_eq!(std::fs::read(&path).unwrap(), input);
    std::fs::write(&path, bytes(&fixture())).unwrap();
    let out = Command::new(&binary).arg(&path).output().unwrap();
    assert!(out.status.success());
    assert!(out.stderr.is_empty());
    assert_eq!(out.stdout, cli::process(&bytes(&fixture())).unwrap());
    std::fs::remove_file(path).unwrap();
}
