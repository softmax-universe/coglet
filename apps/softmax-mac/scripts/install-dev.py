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


def run(*args):
    return subprocess.run([str(arg) for arg in args], check=True, capture_output=True, text=True)


def verify(app):
    run("codesign", "--verify", "--deep", "--strict", app)
    details = run("codesign", "-dv", "--verbose=4", app).stderr
    if "Authority=" not in details or "Signature=adhoc" in details:
        raise RuntimeError("Refusing to install without a certificate-backed development identity")


def installed_processes(app):
    # Match the kernel's executable path, not argv/process names (which may
    # belong to another checkout or an independent coglet service).
    lib = ctypes.CDLL("/usr/lib/libproc.dylib", use_errno=True)
    lib.proc_pidpath.argtypes = [ctypes.c_int, ctypes.c_void_p, ctypes.c_uint32]
    lib.proc_pidpath.restype = ctypes.c_int
    pids = run("ps", "-axo", "pid=").stdout.split()
    found = []
    for raw in pids:
        pid = int(raw)
        buf = ctypes.create_string_buffer(4096)
        if lib.proc_pidpath(pid, buf, len(buf)) > 0:
            path = os.fsdecode(buf.value)
            if path.startswith(str(app) + "/Contents/"):
                found.append(pid)
    return found


def stop_installed(app):
    deadline = time.monotonic() + 15
    while True:
        pids = installed_processes(app)
        if not pids:
            return
        if time.monotonic() >= deadline:
            raise RuntimeError(f"Installed app/helpers did not stop: {pids}; leaving installation unchanged")
        for pid in pids:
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
    print(f"Installed and verified: {dst}")


if __name__ == "__main__":
    try:
        install(Path(sys.argv[1]))
    except (OSError, RuntimeError, subprocess.CalledProcessError) as error:
        sys.exit(str(error))
