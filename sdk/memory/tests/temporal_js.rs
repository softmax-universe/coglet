//! Runs the JS mirror's `node --test` suite (incl. the byte-parity fixture) under cargo so the
//! Rust CI lane covers it. Skipped, loudly, when `node` is not installed.
use std::process::Command;

#[test]
fn js_mirror_suite_passes() {
    let dir = env!("CARGO_MANIFEST_DIR");
    let out = match Command::new("node")
        .args(["--test", "temporal-compression.test.mjs"])
        .current_dir(dir)
        .output()
    {
        Ok(out) => out,
        Err(e) => {
            eprintln!("SKIP js_mirror_suite_passes: node unavailable ({e})");
            return;
        }
    };
    assert!(
        out.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
