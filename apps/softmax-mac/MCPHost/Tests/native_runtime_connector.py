#!/usr/bin/env python3
"""Qualify reciprocal runtime authentication using exact production Rust modules.

Run on macOS in a signing-capable context, with an explicitly selected existing
Developer ID SHA-1. No keychain changes, credentials, MCP tools, or grants. A tiny
private Cargo harness compiles the repository's connector AND OutputGate files
without copying/reimplementing either. It is not the daemon/app integration.
"""
import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

from native_host_auth import command, require, start_helper, stop_helper, team_id

PROBE = r'''
use std::{io::Read, path::Path, time::Duration};
type Result<T> = std::result::Result<T, String>;
#[path = "OUTPUT_GATE"] mod output_lease;
use output_lease::OutputGate;
#[path = "CONNECTOR"] mod mcp_connector;
fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).is_some_and(|arg| arg.starts_with("--custody-")) {
        custody_proof(&args[1]);
        println!("CUSTODY_OK {}", args[1]);
        return;
    }
    // Actual executable bootstrap, before starting any launch-capable runtime.
    let custody = mcp_connector::install_process_custody().expect("bootstrap custody");
    assert_eq!(args.len(), 6);
    let token: [u8;32] = std::fs::read(&args[2]).unwrap().try_into().unwrap();
    let gate = OutputGate::new_closed();
    if args[5] == "open" { gate.enable().unwrap(); }
    let policy = mcp_connector::MCPPeerPolicy { uid: args[4].parse().unwrap(), team_id: args[3].clone() };
    let mut stream = match mcp_connector::connect_mcp(&custody, Path::new(&args[1]), &token, &policy, &gate, Duration::from_secs(2)) {
        Ok(value) => value,
        Err(_) => { std::process::exit(23); }
    };
    stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let mut size = [0u8;4]; stream.read_exact(&mut size).unwrap();
    let n = u32::from_be_bytes(size) as usize; assert!(n > 0 && n <= 1_048_576);
    let mut body = vec![0u8;n]; stream.read_exact(&mut body).unwrap();
    use std::io::Write;
    std::io::stdout().write_all(&size).unwrap();
    std::io::stdout().write_all(&body).unwrap();
}
unsafe extern "C" { fn custody_launch_probe(kind: libc::c_int) -> libc::c_int; }
fn launch(kind: i32) -> i32 { unsafe { custody_launch_probe(kind) } }
fn custody_proof(mode: &str) {
    if let Some(kind) = mode.strip_prefix("--custody-before-") {
        // exec and SETEXEC replace this isolated process with /usr/bin/true.
        assert_eq!(launch(kind.parse().unwrap()), 0);
    } else if mode == "--custody-installed" {
        let _custody = mcp_connector::install_process_custody().unwrap();
        let _repeat = mcp_connector::install_process_custody().unwrap();
        for kind in 0..5 { assert_eq!(launch(kind), libc::EPERM, "main kind {kind}"); }
        std::thread::spawn(|| {
            // Cached success remains valid in a newly created thread, while
            // native process launch is irreversibly forbidden on that thread.
            let _witness = mcp_connector::install_process_custody().unwrap();
            for kind in 0..5 { assert_eq!(launch(kind), libc::EPERM, "worker kind {kind}"); }
        }).join().unwrap();
    } else if mode == "--custody-reject-multithread" {
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || { rx.recv().unwrap(); });
        assert!(mcp_connector::install_process_custody().is_err());
        tx.send(()).unwrap(); worker.join().unwrap();
        assert!(mcp_connector::install_process_custody().is_err()); // sticky failure
        assert_eq!(launch(2), 0); // refusal did NOT install policy as a side effect
    } else if mode == "--custody-reject-worker" {
        std::thread::spawn(|| assert!(mcp_connector::install_process_custody().is_err()))
            .join().unwrap();
        assert!(mcp_connector::install_process_custody().is_err());
        assert_eq!(launch(2), 0);
    } else { panic!("unknown custody proof mode"); }
}
'''

