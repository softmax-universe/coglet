#!/usr/bin/env python3
"""Transactional local development install; never merge one .app into another."""
import ctypes
import fcntl
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import time

# Share the signing inventory with sign-dev.sh and the release pipeline.
sys.path.insert(0, str(Path(__file__).resolve().parent))
from release import parse_entitlements  # noqa: E402
from release_policy import TEAM, signing_targets  # noqa: E402

KEYCHAIN_ENTITLEMENTS = {
    "com.apple.application-identifier": TEAM + ".com.softmax.app",
    "com.apple.developer.team-identifier": TEAM,
}
GRACEFUL_QUIT_WAIT = 5
QUIT_REQUEST_TIMEOUT = 5
LAUNCH_SERVICES_REGISTER = Path(
    "/System/Library/Frameworks/CoreServices.framework/Frameworks/"
    "LaunchServices.framework/Support/lsregister"
)


def run(*args, text=True):
    return subprocess.run([str(arg) for arg in args], check=True, capture_output=True, text=text)


def verify(app):
    run("codesign", "--verify", "--deep", "--strict", app)
    details = run("codesign", "-dv", "--verbose=4", app).stderr
    if "Authority=" not in details or "Signature=adhoc" in details:
        raise RuntimeError("Refusing to install without a certificate-backed development identity")
    # Release builds keep the device identity in the Data Protection Keychain,
    # which refuses every call (-34018) without these. Development-signed Debug
    # builds use a file store and need neither.
    if any(line.startswith("Authority=Developer ID Application:") for line in details.splitlines()):
        verify_keychain_entitlement(app)

    # --verify accepts any identifier, but peers such as the browser socket
    # refuse a helper that is not signed with its pinned one.
    root = Path(app).resolve()
    for target, _, identifier in signing_targets(root):
        if identifier is None:
            continue
        details = run("codesign", "-dv", "--verbose=4", target).stderr
        if f"Identifier={identifier}" not in details.splitlines():
            raise RuntimeError(f"Refusing to install: {target.relative_to(root)} "
                               f"is not signed with Identifier={identifier}")


def verify_keychain_entitlement(app):
    missing = []
    profile = Path(app) / "Contents/embedded.provisionprofile"
    if not profile.is_file():
        missing.append("Contents/embedded.provisionprofile")
    output = run("codesign", "-d", "--entitlements", "-", "--xml", app, text=False).stdout
    try:
        entitlements = parse_entitlements(output)
    except ValueError:
        entitlements = {}  # Unreadable entitlements prove nothing.
    missing += [f"entitlement {key} = {value}" for key, value in KEYCHAIN_ENTITLEMENTS.items()
                if entitlements.get(key) != value]
    if missing:
        raise RuntimeError(
            "Refusing to install a Developer ID bundle without Keychain access (errSecMissingEntitlement -34018). "
            "Missing: " + "; ".join(missing) + ". Install a signed Softmax release, or sign a Debug build "
            "with an Apple Development identity (SOFTMAX_DEV_SIGNING_IDENTITY).")


def installed_process_paths(app):
    # Match the kernel's executable path, not argv/process names (which may
    # belong to another checkout or an independent coglet service).
    lib = ctypes.CDLL("/usr/lib/libproc.dylib", use_errno=True)
    lib.proc_pidpath.argtypes = [ctypes.c_int, ctypes.c_void_p, ctypes.c_uint32]
    lib.proc_pidpath.restype = ctypes.c_int
    pids = run("ps", "-axo", "pid=").stdout.split()
    found = {}
    for raw in pids:
        pid = int(raw)
        buf = ctypes.create_string_buffer(4096)
        if lib.proc_pidpath(pid, buf, len(buf)) > 0:
            path = os.fsdecode(buf.value)
            if path.startswith(str(app) + "/Contents/"):
                found[pid] = path
    return found


def installed_processes(app):
    return list(installed_process_paths(app))


def main_app_pids(app, paths=None):
    main = str(app) + "/Contents/MacOS/Softmax"
    paths = installed_process_paths(app) if paths is None else paths
    return [pid for pid, path in paths.items() if path == main]


