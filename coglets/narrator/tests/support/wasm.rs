//! The compiled narrator guest, after the R3 transform.
use std::{path::PathBuf, process::Command, sync::OnceLock};

pub fn wasm() -> &'static [u8] {
    static WASM: OnceLock<Vec<u8>> = OnceLock::new();
    WASM.get_or_init(build)
}

fn build() -> Vec<u8> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target"))
        .join("narrator-guest");
    assert!(
        Command::new("cargo")
            .current_dir(&root)
            .args([
                "rustc",
                "--locked",
                "-p",
                "coglet-narrator",
                "--lib",
                "--release",
                "--target",
                "wasm32-wasip1",
                "-j",
                "8",
                "--",
                "-C",
                "link-arg=--max-memory=16777216"
            ])
            .env("CARGO_TARGET_DIR", &target)
            .status()
            .unwrap()
            .success()
    );
    let original =
        std::fs::read(target.join("wasm32-wasip1/release/coglet_narrator.wasm")).unwrap();
    coglet_transform::rewrite::rewrite(
        &original,
        &coglet_transform::rewrite::Pins {
            max_bytes: 8 * 1024 * 1024,
            max_ops: 5_000_000,
            ..Default::default()
        },
    )
    .unwrap()
    .output
}
