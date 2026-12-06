//! Shared compiled Rust pilot / authentic protected-CI build provisioning.
use coglet_hub::build::{Builder, Profile, R3Config, Target};
use serde_json::{Value, json};
use std::{fs, io::Write, os::unix::fs::OpenOptionsExt};
use tempfile::TempDir;
#[path = "../build/fixture.rs"]
mod fixture;
pub use fixture::hash;
use fixture::{Fixture, WAT, source_tree};
fn fixture() -> Fixture {
    fixture::fixture_with_version(WAT, None, "1.0")
}
fn profile(f: &Fixture, config: R3Config, coglet: &str, device: &str) -> (Target, Profile) {
    let source = fs::read(f.dir.path().join("guest.wat")).unwrap();
    let manifest = fs::read(f.dir.path().join("manifest.json")).unwrap();
    let output = coglet_transform::rewrite(
        &wat::parse_bytes(&source).unwrap(),
        &coglet_transform::Pins::default(),
    )
    .unwrap()
    .output;
    (
        Target {
            source_root: f.dir.path().into(),
            coglet: coglet.into(),
            device: device.into(),
        },
        Profile::r3_wat(
            "r3-live-reviewed",
            hash(&source),
            hash(&manifest),
            hash(&output),
            config,
        ),
    )
}
use coglet_hub::build::operator::{NativeWorldSuite, WorldCase, WorldDeployment};

