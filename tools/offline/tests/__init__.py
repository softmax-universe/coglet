"""Black-box helpers for the offline suite. No report implementation imports."""

import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile


def command(*args):
    return [sys.executable, "-B", "-m", "tools.offline", *args]


def jsonl(rows, *, ensure_ascii=True):
    return b"".join((json.dumps(row, ensure_ascii=ensure_ascii) + "\n").encode() for row in rows)


def run_file(test, cli, data, *args, text=False):
    """Run against a private fixture and assert it remains the only file, unchanged."""
    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory) / "input.jsonl"
        path.write_bytes(data)
        before = hashlib.sha256(data).digest()
        result = subprocess.run([*cli, str(path), *args], capture_output=True, timeout=10, text=text)
        after = path.read_bytes()
        test.assertEqual(hashlib.sha256(after).digest(), before)
        test.assertEqual(after, data)
        test.assertEqual(list(path.parent.iterdir()), [path])
        return result
