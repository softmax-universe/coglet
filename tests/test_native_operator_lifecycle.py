"""Real process custody controls, not native world/activation acceptance."""
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time
import unittest

ROOT = Path(__file__).resolve().parents[1]
CLI = ROOT / 'sim/coglet_sim/native_operator.py'

# Parent owns the only writer; the helper receives just the read descriptor.
# Kill the actual parent, not a mocked pipe read or a synthetic callback.
OWNER = r'''
import json, os, pathlib, signal, socket, subprocess, sys, time
read, write = socket.socketpair()
child_code = """
import json, os, pathlib, runpy, subprocess, sys, time
module = runpy.run_path(sys.argv[1])
module['_watch_supervisor'](int(sys.argv[3]))
native = subprocess.Popen([sys.executable, '-I', '-B', '-c', 'import time; time.sleep(60)'])
pathlib.Path(sys.argv[2]).write_text(json.dumps([os.getpid(), native.pid]))
time.sleep(60)
"""
helper = subprocess.Popen([sys.executable, '-I', '-B', '-c', child_code,
    sys.argv[1], sys.argv[2], str(read.fileno())], pass_fds=[read.fileno()], start_new_session=True)
read.close()
end = time.monotonic() + 10
while not pathlib.Path(sys.argv[2]).exists():
    assert helper.poll() is None
    assert time.monotonic() < end
    time.sleep(.01)
os.kill(os.getpid(), signal.SIGKILL)
'''


def running(pid):
    try:
        # A killed orphan may await init's reap; it has no executing code/custody.
        return Path(f'/proc/{pid}/stat').read_text().split(') ', 1)[1][0] != 'Z'
    except (FileNotFoundError, ProcessLookupError):
        return False


@unittest.skipUnless(sys.platform == 'linux', 'Linux process-lifetime probe; no Mac proof')
class LifecycleTests(unittest.TestCase):
    def test_parent_sigkill_stops_helper_and_native_descendant(self):
        with tempfile.TemporaryDirectory(dir=os.environ['TMPDIR']) as directory:
            marker = Path(directory) / 'pids.json'
            owner = subprocess.Popen([sys.executable, '-I', '-B', '-c', OWNER, str(CLI), str(marker)])
            pids = []
            try:
                self.assertEqual(owner.wait(timeout=15), -signal.SIGKILL)
                pids = json.loads(marker.read_text())
                deadline = time.monotonic() + 5
                while any(running(pid) for pid in pids) and time.monotonic() < deadline:
                    time.sleep(.01)
                self.assertFalse(any(running(pid) for pid in pids), pids)
            finally:
                if owner.poll() is None:
                    owner.kill()
                    owner.wait()
                if marker.exists() and not pids:
                    pids = json.loads(marker.read_text())
                for pid in pids:
                    if running(pid):
                        os.kill(pid, signal.SIGKILL)


if __name__ == '__main__':
    unittest.main()
