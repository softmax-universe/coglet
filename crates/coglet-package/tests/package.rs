use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn package(dir: &Path, wat: &str, output: &str) -> std::process::Output {
    fs::write(dir.join("input.wasm"), wat::parse_str(wat).unwrap()).unwrap();
    let manifest = json!({"id":format!("coglet:{}", "a".repeat(64)),
        "abi":{"major":0,"minor":1},"subscriptions":[],"required_capabilities":[],
        "optional_capabilities":[],"exclusive_outputs":[],
        "budgets":{"compute_mode":"wamr-2.4.3-fast-cumulative-v1","compute":100000,
            "memory_pages":2,"host_bytes":1000000,"wall_time_us":2000000,"max_events":64}});
    fs::write(dir.join("manifest.json"), manifest.to_string()).unwrap();
    fs::write(dir.join("recipe"), "recipe").unwrap();
    fs::write(dir.join("policy"), "policy").unwrap();
    Command::new(env!("CARGO_BIN_EXE_coglet-package"))
        .current_dir(dir)
        .args(["--wasm", "input.wasm", "--manifest", "manifest.json"])
        .args(["--source-tree", &"a".repeat(64), "--recipe", "recipe"])
        .args(["--policy", "policy", "--output", output])
        .output()
        .unwrap()
}

fn guest(memory: &str) -> String {
    format!(
        r#"(module (memory (export "memory") {memory})
        (func (export "abi_alloc") (param i32) (result i32) i32.const 0)
        (func (export "handle") (param i32 i32 i64 i64 i64) (result i32)
            f32.const 0 f32.const 0 f32.div i32.reinterpret_f32))"#
    )
}

#[test]
fn rewrites_nan_results_and_records_provenance() {
    let dir = tempfile::tempdir().unwrap();
    let out = package(dir.path(), &guest("1 2"), "package");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let original = fs::read(dir.path().join("input.wasm")).unwrap();
    let code = fs::read(dir.path().join("package/step.wasm")).unwrap();
    assert_eq!(
        code,
        coglet_engine::nancanon::canonicalize(&original).unwrap().0
    );
    assert_ne!(code, original);
    let raw = fs::read(dir.path().join("package/provenance.cbor")).unwrap();
    let record: Value = coglet_types::decode("hub-build-record", &raw)
        .unwrap()
        .deserialized()
        .unwrap();
    let digest = coglet_extension_catalog::digest;
    assert_eq!(record["original_sha256"], digest(&original));
    assert_eq!(record["rewritten_sha256"], digest(&code));
    assert_eq!(record["recipe_sha256"], digest(b"recipe"));
    assert_eq!(record["policy_sha256"], digest(b"policy"));
    assert!(dir.path().join("package/manifest.json").is_file());
    let again = package(dir.path(), &guest("1 2"), "package");
    assert!(!again.status.success(), "must not overwrite a package");
}

#[test]
fn refused_modules_write_nothing() {
    let dir = tempfile::tempdir().unwrap();
    // No memory maximum, then one above the manifest's.
    for memory in ["1", "1 3"] {
        let out = package(dir.path(), &guest(memory), "package");
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("module not admitted"));
        assert!(!dir.path().join("package").exists());
    }
}
