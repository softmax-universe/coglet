#!/usr/bin/env python3
"""Opt-in silent daily-loop runner. Never provisions, enrolls, installs or repairs."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import signal
import stat
import subprocess
import time

PHASES = ("start", "remember", "recall", "ask", "crash_contained", "explicit_restart", "durable_recall", "silent_daily_loop")
UNESTABLISHED = ["authorized_realtime_speech_session", "screen_capture_and_exclusions", "visible_overlay", "escape_under_100ms", "installed_app_live_e2e", "artifact_notarization"]


def digest(path):
    with Path(path).open("rb") as stream:
        checksum = hashlib.sha256()
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            checksum.update(block)
        return checksum.hexdigest()


def canonical(path):
    path = Path(path)
    if not path.is_absolute() or path != path.resolve(strict=True):
        raise ValueError("absolute canonical nonsymlink path required")
    return path


def runtime_root(path):
    root = canonical(path)
    base = Path.home() / "Library/Caches/hermes-coglet-fixtures"
    if not root.is_relative_to(base) or root == base:
        raise ValueError("explicit isolated fixture root required")
    for item in (root, root / "runtime.json", root / "binding.json", root / "surface/ledger.cbor"):
        canonical(item)
        mode = item.stat()
        if mode.st_uid != os.getuid() or mode.st_mode & 0o077:
            raise ValueError("fixture custody must be private and current-user owned")
        if not (stat.S_ISDIR(mode.st_mode) if item == root else stat.S_ISREG(mode.st_mode)):
            raise ValueError("unexpected fixture file type")
    return root


def require_work_inputs(root):
    """Reject speech-only fixtures before building or reserving a live attempt.

    RuntimeHost remains the authority for catalog, binding and grant validation;
    this only diagnoses missing installer inputs, never repairs a retained guest.
    """
    runtime = json.loads((root / "runtime.json").read_text())
    setup = runtime.get("setup", {}) if isinstance(runtime, dict) else {}
    setup = setup if isinstance(setup, dict) else {}
    manifest = setup.get("manifest", {})
    manifest = manifest if isinstance(manifest, dict) else {}
    capabilities = {"intent.request", "intent.cancel", "speech.work_result", "speech.work_state"}
    subscriptions = {"intent.report", "speech.work_intent", "speech.work_done"}
    if (not capabilities.issubset(manifest.get("required_capabilities", []))
            or not subscriptions.issubset(manifest.get("subscriptions", []))
            or "/code/face/work.json" not in setup.get("initial_files", {})):
        raise ValueError("Steel-Thread Work inputs missing; provision a distinct runtime with install_steel_thread.py")
    for name in ("router_binding.json", "work_router.json"):
        if not (root / name).is_file():
            raise ValueError("Steel-Thread Work inputs missing: " + name)


ATTEMPT_MARKER = ".daily-loop-attempt"


def require_fresh_attempt(root):
    # A new evidence filename is not permission to replay an interrupted write.
    # Never open/reset a retained WAL or remove an old attempt reservation.
    if os.path.lexists(root / "runtime.wal"):
        raise ValueError("retained runtime WAL: inspect prior outcome; do not replay")
    if os.path.lexists(root / ATTEMPT_MARKER):
        raise ValueError("prior daily-loop attempt: inspect retained evidence; do not replay")


def reserve_attempt(root):
    if os.path.lexists(root / "runtime.wal"):
        raise ValueError("retained runtime WAL: inspect prior outcome; do not replay")
    fd = os.open(root / ATTEMPT_MARKER, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, "w") as marker:
        marker.write("silent driver attempt reserved; never remove to replay\n")
        marker.flush(); os.fsync(marker.fileno())
    directory = os.open(root, os.O_RDONLY)
    try:
        os.fsync(directory)
    finally:
        os.close(directory)


def evaluate(stdout, returncode):
    try:
        rows = [json.loads(line) for line in stdout.splitlines()]
        valid = all(isinstance(row, dict) and set(row) == {"phase", "passed"}
                    and type(row["passed"]) is bool for row in rows)
        complete = valid and [row["phase"] for row in rows] == list(PHASES)
        return returncode == 0 and complete and all(row["passed"] for row in rows)
    except (ValueError, TypeError, KeyError):
        return False


def verified_helpers(app, expected, team):
    app = canonical(app)
    if not re.fullmatch(r"[A-Z0-9]{10}", team):
        raise ValueError("explicit signing Team ID required")
    subprocess.run(["codesign", "--verify", "--deep", "--strict", str(app)], check=True, capture_output=True)
    result = {}
    for name in ("cogletd", "coglet-hub"):
        path = canonical(app / "Contents/Helpers" / name)
        actual = digest(path)
        if not re.fullmatch(r"[0-9a-f]{64}", expected[name]) or actual != expected[name]:
            raise ValueError("helper digest differs from independently pinned artifact")
        subprocess.run(["codesign", "--verify", "--strict", str(path)], check=True, capture_output=True)
        info = subprocess.run(["codesign", "-dv", "--verbose=4", str(path)], check=True, capture_output=True, text=True)
        if f"TeamIdentifier={team}" not in info.stderr.splitlines():
            raise ValueError("helper signing team mismatch")
        result[name] = {"path": str(path), "sha256": actual, "team": team}
    return result


def run_bounded(command, env):
    # SIGTERM reaches the Swift owner, which fences/reaps its separately grouped
    # native helpers. SIGKILL is only the bounded fallback, never a success proof.
    def interrupted(number, frame):
        raise InterruptedError("proof runner terminated")

    previous = signal.signal(signal.SIGTERM, interrupted)
    try:
        with subprocess.Popen(command, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                              text=True, start_new_session=True) as process:
            try:
                stdout, _ = process.communicate(timeout=240)
                return stdout, process.returncode
            except BaseException:
                # Repeated operator cancellation must not interrupt custody cleanup.
                old_int = signal.signal(signal.SIGINT, signal.SIG_IGN)
                signal.signal(signal.SIGTERM, signal.SIG_IGN)
                try:
                    try:
                        process.send_signal(signal.SIGTERM)
                        process.communicate(timeout=5)
                    except subprocess.TimeoutExpired:
                        os.killpg(process.pid, signal.SIGKILL)
                        process.communicate()
                finally:
                    signal.signal(signal.SIGINT, old_int)
                raise
    finally:
        signal.signal(signal.SIGTERM, previous)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--runtime", required=True)
    parser.add_argument("--app", required=True)
    parser.add_argument("--cogletd-sha256", required=True)
    parser.add_argument("--hub-sha256", required=True)
    parser.add_argument("--team", required=True)
    parser.add_argument("--evidence", required=True, help="new file; never reuse an uncertain attempt")
    parser.add_argument("--acknowledge-live-write", action="store_true", required=True)
    parser.add_argument("--peer-clock-command", help="canonical executable SSH wrapper; emits live query_runtime_clock metadata")
    parser.add_argument("--peer", help="hub identity matching the sole isolated proof peer")
    parser.add_argument("--receiver", help="actual hosted receiver coglet identity")
    args = parser.parse_args()
    if any((args.peer_clock_command, args.peer, args.receiver)) and not all((args.peer_clock_command, args.peer, args.receiver)):
        parser.error("peer-clock-command, peer and receiver must be supplied together")
    if platform.system() != "Darwin":
        parser.error("native macOS required")
    root = runtime_root(args.runtime)
    require_fresh_attempt(root)
    require_work_inputs(root)
    helpers = verified_helpers(args.app, {"cogletd": args.cogletd_sha256, "coglet-hub": args.hub_sha256}, args.team)
    package = Path(__file__).resolve().parents[1] / "proofs/daily-loop"
    # Build before reserving a live attempt; no assignments have been submitted yet.
    subprocess.run(["xcrun", "swift", "build", "--package-path", str(package), "-Xswiftc", "-DCOGLET_RUNTIME_TEST_HOOKS"], check=True)
    executable = package / ".build/debug/DailyLoopProof"
    env = os.environ.copy()
    env.update(COGLET_RUNTIME_HELPER=helpers["cogletd"]["path"], COGLET_HUB_HELPER=helpers["coglet-hub"]["path"])
    for key in ("COGLET_PROOF_PEER_CLOCK_COMMAND", "COGLET_PROOF_PEER", "COGLET_PROOF_RECEIVER"):
        env.pop(key, None)
    if args.peer_clock_command:
        command = canonical(args.peer_clock_command)
        metadata, parent = command.stat(), command.parent.stat()
        if (not os.access(command, os.X_OK) or not stat.S_ISREG(metadata.st_mode)
                or metadata.st_uid != os.getuid() or metadata.st_mode & 0o022
                or parent.st_uid != os.getuid() or parent.st_mode & 0o022):
            parser.error("peer clock wrapper and parent must be caller-owned and not writable by others")
        env.update(COGLET_PROOF_PEER_CLOCK_COMMAND=str(command), COGLET_PROOF_PEER=args.peer,
                   COGLET_PROOF_RECEIVER=args.receiver)
    if args.peer_clock_command:
        # Read-only native sampling before O_EXCL reservation or helper launch.
        # The actual start/restart still recollects and validates a fresh sample.
        subprocess.run([str(executable), str(root), "--check-peer-clock"], env=env, check=True, timeout=5)
    report = {"schema": "steel-thread-daily-loop/v1", "status": "outcome_unknown", "native_silent_daily_loop": False,
              "unestablished": UNESTABLISHED, "helpers": helpers, "runtime": str(root), "started_at_unix": time.time()}
    # Exclusive creation makes interrupted attempts visible and non-replayable.
    fd = os.open(args.evidence, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, "w") as evidence:
        def save():
            evidence.seek(0); json.dump(report, evidence, indent=2); evidence.truncate(); evidence.flush(); os.fsync(evidence.fileno())
        save()
        try:
            # Kept forever, including interruption before the first tool call.
            # O_EXCL serializes proof runners; this is not a runtime writer lock.
            reserve_attempt(root)
            stdout, returncode = run_bounded([str(executable), str(root), "--acknowledge-live-write"], env)
            passed = evaluate(stdout, returncode)
            report.update(status="passed" if passed else "failed_or_unknown", native_silent_daily_loop=passed,
                          exit_code=returncode)
            # Retain only closed-vocabulary receipts, never arbitrary subprocess output.
            report["phases"] = [row for line in stdout.splitlines() if (row := safe_row(line)) is not None]
        except subprocess.TimeoutExpired:
            report["status"] = "outcome_unknown_timeout"
        finally:
            report["finished_at_unix"] = time.time(); save()
    print(json.dumps({"evidence": str(Path(args.evidence).absolute()), "status": report["status"]}))
    return 0 if report["native_silent_daily_loop"] else 3


def safe_row(line):
    try:
        row = json.loads(line)
        if isinstance(row, dict) and set(row) == {"phase", "passed"} and row["phase"] in PHASES + ("preflight",) and type(row["passed"]) is bool:
            return row
    except (ValueError, TypeError):
        pass
    return None


if __name__ == "__main__":
    raise SystemExit(main())