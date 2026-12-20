//! The production app enables hardened runtime without allow-jit. An interpreter
//! must map ordinary guest data without asking Darwin for JIT authority.
#![cfg(all(target_os = "macos", feature = "interpreter"))]
use coglet_engine::{Engine, GuestMemory, Host, Instance, Limits, Result, StepBudget, StepInput};
use coglet_engine_wamr::{COMPUTE_MODE, Wamr};
use std::{
    process::Command,
    time::{Duration, Instant},
};

struct NoHost;
impl Host for NoHost {
    fn call(
        &mut self,
        _: &str,
        _: &str,
        _: &[u64],
        _: &mut dyn GuestMemory,
        _: &mut StepBudget,
    ) -> Result<u32> {
        panic!("unexpected host import")
    }
}

#[test]
fn hardened_interpreter_maps_guest_data_without_jit_authority() {
    const CHILD: &str = "COGLET_HARDENED_MAPPING_CHILD";
    if std::env::var_os(CHILD).is_some() {
        // Assert the child really has CS_RUNTIME, not merely a successful
        // codesign invocation. No JIT or unsigned-executable-memory entitlement.
        unsafe extern "C" {
            fn csops(pid: i32, ops: u32, out: *mut u32, size: usize) -> i32;
        }
        let mut flags = 0u32;
        assert_eq!(unsafe { csops(0, 0, &mut flags, size_of::<u32>()) }, 0);
        assert_ne!(flags & 0x10000, 0, "child lacks CS_RUNTIME");
        let code = wat::parse_str(
            r#"(module
            (memory (export "memory") 1 2)
            (func (export "abi_alloc") (param i32) (result i32) i32.const 0)
            (func (export "handle") (param i32 i32 i64 i64 i64) (result i32)
                i32.const 0 i32.load8_u i32.const 128 i32.ne))"#,
        )
        .unwrap();
        // Two fresh instances also exercise retained module-owner cleanup.
        let engine = Wamr::interpreter();
        for _ in 0..2 {
            let limits = Limits {
                compute_mode: COMPUTE_MODE.into(),
                compute: 100_000,
                memory_pages: 2,
                host_bytes: 4096,
                runtime_bytes: 8 * 1024 * 1024,
                stack_bytes: 64 * 1024,
                deadline: Instant::now() + Duration::from_secs(10),
            };
            let module = engine.load(&code, &limits).unwrap();
            let outcome = engine.instantiate(&module, limits).unwrap().handle(
                StepInput {
                    events: vec![0x80],
                    step: 0,
                    logical_time: 0,
                    seed: 7,
                },
                &mut NoHost,
            );
            assert_eq!(outcome.result, Ok(()), "hardened data mapping failed");
            assert!(outcome.compute_used > 0);
            assert_eq!(outcome.host_bytes_used, 1);
        }
        return;
    }
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root =
        std::env::temp_dir().join(format!("coglet-hardened-{}-{unique}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(root.clone());
    let child = root.join("interpreter-test");
    std::fs::copy(std::env::current_exe().unwrap(), &child).unwrap();
    let signed = Command::new("/usr/bin/codesign")
        .args([
            "--force",
            "--sign",
            "-",
            "--options",
            "runtime",
            "--timestamp=none",
        ])
        .arg(&child)
        .output()
        .unwrap();
    assert!(
        signed.status.success(),
        "{}",
        String::from_utf8_lossy(&signed.stderr)
    );
    let verified = Command::new("/usr/bin/codesign")
        .args(["--verify", "--strict"])
        .arg(&child)
        .output()
        .unwrap();
    assert!(
        verified.status.success(),
        "{}",
        String::from_utf8_lossy(&verified.stderr)
    );
    let entitlements = Command::new("/usr/bin/codesign")
        .args(["--display", "--entitlements", ":-"])
        .arg(&child)
        .output()
        .unwrap();
    assert!(entitlements.status.success());
    let xml = String::from_utf8(entitlements.stdout).unwrap();
    for forbidden in [
        "com.apple.security.cs.allow-jit",
        "com.apple.security.cs.allow-unsigned-executable-memory",
        "com.apple.security.cs.disable-executable-page-protection",
    ] {
        assert!(!xml.contains(forbidden), "test child grants {forbidden}");
    }
    let mut process = Command::new(child)
        .env(CHILD, "1")
        .args([
            "--exact",
            "hardened_interpreter_maps_guest_data_without_jit_authority",
            "--nocapture",
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut expired = false;
    while process.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            expired = true;
            let _ = process.kill();
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let output = process.wait_with_output().unwrap();
    assert!(!expired, "hardened child exceeded 30-second outer deadline");
    assert!(
        output.status.success(),
        "hardened child failed: {}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
