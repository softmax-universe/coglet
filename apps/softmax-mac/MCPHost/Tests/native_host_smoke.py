#!/usr/bin/env python3
"""Negative native MCP helper smoke proof; no signing key, network or UI actions.

Run on macOS after `swift build --package-path apps/softmax-mac/MCPHost`:
  python3 apps/softmax-mac/MCPHost/Tests/native_host_smoke.py <helper-binary>
This tests refusal of an unsigned/foreign peer and app-lifeline cleanup, NOT
successful signed auth, bearer-only refusal or native confirmation UI. All state
stays in private scratch.
"""
import json
import os
from pathlib import Path
import shutil
import signal
import socket
import stat
import subprocess
import sys
import tempfile
import time


def wait_for(predicate, proc, seconds=10):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if proc.poll() is not None:
            raise AssertionError(f"helper exited before socket ready: {proc.returncode}")
        if predicate():
            return
        time.sleep(0.02)
    raise AssertionError("helper startup deadline exceeded")


def main():
    if sys.platform != "darwin":
        raise SystemExit("native smoke requires macOS; not a portable qualification")
    binary = Path(sys.argv[1]).resolve(strict=True)
    catalogs = Path(__file__).resolve().parents[2] / "Resources" / "Catalogs"
    # Keep UDS path below macOS sockaddr_un's 104-byte bound.
    with tempfile.TemporaryDirectory(prefix="mcp-") as scratch:
        root = Path(scratch)
        root.chmod(0o700)
        bundle = root / "Softmax.app" / "Contents"
        helpers = bundle / "Helpers"
        resources = bundle / "Resources"
        helpers.mkdir(parents=True)
        resources.mkdir()
        helper = helpers / "SoftmaxMCPHost"
        shutil.copy2(binary, helper)
        for name in ("mcp.catalog.v1.json", "mcp.catalog.v1.sha256"):
            shutil.copy2(catalogs / name, resources / name)
        for label, uid in (("startup-stop", os.getuid()), ("lifeline-eof", os.getuid()),
                           ("lifeline-data", os.getuid()), ("lifeline-invalid", os.getuid()),
                           ("lifeline-early-eof", os.getuid()), ("foreign-identity", os.getuid()),
                           ("wrong-uid", os.getuid() + 1), ("untrusted-deployment", os.getuid())):
            case = root / label
            case.mkdir(mode=0o700)
            config = {
                "identity": "surface:" + "a" * 64, "owner": "coglet:" + "b" * 64,
                "runtimeUID": uid, "teamID": "TESTTEAM00",
                "runtimeSigningIdentifier": "com.softmax.cogletd",
                "runDirectory": str(case / "run"), "ledgerDirectory": str(case / "ledger"),
                "newIdentity": True, "grants": {"operations": [], "expires": 600000000},
                "pins": [], "localServers": [], "managedServers": [],
            }
            if label == "untrusted-deployment":
                # A copied helper with caller-controlled resources/config must
                # never acquire credential authority just because modes are600.
                config.update(managedServers=[{"id": "gmail", "allowedHosts": ["127.0.0.1"]}],
                              leaseEndpoint="https://127.0.0.1:1/v1/mcp/lease",
                              keychainService="com.softmax.mcp.node", keychainAccount="nonexistent-smoke-node")
            path = case / "host.json"
            path.write_text(json.dumps(config))
            path.chmod(0o600)
            with (case / "stderr").open("wb") as stderr:
                supervised = label.startswith("lifeline-")
                args = [str(helper), str(path)] + (["--parent-lifeline"] if supervised else [])
                dead_reader = None
                stdin = subprocess.PIPE if supervised and label != "lifeline-invalid" else subprocess.DEVNULL
                if label == "lifeline-early-eof":
                    dead_reader, writer = os.pipe()
                    os.close(writer)  # EOF must precede spawn, not race startup.
                    stdin = dead_reader
                try:
                    proc = subprocess.Popen(args, stdin=stdin, stdout=subprocess.DEVNULL, stderr=stderr)
                finally:
                    if dead_reader is not None:
                        os.close(dead_reader)
                try:
                    sock = case / "run" / "mcp.sock"
                    token = case / "run" / "mcp.token"
                    if label in ("lifeline-invalid", "lifeline-early-eof"):
                        if proc.stdin is not None:
                            proc.stdin.close()
                        assert proc.wait(timeout=5) == 1
                        assert not sock.exists() and not token.exists()
                        assert not (case / "ledger").exists()
                        print(f"PASS {label}: invalid or already-dead owner refused before ledger/socket publication")
                        continue
                    if label == "untrusted-deployment":
                        assert proc.wait(timeout=5) == 1
                        assert not sock.exists() and not token.exists()
                        assert not (case / "ledger").exists()
                        print("PASS untrusted-deployment: startup refused (credential lookup ordering is tested separately)")
                        continue
                    wait_for(lambda: sock.exists() and token.exists(), proc)
                    if label in ("lifeline-eof", "lifeline-data"):
                        assert proc.stdin is not None
                        if label == "lifeline-data":
                            proc.stdin.write(b"not-a-command")
                            proc.stdin.flush()
                        else:
                            proc.stdin.close()
                        assert proc.wait(timeout=5) == 0
                        assert not sock.exists() and not token.exists()
                        print(f"PASS {label}: owner pipe revocation exits and removes socket/token without SIGTERM")
                        continue
                    if label == "startup-stop":
                        # No authentication attempt or readiness sleep: stop as
                        # soon as the socket is observable, including startup.
                        proc.send_signal(signal.SIGTERM)
                        assert proc.wait(timeout=5) == 0
                        assert not sock.exists() and not token.exists()
                        print("PASS startup-stop: immediate SIGTERM after socket publication cleans up")
                        continue
                    assert stat.S_IMODE(sock.stat().st_mode) == 0o600
                    assert stat.S_IMODE(token.stat().st_mode) == 0o600
                    assert stat.S_IMODE(sock.parent.stat().st_mode) == 0o700
                    assert len(token.read_bytes()) == 32
                    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as peer:
                        peer.settimeout(2)
                        peer.connect(str(sock))
                        # No valid code signature: no hello/capabilities may be sent,
                        # even though this same-UID test process can read the token.
                        try:
                            peer.sendall(token.read_bytes())
                            received = peer.recv(1024)
                        except (ConnectionResetError, BrokenPipeError):
                            received = b""
                        assert received == b"", "unauthenticated peer received protocol bytes"
                    assert proc.poll() is None, "one refused peer killed the helper"
                    proc.send_signal(signal.SIGTERM)
                    assert proc.wait(timeout=5) == 0
                    assert not sock.exists() and not token.exists()
                    print(f"PASS {label}: 0600 socket/token, no unauthenticated hello, SIGTERM cleanup")
                finally:
                    if proc.stdin is not None:
                        proc.stdin.close()
                    if proc.poll() is None:
                        proc.kill()
                        proc.wait(timeout=5)


if __name__ == "__main__":
    main()
