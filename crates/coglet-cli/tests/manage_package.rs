use coglet_cli::{build, package_setup, sandbox_job};
use serde_json::{Value, json};
use std::fs;

#[test]
fn cli_source_tree_validation_precedes_trusted_cargo_build_and_has_no_commit_alias() {
    let (dir, _output) = package();
    let help = std::process::Command::new(env!("CARGO_BIN_EXE_coglet"))
        .args(["build", "--help"])
        .output()
        .unwrap();
    assert!(help.status.success());
    let help = String::from_utf8(help.stdout).unwrap();
    assert!(help.contains("--source-tree"));
    assert!(!help.contains("--source-commit"));
    for flag in ["--source-tree", "--source-commit"] {
        let output = dir.path().join("unpublished");
        let result = std::process::Command::new(env!("CARGO_BIN_EXE_coglet"))
            .args(["build", "--wasm"])
            .arg(dir.path().join("input.wasm"))
            .arg("--manifest")
            .arg(dir.path().join("manifest.json"))
            .args([flag, &"a".repeat(40), "--recipe"])
            .arg(dir.path().join("recipe"))
            .arg("--policy")
            .arg(dir.path().join("policy"))
            .arg("--output")
            .arg(&output)
            .arg("--cargo-manifest")
            .arg(dir.path().join("must-not-run/Cargo.toml"))
            .output()
            .unwrap();
        assert!(!result.status.success());
        let error = String::from_utf8(result.stderr).unwrap();
        assert!(
            error.contains(if flag == "--source-tree" {
                "invalid hub-hash"
            } else {
                "unexpected argument"
            }),
            "{error}"
        );
        assert!(
            !error.contains("Cargo guest build failed"),
            "must reject before build"
        );
        assert!(!output.exists());
    }
}

fn package() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let wasm = wat::parse_str(
        r#"(module
        (memory (export "memory") 1 2)
        (func (export "abi_alloc") (param i32) (result i32) i32.const 1024)
        (func (export "handle") (param i32 i32 i64 i64 i64) (result i32) i32.const 0))"#,
    )
    .unwrap();
    let manifest = json!({"version":"1.0","id":format!("coglet:{}",iroh::SecretKey::from_bytes(&[9;32]).public()),
        "subscriptions":[],"required_capabilities":[],"exclusive_outputs":[],
        "budgets":{"compute_mode":"wamr-2.4.3-fast-cumulative-v1","compute":100000,"memory_pages":2,"host_bytes":1000000,"wall_time_us":2000000,"max_events":64}});
    fs::write(dir.path().join("input.wasm"), wasm).unwrap();
    fs::write(
        dir.path().join("manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    fs::write(dir.path().join("recipe"), b"local rewrite").unwrap();
    fs::write(dir.path().join("policy"), b"unsigned sandbox").unwrap();
    let output = dir.path().join("package");
    let summary = build(
        &dir.path().join("input.wasm"),
        &dir.path().join("manifest.json"),
        &"a".repeat(64),
        &dir.path().join("recipe"),
        &dir.path().join("policy"),
        &output,
    )
    .unwrap();
    assert_eq!(summary["signed"], false);
    (dir, output)
}

#[test]
fn unsigned_package_requires_current_closed_source_tree_provenance() {
    let (dir, output) = package();
    let raw = fs::read(output.join("provenance.cbor")).unwrap();
    let proof: Value = coglet_types::decode("hub-build-record", &raw)
        .unwrap()
        .deserialized()
        .unwrap();
    assert_eq!(proof["version"], "2.0");
    assert_eq!(proof["source_tree"], "a".repeat(64));
    assert!(proof.get("source_commit").is_none());
    package_setup(&output).unwrap();
    for source in [
        "a".repeat(40),
        "A".repeat(64),
        "g".repeat(64),
        "a".repeat(65),
    ] {
        let destination = dir.path().join("invalid");
        let error = build(
            &dir.path().join("input.wasm"),
            &dir.path().join("manifest.json"),
            &source,
            &dir.path().join("recipe"),
            &dir.path().join("policy"),
            &destination,
        )
        .unwrap_err();
        assert!(error.to_string().contains("invalid hub-hash"), "{error:#}");
        assert!(!destination.exists());
    }
    let mut historical = proof.clone();
    historical["version"] = json!("0.1");
    historical.as_object_mut().unwrap().remove("source_tree");
    historical["source_commit"] = json!("a".repeat(40));
    let mut extra = proof.clone();
    extra["unexpected"] = json!(true);
    for invalid in [historical, extra, json!([proof])] {
        let bytes = coglet_runtime::cbor(&invalid).unwrap();
        fs::write(output.join("provenance.cbor"), &bytes).unwrap();
        assert!(
            package_setup(&output).is_err(),
            "new packages must not select historical schema"
        );
        assert_eq!(
            fs::read(output.join("provenance.cbor")).unwrap(),
            bytes,
            "rejected custody must not be rewritten"
        );
    }
    fs::write(output.join("provenance.cbor"), raw).unwrap();
    package_setup(&output).unwrap();
}

#[test]
fn sandbox_only_synthesizes_current_manage_step_with_own_source_and_empty_payload() {
    let (_dir, output) = package();
    let setup = package_setup(&output).unwrap();
    let grant = json!({"coglet":setup["manifest"]["id"],"operations":[],"resources":[]});
    let event = json!({"kind":"runtime.manage_step","source":setup["manifest"]["id"],"seq":0,
        "logical_time":0,"correlation_id":"1".repeat(32),"payload":{}});
    let job = sandbox_job(
        setup.clone(),
        json!([[event]]),
        json!([]),
        grant.clone(),
        &"2".repeat(32),
        0,
    )
    .unwrap();
    assert_eq!(job["inputs"][0]["events"][0], event);
    for kind in ["runtime.debug_step", "runtime.timer", "action.outcome"] {
        let mut bad = event.clone();
        bad["kind"] = json!(kind);
        assert!(
            sandbox_job(
                setup.clone(),
                json!([[bad]]),
                json!([]),
                grant.clone(),
                &"2".repeat(32),
                0
            )
            .is_err()
        );
    }
    for (field, value) in [
        ("source", json!(format!("coglet:{}", "b".repeat(64)))),
        ("payload", json!({"injected":true})),
    ] {
        let mut bad = event.clone();
        bad[field] = value;
        assert!(
            sandbox_job(
                setup.clone(),
                json!([[bad]]),
                json!([]),
                grant.clone(),
                &"2".repeat(32),
                0
            )
            .is_err()
        );
    }
}
