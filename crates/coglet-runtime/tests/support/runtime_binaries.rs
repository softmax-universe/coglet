// Exact-source executable acquisition for downstream composition tests.
// Called at test execution (after Cargo releases its build lock), never build.rs.
fn runtime_binary(name: &str) -> std::path::PathBuf {
    // Owning-package tests already receive exact artifacts from Cargo.
    let built = match name {
        "cogletd" => option_env!("CARGO_BIN_EXE_cogletd"),
        "coglet-runtime-git-validator" => option_env!("CARGO_BIN_EXE_coglet-runtime-git-validator"),
        _ => None,
    };
    if let Some(path) = built {
        return path.into();
    }
    static BINARIES: std::sync::OnceLock<std::collections::BTreeMap<String, std::path::PathBuf>> =
        std::sync::OnceLock::new();
    BINARIES.get_or_init(|| {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut cargo = std::process::Command::new(env!("CARGO"));
        // `cargo test` describes the test's own package in these variables. ring's build
        // script names them in rerun-if-env-changed, so a build that inherits them rebuilds
        // ring and everything above it, and so does the next ordinary build in this target/.
        for (name, _) in std::env::vars_os() {
            if name.to_str().is_some_and(|n| n.starts_with("CARGO_PKG_") || n.starts_with("CARGO_MANIFEST_")) {
                cargo.env_remove(name);
            }
        }
        let output = cargo
            .current_dir(root)
            .args(["build", "--locked", "-p", "coglet-runtime", "--features", "native-engine",
                   "--bin", "cogletd", "--bin", "coglet-runtime-git-validator", "--message-format=json"])
            .output().expect("build exact Runtime fixture binaries");
        assert!(output.status.success(), "Runtime fixture build failed: {}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).expect("Cargo JSON UTF-8").lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .filter(|v| v["reason"] == "compiler-artifact")
            .filter_map(|v| Some((v["target"]["name"].as_str()?.to_owned(), std::path::PathBuf::from(v["executable"].as_str()?))))
            .collect()
    }).get(name).unwrap_or_else(|| panic!("Runtime executable not built: {name}")).clone()
}
