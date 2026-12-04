//! Explicit native-packaging tool control. Ordinary tests do not install tools.
use std::process::Command;

#[test]
#[ignore = "requires cbindgen 0.29.2 and a C compiler; explicit packaging regression"]
fn generated_c_header_preserves_embedding_declarations() {
    let crate_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let tool = std::env::var_os("CBINDGEN").unwrap_or_else(|| "cbindgen".into());
    let output = Command::new(tool)
        .current_dir(crate_dir.join("../.."))
        .args([
            "--config",
            "crates/coglet-runtime/cbindgen.toml",
            "--crate",
            "coglet-runtime",
        ])
        .output()
        .expect("run pinned cbindgen");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("coglet_runtime.h"), &output.stdout).unwrap();
    // Taking every function's address makes an absent declaration a C error,
    // independently of C's historical implicit-function-call allowances.
    let source = r#"
#include "coglet_runtime.h"
int main(void) {
    (void)&coglet_runtime_configure; (void)&coglet_runtime_start;
    (void)&coglet_runtime_stop; (void)&coglet_runtime_status;
    (void)&coglet_surface_open; (void)&coglet_surface_send;
    (void)&coglet_surface_recv; (void)&coglet_surface_close;
#ifdef COGLET_RUNTIME_TEST_HOOKS
    (void)&coglet_runtime_test_panic; (void)&coglet_surface_test_hold;
    (void)&coglet_surface_test_release; (void)&coglet_surface_test_entries;
    (void)&coglet_surface_test_free_hold; (void)&coglet_surface_test_timings;
#endif
    return 0;
}
"#;
    let src = dir.path().join("probe.c");
    std::fs::write(&src, source).unwrap();
    for hooks in [false, true] {
        let mut cc = Command::new(std::env::var_os("CC").unwrap_or_else(|| "cc".into()));
        cc.args(["-std=c11", "-Werror", "-fsyntax-only"]);
        if hooks {
            cc.arg("-DCOGLET_RUNTIME_TEST_HOOKS");
        }
        let check = cc.arg(&src).output().expect("run C compiler");
        assert!(
            check.status.success(),
            "hooks={hooks}: {}",
            String::from_utf8_lossy(&check.stderr)
        );
    }
}