# Native syscall probes are C so vfork's child performs only the required _exit,
# without returning through Rust or modifying shared stack state. Positive exec
# controls run in their own process; if a denied exec unexpectedly succeeds the
# parent rejects the missing proof marker rather than reporting a pass.
CUSTODY_PROBE = r'''
#include <errno.h>
#include <spawn.h>
#include <sys/wait.h>
#include <unistd.h>
extern char **environ;
int custody_launch_probe(int kind) {
    pid_t pid;
    if (kind == 0 || kind == 1) {
        errno = 0;
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
        pid = kind == 0 ? fork() : vfork();
#pragma clang diagnostic pop
        if (pid == 0) _exit(0);
        if (pid < 0) return errno;
    } else {
        char *argv[] = { "/usr/bin/true", NULL };
        if (kind == 3) { execve(argv[0], argv, environ); return errno; }
        posix_spawnattr_t attr;
        int result = posix_spawnattr_init(&attr);
        if (result != 0) return result;
        if (kind == 4) {
            result = posix_spawnattr_setflags(&attr, POSIX_SPAWN_SETEXEC);
            if (result != 0) { posix_spawnattr_destroy(&attr); return result; }
        }
        result = posix_spawn(&pid, argv[0], NULL, &attr, argv, environ);
        posix_spawnattr_destroy(&attr);
        if (result != 0) return result;
    }
    int status;
    while (waitpid(pid, &status, 0) < 0) { if (errno != EINTR) return errno; }
    return WIFEXITED(status) && WEXITSTATUS(status) == 0 ? 0 : ECHILD;
}
'''


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("helper", type=Path, nargs="?")
    parser.add_argument("--signing-identity")
    parser.add_argument("--custody-only", action="store_true",
                        help="run isolated native bootstrap/syscall proofs without signing or a helper")
    args = parser.parse_args()
    require(sys.platform == "darwin", "native connector requires macOS")
    import re
    if not args.custody_only:
        require(args.helper is not None and re.fullmatch(r"[0-9a-fA-F]{40}", args.signing_identity or "") is not None,
                "select a helper and exact existing Developer ID SHA-1")
    repo = Path(__file__).resolve().parents[4]
    sources = repo / "crates/coglet-runtime/src"
    catalogs = repo / "apps/softmax-mac/Resources/Catalogs"
    with tempfile.TemporaryDirectory(prefix="mc-") as temporary:
        root = Path(temporary)
        root.chmod(0o700)
        crate = root / "probe"
        (crate / "src").mkdir(parents=True)
        (crate / "Cargo.toml").write_text('[package]\nname="mcp-native-connector-proof"\nversion="0.0.0"\nedition="2024"\n[dependencies]\nlibc="0.2"\nserde={version="1",features=["derive"]}\nserde_json="1"\n[dev-dependencies]\ntempfile="3"\n[profile.dev]\ndebug=0\nincremental=false\n')
        for name in ("mcp_connector.rs", "output_lease.rs", "mcp_connector_tests.rs", "mcp_connector_native_tests.rs", "mcp_socket_owner.c", "mcp_process_custody.c"):
            print("SOURCE", name, hashlib.sha256((sources / name).read_bytes()).hexdigest(), flush=True)
        source = PROBE.replace("OUTPUT_GATE", str(sources / "output_lease.rs")).replace("CONNECTOR", str(sources / "mcp_connector.rs"))
        (crate / "src/main.rs").write_text(source)
        environment = dict(os.environ, CARGO_TARGET_DIR=str(root / "target"))
        # Compile the exact production C binding as the crate's macOS build.rs
        # does, while keeping this thin native module harness independent of the
        # full daemon dependency graph.
        (root / "custody_probe.c").write_text(CUSTODY_PROBE)
        objects = []
        for index, source in enumerate((sources / "mcp_socket_owner.c", sources / "mcp_process_custody.c", root / "custody_probe.c")):
            obj = root / f"native{index}.o"
            command(["/usr/bin/xcrun", "clang", "-Wall", "-Wextra", "-Werror", "-c", str(source), "-o", str(obj)])
            objects.append(str(obj))
        command(["/usr/bin/ar", "rcs", str(root / "libcoglet_mcp_socket_owner.a"), *objects])
        environment["RUSTFLAGS"] = f"-Lnative={root} -lstatic=coglet_mcp_socket_owner -lsandbox"
        subprocess.run(["cargo", "test", "--manifest-path", str(crate / "Cargo.toml"), "--", "--test-threads=1"], env=environment, check=True, timeout=300)
        subprocess.run(["cargo", "build", "--manifest-path", str(crate / "Cargo.toml")], env=environment, check=True, timeout=120)
        probe = root / "target/debug/mcp-native-connector-proof"
        custody_modes = [f"--custody-before-{kind}" for kind in range(5)] + [
            "--custody-installed", "--custody-reject-multithread", "--custody-reject-worker"]
        for mode in custody_modes:
            result = subprocess.run([str(probe), mode], capture_output=True, timeout=10)
            expected = b"" if mode in ("--custody-before-3", "--custody-before-4") else f"CUSTODY_OK {mode}\n".encode()
            require(result.returncode == 0 and result.stdout == expected and result.stderr == b"",
                    f"{mode}: failed native custody proof: rc={result.returncode}, stdout={result.stdout!r}, stderr={result.stderr!r}")
            print("PASS", mode, flush=True)
        print(f"PASS process custody: {len(custody_modes)} isolated native modes; fork/vfork/spawn/exec/SETEXEC controls and main+worker EPERM", flush=True)
        if args.custody_only:
            return
        assert args.helper is not None
        import cbor2
        command(["/usr/bin/codesign", "--force", "--sign", args.signing_identity,
                 "--identifier", "cogletd", "--options", "runtime", "--timestamp=none", str(probe)])
        team = team_id(probe)
        helpers = root / "Softmax.app/Contents/Helpers"
        resources = helpers.parent / "Resources"
        helpers.mkdir(parents=True)
        resources.mkdir()
        helper = helpers / "SoftmaxMCPHost"
        original = args.helper.resolve(strict=True)
        for name in ("mcp.catalog.v1.json", "mcp.catalog.v1.sha256"):
            shutil.copy2(catalogs / name, resources / name)
        cases = [("foreign-identifier", "NotSoftmaxMCPHost", True, False, team, "open"),
                 ("unhardened-helper", "SoftmaxMCPHost", False, False, team, "open"),
                 ("entitled-helper", "SoftmaxMCPHost", True, True, team, "open"),
                 ("wrong-team-policy", "SoftmaxMCPHost", True, False, "Z000000000" if team != "Z000000000" else "Z000000001", "open"),
                 ("closed-output-gate", "SoftmaxMCPHost", True, False, team, "closed"),
                 ("signed-reciprocal-auth", "SoftmaxMCPHost", True, False, team, "open")]
        entitlements = root / "entitlements.plist"
        entitlements.write_text('<?xml version="1.0"?><!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd"><plist version="1.0"><dict><key>com.apple.security.cs.disable-library-validation</key><true/></dict></plist>')
        for index, (label, identifier, hardened, entitled, selected_team, mode) in enumerate(cases):
            shutil.copy2(original, helper)
            sign = ["/usr/bin/codesign", "--force", "--sign", args.signing_identity,
                    "--identifier", identifier, "--timestamp=none"]
            if hardened:
                sign += ["--options", "runtime"]
            if entitled:
                sign += ["--entitlements", str(entitlements)]
            command(sign + [str(helper)])
            command(["/usr/bin/codesign", "--verify", "--strict", str(helper)])
            proc, sock, token = start_helper(helper, root / f"c{index}", team, "cogletd", os.getuid())
            admitted = label == "signed-reciprocal-auth"
            try:
                result = subprocess.run([str(probe), str(sock), str(token), selected_team, str(os.getuid()), mode], capture_output=True, timeout=8)
                require(result.stderr == b"", f"{label}: unexpected probe diagnostics")
                if admitted:
                    require(result.returncode == 0 and len(result.stdout) >= 5, f"{label}: no hello")
                    n = int.from_bytes(result.stdout[:4], "big")
                    require(n == len(result.stdout) - 4, "incomplete protocol frame")
                    stream = io.BytesIO(result.stdout[4:])
                    hello = cbor2.CBORDecoder(stream).decode()
                    require(stream.read() == b"" and hello["type"] == "hello", "invalid hello")
                    require(hello["body"]["surface"] == "surface:" + "a" * 64, "wrong surface")
                else:
                    require(result.returncode == 23 and result.stdout == b"", f"{label}: native refusal failed")
                    # With a valid token any publication admits this signed cogletd
                    # and terminal EOF exits the helper. Remaining alive proves no
                    # complete bearer escaped; transport tests cover partial sends.
                    time.sleep(0.1)
                    require(proc.poll() is None, f"{label}: helper admitted a refused connector")
                stop_helper(proc, sock, token, graceful=not admitted)
                print("PASS", label, flush=True)
            finally:
                if proc.poll() is None:
                    proc.kill()
                    proc.wait(timeout=5)
        print(f"PASS reciprocal connector: {len(cases)} native cases; no tool dispatch", flush=True)


if __name__ == "__main__":
    main()
