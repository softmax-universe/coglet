use coglet_runtime::{NativeEngine, Runtime, cbor};
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

const SECRET: &str = "PLANTED_PRIVATE_TEXT_4b65";
fn run(path: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_coglet"))
        .arg("journal-query")
        .arg(path)
        .args(args)
        .output()
        .unwrap()
}
fn ok(path: &Path, args: &[&str]) -> Value {
    let out = run(path, args);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.stdout.len() <= coglet_cli::journal_query::MAX_OUTPUT_BYTES + 1);
    for bytes in [&out.stdout, &out.stderr] {
        let text = String::from_utf8_lossy(bytes);
        assert!(!text.contains(SECRET));
        assert!(!text.contains(&hex::encode(SECRET)));
        assert!(!text.contains("argument"));
        assert!(!text.contains("payload"));
    }
    serde_json::from_slice(&out.stdout).unwrap()
}
fn refused(path: &Path, args: &[&str]) {
    let out = run(path, args);
    assert!(!out.status.success());
    assert!(out.stdout.is_empty(), "partial output on refusal");
    assert!(!String::from_utf8_lossy(&out.stderr).contains(SECRET));
}

fn record(dir: &Path, steps: u64) -> (Value, std::path::PathBuf) {
    let manifest = json!({"version":"1.0","id":format!("coglet:{}",iroh::SecretKey::from_bytes(&[9;32]).public()),
        "subscriptions":["test.tick","test.tock"],"required_capabilities":[],"exclusive_outputs":[],
        "budgets":{"compute_mode":"wamr-2.4.3-fast-cumulative-v1","compute":100000,"memory_pages":2,"host_bytes":1000000,"wall_time_us":2000000,"max_events":64}});
    let log = cbor(&json!({"level":"info","message":SECRET,"fields":{}})).unwrap();
    let escaped: String = log.iter().map(|b| format!("\\{b:02x}")).collect();
    // Even steps stage a real host call, then abort: private log text is retained
    // in the diagnostic call, but never grows snapshots quadratically.
    let code = wat::parse_str(format!(
        r#"(module
        (import "coglet_v0" "log" (func $log (param i32 i32) (result i32)))
        (memory (export "memory") 1 2) (data (i32.const 0) "{escaped}")
        (func (export "abi_alloc") (param i32) (result i32) i32.const 8192)
        (func (export "handle") (param i32 i32) (param $step i64) (param i64 i64) (result i32)
            local.get $step i64.const 2 i64.rem_u i64.eqz
            if (result i32)
                i32.const 0 i32.const {} call $log drop i32.const 1
            else i32.const 0 end))"#,
        log.len()
    ))
    .unwrap();
    fs::write(dir.join("input.wasm"), code).unwrap();
    fs::write(
        dir.join("manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    fs::write(dir.join("recipe"), b"native journal query fixture").unwrap();
    fs::write(dir.join("policy"), b"offline").unwrap();
    let package = dir.join("package");
    coglet_cli::build(
        &dir.join("input.wasm"),
        &dir.join("manifest.json"),
        &"a".repeat(64),
        &dir.join("recipe"),
        &dir.join("policy"),
        &package,
    )
    .unwrap();
    let mut setup = coglet_cli::package_setup(&package).unwrap();
    setup["initial_files"]["/data/private"] = json!(hex::encode(SECRET));
    let mut runtime = Runtime::from_fixture(&setup).unwrap();
    let code = hex::decode(
        setup["initial_files"]["/code/bin/step.wasm"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let mut engine =
        NativeEngine::new(code, &manifest["budgets"], 16 * 1024 * 1024, 64 * 1024).unwrap();
    let trace_id = json!("1".repeat(32));
    let mut previous = Value::Null;
    for step in 0..steps {
        let input = json!({"trace_id":trace_id,"coglet":manifest["id"],"step":step,"logical_time":step*10,"seed":step,
            "previous":previous,"budgets":manifest["budgets"],"grants":["test.tick","test.tock"],
            "events":[{"kind":if step%3==0 {"test.tick"} else {"test.tock"},"source":manifest["id"],"seq":step,
                "logical_time":step*10,"correlation_id":"2".repeat(32),"payload":{"text":SECRET}}],"boundary":[]});
        let output = runtime.step(&input, &mut engine).unwrap();
        previous = output["journal"]["record_hash"].clone();
    }
    (runtime.export_trace(&trace_id).unwrap(), package)
}

#[test]
fn genuine_1000_step_selection_pagination_privacy_and_replay() {
    let dir = tempfile::tempdir().unwrap();
    let (trace, package) = record(dir.path(), 1000);
    let path = dir.path().join("trace.json");
    let original = serde_json::to_vec(&trace).unwrap();
    fs::write(&path, &original).unwrap();
    let before = coglet_cli::replay(&package, &trace).unwrap();
    let expected: Vec<u64> = (100..901).filter(|s| s % 6 == 0).collect();
    let base = [
        "--start-step",
        "100",
        "--end-step",
        "901",
        "--event-kind",
        "test.tick",
        "--host-op",
        "log",
        "--limit",
        "17",
    ];
    let mut cursor: Option<String> = None;
    let mut selected = Vec::new();
    loop {
        let mut args = base.to_vec();
        if let Some(ref value) = cursor {
            args.extend(["--cursor", value]);
        }
        let page = ok(&path, &args);
        assert_eq!(page["matching_count"], expected.len());
        let rows = page["rows"].as_array().unwrap();
        assert!(rows.len() <= 17);
        for row in rows {
            let step = row["step"].as_u64().unwrap();
            assert_eq!(row.as_object().unwrap().len(), 5);
            assert_eq!(row["logical_time"], step * 10);
            assert_eq!(row["status"], trace["records"][step as usize]["status"]);
            assert_eq!(row["event_kinds"], json!(["test.tick"]));
            assert_eq!(row["host_ops"], json!(["log"]));
            selected.push(step);
        }
        cursor = page["next_cursor"].as_str().map(str::to_owned);
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(selected, expected);
    assert_eq!(ok(&path, &["--host-op", "lo"])["matching_count"], 0);
    assert_eq!(
        ok(&path, &["--event-kind", "test.tic"])["matching_count"],
        0
    );
    assert_eq!(ok(&path, &["--start-step", "1000"])["rows"], json!([]));
    let first = ok(&path, &["--limit", "1"]);
    let cursor = first["next_cursor"].as_str().unwrap();
    assert_eq!(first, ok(&path, &["--limit", "1"]));
    assert_eq!(
        ok(&path, &["--cursor", cursor, "--limit", "2"])["rows"][0]["step"],
        1
    );
    refused(&path, &["--cursor", cursor, "--event-kind", "test.tick"]);
    for args in [
        vec!["--limit", "0"],
        vec!["--limit", "101"],
        vec!["--limit", "18446744073709551615"],
        vec!["--start-step", "8", "--end-step", "7"],
        vec!["--end-step", "1001"],
        vec!["--event-kind", ""],
        vec!["--cursor", "bogus"],
        vec!["--cursor", "x:0"],
    ] {
        refused(&path, &args);
    }
    assert_eq!(fs::read(&path).unwrap(), original);
    assert_eq!(coglet_cli::replay(&package, &trace).unwrap(), before);
    // Corrupt outside selected range: complete semantic import must still fail.
    let mut bad = trace.clone();
    bad["records"][999]["output_hash"] = json!("0".repeat(64));
    fs::write(&path, serde_json::to_vec(&bad).unwrap()).unwrap();
    refused(&path, &["--end-step", "1"]);
    fs::write(&path, format!("{{\"{SECRET}\":")).unwrap();
    refused(&path, &[]);
    fs::write(&path, &original).unwrap();
    let mut spaced = original.clone();
    spaced.push(b' ');
    fs::write(&path, spaced).unwrap();
    refused(&path, &["--cursor", cursor]);
}

#[test]
fn bounded_input_and_metadata_complexity() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("large.json");
    let file = fs::File::create(&path).unwrap();
    file.set_len(coglet_cli::journal_query::MAX_INPUT_BYTES + 1)
        .unwrap();
    refused(&path, &[]);
    for value in [
        json!({"records":vec![json!({});4097]}),
        json!({"records":[{"events":vec![json!({"kind":"test.tick"});65537],"calls":[]}]}),
        json!({"records":[{"events":[{"kind":"a".repeat(129)}],"calls":[]}]}),
    ] {
        fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        refused(&path, &[]);
    }
}
