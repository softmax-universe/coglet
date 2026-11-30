#!/usr/bin/env python3
"""Real AppDelegate/AppKit quit and SIGKILL control; private disposable runtime only."""
import argparse
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import tempfile
import time

import cbor2


def wait_state(process, root):
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        if process.poll() is not None:
            raise AssertionError(f"app exited before runtime readiness: {process.returncode}")
        try:
            return json.loads((root / "lifecycle-state.json").read_text())
        except FileNotFoundError:
            time.sleep(0.02)
    raise AssertionError("runtime readiness timeout")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--app", type=Path, required=True)
    parser.add_argument("--fixture", type=Path, required=True)
    args = parser.parse_args()
    binary = args.app.resolve() / "Contents/MacOS/Softmax"
    with tempfile.TemporaryDirectory(prefix="softmax-termination-") as temporary:
        root = Path(temporary)
        for name in ("binding.json", "runtime.json"):
            shutil.copy2(args.fixture / name, root / name)
        config = json.loads((root / "runtime.json").read_text())
        config["wal"] = str(root / "state.wal")
        (root / "runtime.json").write_text(json.dumps(config))
        os.chmod(root, 0o700)
        (root / "surface").mkdir(mode=0o700)
        ledger = root / "surface/ledger.cbor"
        ledger.write_bytes(cbor2.dumps({}))
        ledger.chmod(0o600)

        def marker():
            return cbor2.loads(ledger.read_bytes())["running"]

        def launch():
            (root / "lifecycle-state.json").unlink(missing_ok=True)
            (root / "terminate").unlink(missing_ok=True)
            return subprocess.Popen([str(binary), "--ui-testing", "--runtime-lifecycle-proof-directory", str(root)],
                                    stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

        process = None
        try:
            process = launch()
            assert wait_state(process, root)["state"] == "running"
            assert marker() is True
            # The app calls NSApp.terminate, NOT the in-app custom quit method.
            (root / "terminate").touch()
            assert process.wait(timeout=15) == 0
            assert marker() is False, "ordinary AppKit termination left surface unclean"
            assert (root / "state.wal").is_file(), "quit deleted durable WAL"
            process = launch()
            assert wait_state(process, root)["state"] == "running", "plain restart required reset"
            assert marker() is True
            process.send_signal(signal.SIGKILL)
            assert process.wait(timeout=10) == -signal.SIGKILL
            assert marker() is True, "kill must not manufacture clean close"
            process = launch()
            state = wait_state(process, root)
            assert state["state"] == "error" and state["unclean"] is True, state
            (root / "terminate").touch()
            assert process.wait(timeout=15) == 0
            print(json.dumps({"ordinary_appkit_quit_clean": True, "plain_relaunch_running": True,
                              "actual_sigkill_relaunch_fail_closed": True, "wal_preserved": True}))
        finally:
            if process is not None and process.poll() is None:
                process.kill()
                process.wait(timeout=10)


if __name__ == "__main__":
    main()