pub fn deployment() -> WorldDeployment {
    let python = std::path::PathBuf::from(
        std::env::var_os("COGLET_WORLD_PYTHON").expect("protected dedicated Python venv required"),
    );
    let mut tools = WorldDeployment {
        root: std::env::var_os("COGLET_WORLD_ROOT")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../..")
                    .canonicalize()
                    .unwrap()
            }),
        environment: python.parent().unwrap().parent().unwrap().into(),
        python,
        daemon: std::env::var_os("COGLET_SANDBOX_DAEMON")
            .expect("actual native daemon required")
            .into(),
        proof: std::env::var_os("COGLET_SANDBOX_PROOF")
            .expect("actual independent replay required")
            .into(),
        sha256: String::new(),
    };
    // Test-owned protected provisioning, not a request-selected identity.
    tools.sha256 = tools.identity().unwrap();
    tools
}
pub fn suite(tools: WorldDeployment, world: &str, minimum_actions: u32) -> NativeWorldSuite {
    NativeWorldSuite::new(
        "native-world-v1".into(),
        tools,
        WorldCase {
            world: world.into(),
            seed: 42,
            max_steps: 16,
            minimum_actions,
        },
    )
    .unwrap()
}
pub fn live_build(world: &str, coglet: &str, device: &str) -> (Fixture, TempDir) {
    live_build_variant(world, coglet, device, false)
}
pub fn live_build_variant(
    world: &str,
    coglet: &str,
    device: &str,
    reverse: bool,
) -> (Fixture, TempDir) {
    live_build_with_pins(world, coglet, device, reverse, 0, 0)
}
// Shared file also compiles in the component-only m3_world target.
#[allow(dead_code)]
pub fn live_build_identity_variant(world: &str, coglet: &str, device: &str) -> (Fixture, TempDir) {
    live_build_with_pins(world, coglet, device, false, 1, 0)
}
#[allow(dead_code)]
pub fn live_build_state_variant(
    world: &str,
    coglet: &str,
    device: &str,
    version: u8,
) -> (Fixture, TempDir) {
    assert!(matches!(version, 1 | 2));
    live_build_with_pins(world, coglet, device, false, 0, version)
}
fn live_build_with_pins(
    world: &str,
    coglet: &str,
    device: &str,
    reverse: bool,
    identity_offset: u64,
    state_version: u8,
) -> (Fixture, TempDir) {
    let mut f = fixture();
    let protected = tempfile::tempdir().unwrap();
    let mut manifest: Value =
        serde_json::from_slice(&fs::read(f.dir.path().join("manifest.json")).unwrap()).unwrap();
    manifest["id"] = json!(coglet);
    fs::write(
        f.dir.path().join("manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    let source_path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sim/guests/bounded_pilot.rs");
    fs::copy(&source_path, f.dir.path().join("pilot.rs")).unwrap();
    fs::copy(
        source_path.with_file_name("bounded_state.rs"),
        f.dir.path().join("bounded_state.rs"),
    )
    .unwrap();
    let compiler = std::process::Command::new("rustc")
        .arg("-vV")
        .output()
        .unwrap();
    assert!(compiler.status.success());
    fs::write(f.dir.path().join("pilot-rustc.txt"), compiler.stdout).unwrap();
    let wasm_path = protected.path().join("pilot.wasm");
    let arguments = [
        "--edition",
        "2024",
        "--crate-type=cdylib",
        "--target",
        "wasm32-unknown-unknown",
        "-C",
        "opt-level=z",
        "-C",
        "lto=fat",
        "-C",
        "panic=abort",
        "-C",
        "strip=symbols",
        "-C",
        "link-arg=--max-memory=131072",
        "-C",
        "link-arg=-zstack-size=16384",
    ];
    fs::write(
        f.dir.path().join("pilot-recipe.json"),
        serde_json::to_vec(&json!({
            "compiler":"pilot-rustc.txt","arguments":arguments,"source":"pilot.rs",
            "output":"guest.wat","COGLET_PILOT_ID":manifest["id"],
            "COGLET_PILOT_REVERSE_GRIDBOT":if reverse {"1"} else {"0"},
            "COGLET_PILOT_ACTION_ID_OFFSET":identity_offset,
            "COGLET_PILOT_STATE_VERSION":state_version, "state_source":"bounded_state.rs"
        }))
        .unwrap(),
    )
    .unwrap();
    let compiled = std::process::Command::new("rustc")
        .args(arguments)
        .arg(f.dir.path().join("pilot.rs"))
        .arg("-o")
        .arg(&wasm_path)
        .env("COGLET_PILOT_ID", manifest["id"].as_str().unwrap())
        .env(
            "COGLET_PILOT_REVERSE_GRIDBOT",
            if reverse { "1" } else { "0" },
        )
        .env("COGLET_PILOT_ACTION_ID_OFFSET", identity_offset.to_string())
        .env("COGLET_PILOT_STATE_VERSION", state_version.to_string())
        .status()
        .unwrap();
    assert!(compiled.success(), "actual bounded Rust source compilation");
    let wasm = fs::read(wasm_path).unwrap();
    assert!(wasm.starts_with(b"\0asm") && wasm.len() <= 65536);
    fs::write(f.dir.path().join("guest.wat"), wasm).unwrap();
    let mut manifest: Value =
        serde_json::from_slice(&fs::read(f.dir.path().join("manifest.json")).unwrap()).unwrap();
    manifest["subscriptions"] = json!([format!("sim.{world}_state")]);
    manifest["required_capabilities"] = json!([format!(
        "sim.{world}_{}",
        if world == "gridbot" { "move" } else { "force" }
    )]);
    manifest["exclusive_outputs"] = json!([]);
    manifest["budgets"]["compute_mode"] = json!("wamr-2.4.3-fast-cumulative-v1");
    manifest["budgets"]["compute"] = json!(100_000_000);
    manifest["budgets"]["wall_time_us"] = json!(2_000_000);
    manifest["budgets"]["host_bytes"] = json!(1_000_000);
    fs::write(
        f.dir.path().join("manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    // Keep the complete exact compiler inputs without making the existing
    // 64 KiB policy-local applied-provenance frame carry uncompressed Rust
    // text twice through code-file hex and patch JSON. This is qualification
    // source packaging BEFORE the build tree is pinned, never a digest rewrite.
    let staged = protected.path().join("source");
    fs::create_dir(&staged).unwrap();
    let mut archives = serde_json::Map::new();
    for entry in fs::read_dir(f.dir.path()).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().into_string().unwrap();
        if matches!(name.as_str(), "pilot.rs" | "bounded_state.rs") {
            let raw = fs::read(entry.path()).unwrap();
            let compressed = std::process::Command::new("gzip")
                .args(["-n", "-9", "-c"])
                .arg(entry.path())
                .output()
                .unwrap();
            assert!(
                compressed.status.success(),
                "lossless compiler-source packaging"
            );
            let path = format!("{name}.gz");
            fs::write(staged.join(&path), &compressed.stdout).unwrap();
            let decoded = std::process::Command::new("gzip")
                .arg("-dc")
                .arg(staged.join(&path))
                .output()
                .unwrap();
            assert!(decoded.status.success());
            assert_eq!(decoded.stdout, raw, "exact ORIGINAL rustc input bytes");
            archives.insert(
                name,
                json!({"path":path,"sha256":hash(&raw),
                "archive_sha256":hash(&compressed.stdout),"bytes":raw.len()}),
            );
        } else {
            fs::copy(entry.path(), staged.join(name)).unwrap();
        }
    }
    let recipe_path = staged.join("pilot-recipe.json");
    let mut recipe: Value = serde_json::from_slice(&fs::read(&recipe_path).unwrap()).unwrap();
    recipe["source_encoding"] = json!("gzip");
    recipe["source_archives"] = json!(archives);
    let recipe = serde_json::to_vec(&recipe).unwrap();
    fs::write(&recipe_path, &recipe).unwrap();
    // Retained raw source/recipe evidence remains available at f.dir for native
    // matrix diagnostics; the Builder consumes only the explicit staged root.
    fs::write(f.dir.path().join("pilot-recipe.json"), &recipe).unwrap();
    f.request.source_tree = source_tree(&staged);
    f.request.profile_id = "r3-live-reviewed".into();
    let pins: Value = serde_json::from_str(include_str!("../build/qualified-ci.json")).unwrap();
    let mut trust: coglet_transform::TrustRoot =
        serde_json::from_value(pins["trust"].clone()).unwrap();
    if let Some(client) = std::env::var_os("COGLET_R3_GITHUB_CLIENT") {
        trust.github_client = client.into();
    }
    let issuer = ed25519_dalek::SigningKey::from_bytes(&iroh::SecretKey::generate().to_bytes());
    let secret_path = protected.path().join("issuer.secret");
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&secret_path)
        .unwrap();
    file.write_all(&issuer.to_bytes()).unwrap();
    drop(file);
    let config = R3Config {
        trust,
        run_id: pins["run_id"].as_u64().unwrap(),
        run_attempt: 1,
        issuer_secret_file: secret_path,
        issuer: hex::encode(issuer.verifying_key().as_bytes()),
        engine_gate_sha256: pins["engine_gates"]["x86_64"].as_str().unwrap().into(),
    };
    let (mut target, profile) = profile(&f, config, coglet, device);
    target.source_root = staged;
    f.builder = Builder::new(target, profile).expect("genuine pinned CI, not fixture evidence");
    (f, protected)
}
