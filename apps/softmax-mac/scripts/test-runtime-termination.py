#!/usr/bin/env python3
"""Real AppDelegate/AppKit quit, Sparkle installer quit and SIGKILL control.

Private disposable runtime only. The Sparkle phase reproduces Sparkle 2.10.1's
installer termination path: the out-of-process progress agent
(InstallerProgressAppController -sendTerminationSignal) looks the host up with
NSRunningApplication by bundle identifier and calls -terminate, i.e. a
kAEQuitApplication Apple Event, possibly more than once (AppInstaller resends it
on a repeated stage-2 request). It never SIGKILLs; it waits for isTerminated and
only then relaunches the new bundle. That event reaches applicationShouldTerminate
in the TERMINATING (old) build, so only an old build that already contains the
surface close can hand off cleanly.
"""
import argparse
import json
import os
from pathlib import Path
import plistlib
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


SPARKLE_AGENT_QUIT = """
ObjC.import('AppKit');
function run(argv) {
  const pid = parseInt(argv[1], 10);
  const apps = $.NSRunningApplication.runningApplicationsWithBundleIdentifier(argv[0]).js;
  const matches = apps.filter(app => app.processIdentifier === pid);
  if (matches.length !== 1) return 'unregistered';
  return matches[0].terminate ? 'sent' : 'refused';
}
"""


def sparkle_agent_quit(bundle_id, process, resend=False):
    """Send the same NSRunningApplication quit request Sparkle's agent sends.

    A resend may legitimately find the host already gone or terminating."""
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        result = subprocess.run(["osascript", "-l", "JavaScript", "-e", SPARKLE_AGENT_QUIT, bundle_id, str(process.pid)],
                                capture_output=True, text=True, timeout=30)
        if result.returncode != 0:
            raise AssertionError(f"installer quit helper failed: {result.stderr.strip()}")
        outcome = result.stdout.strip()
        if outcome == "sent" or resend:
            return
        if outcome != "unregistered" or process.poll() is not None:
            raise AssertionError(f"installer quit not delivered: {outcome!r}, exit={process.poll()}")
        time.sleep(0.1)
    raise AssertionError("app never registered as an NSRunningApplication")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--app", type=Path, required=True)
    parser.add_argument("--fixture", type=Path, required=True)
    args = parser.parse_args()
    binary = args.app.resolve() / "Contents/MacOS/SoftmaxProof"
    with (args.app.resolve() / "Contents/Info.plist").open("rb") as info:
        bundle_id = plistlib.load(info)["CFBundleIdentifier"]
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
            # Sparkle "Install and Relaunch": external quit event, resent while
            # the first deferred (terminateLater) cleanup is still pending.
            sparkle_agent_quit(bundle_id, process)
            sparkle_agent_quit(bundle_id, process, resend=True)
            assert process.wait(timeout=15) == 0, "installer quit did not exit normally"
            assert marker() is False, "Sparkle installer termination left surface unclean"
            assert (root / "state.wal").is_file(), "installer quit deleted durable WAL"
            # Sparkle relaunches only after isTerminated; the successor starts cleanly.
            process = launch()
            assert wait_state(process, root)["state"] == "running", "update relaunch required reset"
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
                              "sparkle_installer_quit_clean": True, "update_relaunch_running": True,
                              "actual_sigkill_relaunch_fail_closed": True, "wal_preserved": True}))
        finally:
            if process is not None and process.poll() is None:
                process.kill()
                process.wait(timeout=10)


if __name__ == "__main__":
    main()