def request_quit(app):
    """Ask AppKit for a clean quit so applicationWillTerminate flushes runtime state."""
    try:
        subprocess.run(
            ["osascript", "-e", "on run argv", "-e", "tell application (item 1 of argv) to quit",
             "-e", "end run", str(app)],
            check=False, capture_output=True, text=True, timeout=QUIT_REQUEST_TIMEOUT)
    except (OSError, subprocess.SubprocessError):
        pass  # Fall back to SIGTERM below.


def refresh_launch_services(source, dst, lsregister=None):
    """Remove the build copy and make the installed app the sole registration.

    The default keeps tests and non-/Applications installs hermetic. Callers or
    tests can explicitly provide an lsregister path to opt in for another
    destination. Each operation is best effort: installation must not fail just
    because LaunchServices is unavailable or temporarily rejects a path.
    """
    source, dst = Path(source), Path(dst)
    if lsregister is None:
        if dst != Path("/Applications/Softmax.app"):
            return
        lsregister = LAUNCH_SERVICES_REGISTER
    lsregister = Path(lsregister)
    if not lsregister.exists() or source.resolve() == dst.resolve():
        return
    for action in ("-u", "-f"):
        try:
            run(lsregister, action, source if action == "-u" else dst)
        except (OSError, subprocess.SubprocessError):
            pass


def stop_installed(app):
    # SIGTERM does not run AppKit termination handling, so the runtime would
    # leave surface/ledger.cbor killed=true ("Unclean surface restart"). Ask the
    # main app to quit first and give it and its helpers time to shut down.
    if main_app_pids(app):
        request_quit(app)
        quit_deadline = time.monotonic() + GRACEFUL_QUIT_WAIT
        while installed_processes(app) and time.monotonic() < quit_deadline:
            time.sleep(0.2)
    deadline = time.monotonic() + 15
    while True:
        paths = installed_process_paths(app)
        if not paths:
            return
        if time.monotonic() >= deadline:
            raise RuntimeError(f"Installed app/helpers did not stop: {list(paths)}; leaving installation unchanged")
        # Terminate the main app before its helpers so it can stop them itself.
        main = main_app_pids(app, paths)
        for pid in main or list(paths):
            # Recheck ownership immediately before each graceful termination.
            if pid in installed_processes(app):
                try:
                    os.kill(pid, signal.SIGTERM)
                except ProcessLookupError:
                    pass
        time.sleep(0.2)


def install(source, dst=Path("/Applications/Softmax.app")):
    source, dst = Path(source), Path(dst)
    stage, prev = Path(str(dst) + ".next"), Path(str(dst) + ".prev")
    # A persistent sibling lock serializes concurrent local installers. Do not
    # unlink it: another waiter may already hold the same inode open.
    with open(str(dst) + ".install.lock", "a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        if any(p.exists() or p.is_symlink() for p in (stage, prev)):
            raise RuntimeError("Stale .next/.prev found; inspect/recover them before installing")
        if dst.is_symlink() or (dst.exists() and not dst.is_dir()):
            raise RuntimeError("Install destination must be an app directory, not a symlink/file")
        verify(source)
        try:
            run("ditto", source, stage)
            verify(stage)
            stop_installed(dst)
            had_previous = dst.exists()
            if had_previous:
                dst.rename(prev)
            try:
                # dst is absent here. rename must never nest .next in an app.
                stage.rename(dst)
                verify(dst)
            except BaseException:
                if dst.exists():
                    dst.rename(stage)
                if had_previous:
                    prev.rename(dst)
                raise
            if had_previous:
                shutil.rmtree(prev)
        finally:
            if stage.exists():
                shutil.rmtree(stage)
        refresh_launch_services(source, dst)
    print(f"Installed and verified: {dst}")


if __name__ == "__main__":
    try:
        install(Path(sys.argv[1]))
    except (OSError, RuntimeError, ValueError, subprocess.CalledProcessError) as error:
        sys.exit(str(error))
