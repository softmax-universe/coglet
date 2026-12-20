#!/usr/bin/env python3
"""Relay unchanged protocol bytes to the native ABI 1.2 test listener."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from profile_fixture_bridge import READY, connect_child, relay


def main():
    peer = Path(os.environ["COGLET_GUEST_READ_TEST_BINARY"]).resolve(strict=True)
    with tempfile.TemporaryDirectory(dir=os.environ["TMPDIR"], prefix="read12-") as scratch:
        path = Path(scratch) / "surface.sock"
        env = dict(os.environ, COGLET_GUEST_READ_FIXTURE_SOCKET=str(path))
        with subprocess.Popen(
            [str(peer), "--exact", "execution::guest_read_tests::guest_read_conformance_peer"],
            stdin=subprocess.DEVNULL, stdout=sys.stderr, env=env,
        ) as child:
            try:
                with connect_child(child, path) as link:
                    print(READY, file=sys.stderr, flush=True)
                    relay(link, child)
            finally:
                if child.poll() is None:
                    child.terminate()


if __name__ == "__main__":
    main()
