use coglet_hub::build::{BuildRequest, Builder, Profile, Target};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, path::Path};
use tempfile::TempDir;

pub fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
/// ADR-0035 code tree hash of a flat plain source directory (no Git involved).
pub fn source_tree(dir: &Path) -> String {
    let files: BTreeMap<String, String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            (
                entry.file_name().into_string().unwrap(),
                hex::encode(fs::read(entry.path()).unwrap()),
            )
        })
        .collect();
    coglet_proto::manage_patch::code_tree_hash(&files).unwrap()
}
pub const WAT: &str = "(module (memory (export \"memory\") 1 2) (func (export \"abi_alloc\") (param i32) (result i32) i32.const 0) (func (export \"handle\") (param i32 i32 i64 i64 i64) (result i32) i32.const 0))";
pub struct Fixture {
    // Owns the temporary tree even in tests which only use its builder.
    #[allow(dead_code)]
    pub dir: TempDir,
    pub builder: Builder,
    pub request: BuildRequest,
}
pub fn fixture_with_version(wat: &str, output_pin: Option<&str>, version: &str) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let coglet = format!("coglet:{}", iroh::SecretKey::from_bytes(&[7; 32]).public());
    let manifest = json!({"version":version,"id":coglet,"subscriptions":[],"required_capabilities":[],"exclusive_outputs":[],"budgets":{"compute":10000,"compute_mode":"wamr.interpreter","memory_pages":2,"wall_time_us":100000,"max_events":16,"host_bytes":65536}});
    fs::write(dir.path().join("guest.wat"), wat).unwrap();
    fs::write(
        dir.path().join("manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    let source_tree = source_tree(dir.path());
    let output_hash = hash(&wat::parse_str(wat).unwrap());
    let profile = Profile::integer_wat(
        "integer-v1",
        hash(wat.as_bytes()),
        hash(&serde_json::to_vec(&manifest).unwrap()),
        output_pin.unwrap_or(&output_hash).into(),
    );
    let target = Target {
        source_root: dir.path().into(),
        coglet,
        device: iroh::SecretKey::from_bytes(&[9; 32]).public().to_string(),
    };
    let builder = Builder::new(target, profile).unwrap();
    Fixture {
        dir,
        builder,
        request: BuildRequest {
            source_tree,
            profile_id: "integer-v1".into(),
        },
    }
}
