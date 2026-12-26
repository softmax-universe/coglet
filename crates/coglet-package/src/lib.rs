//! Unsigned local packages: `step.wasm` (R3-rewritten), `manifest.json` and
//! `provenance.cbor`. `coglet build` and the `coglet-package` binary both write
//! them here; they differ only in how they admit the rewritten module.
use anyhow::{Context, Result, ensure};
use coglet_engine::{Limits, nancanon};
use coglet_extension_catalog::{cbor, digest};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
    time::Instant,
};

pub const MAX_FILE: u64 = 64 * 1024 * 1024;
const MAX_CODE: usize = 4 * 1024 * 1024;

pub fn read(path: &Path, limit: u64) -> Result<Vec<u8>> {
    read_checked(path, limit, false)
}
pub fn read_private(path: &Path, limit: u64) -> Result<Vec<u8>> {
    read_checked(path, limit, true)
}
fn read_checked(path: &Path, limit: u64, private: bool) -> Result<Vec<u8>> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options
        .open(path)
        .with_context(|| format!("open {}", path.display()))?;
    let metadata = file.metadata()?;
    ensure!(metadata.is_file(), "not a regular file: {}", path.display());
    if private {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            ensure!(
                metadata.mode() & 0o077 == 0 && metadata.uid() == unsafe { libc::geteuid() },
                "secret file must be owned by this user and private (chmod 600)"
            );
        }
    }
    let mut raw = Vec::new();
    file.take(limit + 1).read_to_end(&mut raw)?;
    ensure!(
        raw.len() as u64 <= limit,
        "file exceeds {limit} bytes: {}",
        path.display()
    );
    Ok(raw)
}
pub fn read_json(path: &Path) -> Result<Value> {
    serde_json::from_slice(&read(path, MAX_FILE)?)
        .with_context(|| format!("JSON {}", path.display()))
}
pub fn checked(rule: &str, v: &Value) -> Result<()> {
    let raw = cbor(v).map_err(anyhow::Error::msg)?;
    coglet_types::decode(rule, &raw)
        .map(|_| ())
        .map_err(anyhow::Error::msg)
        .with_context(|| format!("invalid {rule}"))
}
pub fn private_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(path)
        .with_context(|| format!("publish {} (will not overwrite)", path.display()))?;
    fs::File::open(parent)?.sync_all()?;
    Ok(())
}

/// The engine-independent ABI, R3, import and memory admission that every real
/// engine shares. It applies no engine's compute mode and compiles nothing, so the
/// host's own load of the package stays the final check.
pub fn admit(code: &[u8], manifest: &Value) -> Result<()> {
    let pages = manifest["budgets"]["memory_pages"]
        .as_u64()
        .context("manifest memory_pages")?;
    // Admission reads only the two size limits.
    let limits = Limits {
        compute_mode: String::new(),
        compute: 0,
        memory_pages: u32::try_from(pages).context("manifest memory_pages")?,
        host_bytes: 0,
        runtime_bytes: 4 * MAX_CODE as u32,
        stack_bytes: 0,
        deadline: Instant::now(),
    };
    coglet_engine::admission::admit(code, &limits).context("module not admitted")
}

/// Publish an unsigned local package, never a signed hub artifact.
/// source_tree/recipe/policy are mandatory, not synthesized provenance.
/// `admit` must accept the rewritten module before anything is written.
pub fn build(
    wasm: &Path,
    manifest: &Path,
    source_tree: &str,
    recipe: &Path,
    policy: &Path,
    output: &Path,
    admit: impl FnOnce(&[u8], &Value) -> Result<()>,
) -> Result<Value> {
    let manifest = read_json(manifest)?;
    checked("manifest", &manifest)?;
    checked("hub-hash", &json!(source_tree))?;
    ensure!(!output.exists(), "output already exists");
    let original = read(wasm, MAX_CODE as u64)?;
    let recipe = read(recipe, 1024 * 1024)?;
    let policy = read(policy, 1024 * 1024)?;
    wasmparser::Validator::new()
        .validate_all(&original)
        .context("invalid Wasm")?;
    let (code, _) = nancanon::canonicalize(&original)?;
    ensure!(code.len() <= MAX_CODE, "rewritten module exceeds 4 MiB");
    // Independently validate the rewrite and the caller's ABI/budget policy.
    admit(&code, &manifest)?;
    let provenance = json!({"version":"2.0", "source_tree":source_tree,
        "recipe_sha256":digest(&recipe),"policy_sha256":digest(&policy),
        "transform_sha256":digest(include_bytes!("../../coglet-engine/src/nancanon.rs")),
        "original_sha256":digest(&original),"rewritten_sha256":digest(&code)});
    checked("hub-build-record", &provenance)?;
    // Stage complete, fsynced pins before reserving a new destination. Errors
    // clean our partial directory. A crash may leave an incomplete package;
    // readers require every pin and never interpret it as successful publication.
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let stage = tempfile::Builder::new()
        .prefix(".coglet-build-")
        .tempdir_in(parent)?;
    private_file(&stage.path().join("step.wasm"), &code)?;
    private_file(
        &stage.path().join("manifest.json"),
        &serde_json::to_vec(&manifest)?,
    )?;
    private_file(
        &stage.path().join("provenance.cbor"),
        &cbor(&provenance).map_err(anyhow::Error::msg)?,
    )?;
    // persist_noclobber applies to files, not directories. Reserve the destination
    // with create_dir, then rename each entry; readers require all three pins.
    fs::create_dir(output)?;
    let publication = (|| -> Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(output, fs::Permissions::from_mode(0o700))?;
        }
        for name in ["step.wasm", "manifest.json", "provenance.cbor"] {
            fs::rename(stage.path().join(name), output.join(name))?;
        }
        fs::File::open(output)?.sync_all()?;
        fs::File::open(parent)?.sync_all()?;
        Ok(())
    })();
    if publication.is_err() {
        let _ = fs::remove_dir_all(output);
    }
    publication?;
    Ok(json!({"coglet":manifest["id"],"code_hash":digest(&code),"package":output,"signed":false}))
}
