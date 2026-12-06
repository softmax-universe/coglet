#!/usr/bin/env python3
"""Test-only CBOR diagnostic bridge to the actual local-1 Unix operator.

This does not implement publication or return fixture replies. The selected Rust
fixture owns the real listener, protected builder, native receiver, and durable
post-EOF oracles. A successful terminal reply alone is insufficient: child exit
and its exact named test PASS are mandatory. No request IDs/identities are remapped.
"""
import json
import os
from pathlib import Path
import shutil
import signal
import socket
import struct
import stat
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "conformance"))
sys.path.insert(0, str(Path(__file__).resolve().parent))
from wire import decode, encode
from router2_publication_probe import verify_trace


def read_exact(stream, count):
    chunks = bytearray()
    while len(chunks) < count:
        data = stream.read(count - len(chunks))
        if not data:
            raise EOFError("truncated operator bridge frame")
        chunks.extend(data)
    return bytes(chunks)


def bridge(reader, writer, path, root):
    prefix = reader.read(4)
    if not prefix:
        raise EOFError("deployment request required")
    prefix += read_exact(reader, 4 - len(prefix))
    length = struct.unpack(">I", prefix)[0]
    if not 1 <= length <= 1_048_576:
        raise ValueError("operator bridge frame size")
    request = decode(read_exact(reader, length))
    payload = json.dumps(request, separators=(",", ":")).encode()
    if len(payload) > 1_048_576:
        raise ValueError("operator JSON size")
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as connection:
        connection.settimeout(125)
        connection.connect(str(path))
        connection.sendall(struct.pack(">I", len(payload)) + payload)
        with connection.makefile("rb") as incoming:
            size = struct.unpack(">I", read_exact(incoming, 4))[0]
            if not 1 <= size <= 1_048_576:
                raise ValueError("operator reply size")
            raw = read_exact(incoming, size)
            reply = json.loads(raw)
            if incoming.read(1):
                raise ValueError("trailing operator reply")
    (root / "operator-request.json").write_text(json.dumps(request))
    (root / "operator-reply.json").write_text(json.dumps(reply))
    encoded = encode(reply)
    writer.write(struct.pack(">I", len(encoded)) + encoded)
    writer.flush()
    if reader.read(1):
        raise ValueError("only one deploy per fixture; no trailing frames")
    (root / "operator-eof").touch()


def wait_ready(child, root, timeout=15):
    deadline = time.monotonic() + timeout
    ready = root / "operator-ready"
    while not ready.exists():
        if child.poll() is not None:
            raise RuntimeError("fixture exited before real operator readiness")
        if time.monotonic() >= deadline:
            raise TimeoutError("real operator readiness")
        time.sleep(.01)
    contents = ready.read_text()
    path = Path(contents)
    if not contents or not path.is_absolute() or not stat.S_ISSOCK(path.stat().st_mode):
        raise ValueError("invalid atomically published operator socket path")
    return path


def interrupted(signum, _frame):
    # Harness cancellation must retire the tracer AND real receiver process.
    raise SystemExit(128 + signum)


def main():
    signal.signal(signal.SIGTERM, interrupted)
    implementation = os.environ["COGLET_FIXTURE_IMPLEMENTATION"]
    if implementation not in ("reference", "mock"):
        raise ValueError("unknown implementation")
    exe = Path(os.environ["COGLET_ROUTER2_INSTALLED_EXE"])
    if not exe.is_absolute() or not exe.is_file():
        raise ValueError("build and select the actual router2_installed test executable")
    case = os.environ.get("COGLET_FIXTURE_PUBLICATION_CASE", "protected-initial-deploy")
    suffixes = {"protected-initial-deploy": "protected_publication_native_deploy_and_retry",
                "protected-source-substitution": "protected_source_substitution",
                "protected-output-pin-substitution": "protected_output_pin_substitution",
                "protected-rewrite-failure": "protected_rewrite_failure",
                "protected-gate-failure": "protected_gate_failure"}
    if case not in suffixes:
        raise ValueError("unknown protected publication case")
    test = f"protected::{implementation}_{suffixes[case]}"
    root = Path(tempfile.mkdtemp(prefix="router2-operator-"))
    child = None
    success = False
    try:
        with (root / "child.log").open("wb") as log:
            command = [str(exe), "--exact", test, "--nocapture"]
            negative = case != "protected-initial-deploy"
            if negative:
                tracer = shutil.which("strace")
                if not tracer:
                    raise RuntimeError("strace required for actual refusal-phase proof")
                command = [tracer, "-f", "-qq", "-yy", "-s", "4096", "-e",
                           "trace=openat,execve,exit_group", "-o", str(root / "process.trace"),
                           "--", *command]
            child = subprocess.Popen(command,
                env={**os.environ, "COGLET_ROUTER2_INSTALLED_CHILD": test,
                     "COGLET_ROUTER2_INSTALLED_ROOT": str(root),
                     "COGLET_ROUTER2_OPERATOR_WIRE": "1"}, stdout=log, stderr=log, start_new_session=True)
            path = wait_ready(child, root)
            print("COGLET_OPERATOR_READY", file=sys.stderr, flush=True)
            bridge(sys.stdin.buffer, sys.stdout.buffer, path, root)
            status = child.wait(timeout=30)
            output = (root / "child.log").read_text()
            if status or f"test {test} ... ok" not in output.splitlines():
                raise RuntimeError(f"fixture/oracles failed: exit={status}\n{output}")
            if negative:
                proof = verify_trace((root / "process.trace").read_text(), str(root), case)
                (root / "phase-proof.json").write_text(json.dumps(proof))
            if target := os.environ.get("COGLET_ROUTER2_PUBLICATION_DIR"):
                target = (Path(target) / implementation if case == "protected-initial-deploy"
                          else Path(target) / case / implementation)
                target.mkdir(parents=True, exist_ok=True)
                for name in ("child.log", "operator-request.json", "operator-reply.json",
                             "publication-pins.json", "fixture-original.wasm"):
                    shutil.copyfile(root / name, target / name)
                if case != "protected-rewrite-failure":
                    shutil.copyfile(root / "fixture-rewritten.wasm", target / "fixture-rewritten.wasm")
                if case in ("protected-rewrite-failure", "protected-gate-failure"):
                    shutil.copyfile(root / "bounded-attempts.json", target / "bounded-attempts.json")
                for name in ("guest.wat", "manifest.json"):
                    shutil.copyfile(root / "source-retired" / name, target / name)
                if negative:
                    for name in ("process.trace", "phase-proof.json"):
                        shutil.copyfile(root / name, target / name)
            success = True
    finally:
        if child is not None and child.poll() is None:
            try:
                os.killpg(child.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            child.wait()
        if success:
            shutil.rmtree(root)
        else:
            # Retire the real process before retaining its original router root.
            marker = root / "router-root.txt"
            if marker.exists():
                router = Path(marker.read_text())
                if router.exists():
                    shutil.move(str(router), root / "router-original")
            print(f"operator fixture failed; original root retained: {root}", file=sys.stderr)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
