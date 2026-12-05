#!/usr/bin/env python3
"""Install one explicit MCP surface identity/history into an existing runtime.

No grants, commands, catalogs, credentials, daemon attachment or runtime restart.
This offline installer requires an operator-supplied distinct surface:<64 hex>;
it never derives an ID from a tool pin, placeholder, household or executable.
A partial installation requires explicit reconciliation, never automatic reset.
"""
import argparse
import hashlib
import json
import os
import re
import stat
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "conformance"))
from wire import encode


def _id(value, prefix):
    return isinstance(value, str) and re.fullmatch(re.escape(prefix) + r"[0-9a-f]{64}", value) is not None


def _read(directory, name):
    fd = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC, dir_fd=directory)
    try:
        s = os.fstat(fd)
        if (not stat.S_ISREG(s.st_mode) or s.st_uid != os.getuid()
                or stat.S_IMODE(s.st_mode) != 0o600 or s.st_nlink != 1 or not 0 < s.st_size <= 1_048_576):
            raise ValueError("unsafe installed file")
        with os.fdopen(os.dup(fd), "rb") as f:
            raw = f.read(1_048_577)
        if len(raw) > 1_048_576:
            raise ValueError("oversized installed file")
        return json.loads(raw)
    finally:
        os.close(fd)


def _write_new(directory, name, data):
    fd = os.open(name, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW | os.O_CLOEXEC, 0o600, dir_fd=directory)
    try:
        offset = 0
        while offset < len(data):
            count = os.write(fd, data[offset:])
            if count <= 0:
                raise OSError("short installation write")
            offset += count
        os.fsync(fd)
    finally:
        os.close(fd)


def provision(runtime_directory: Path, surface: str):
    if not _id(surface, "surface:"):
        raise ValueError("an explicit surface:<64 lowercase hex> is required")
    # Do not resolve() away a final symlink or repair an unsafe installed root.
    if not runtime_directory.is_absolute():
        raise ValueError("runtime directory must be absolute")
    root = os.open(runtime_directory, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC)
    try:
        s = os.fstat(root)
        if s.st_uid != os.getuid() or stat.S_IMODE(s.st_mode) != 0o700:
            raise ValueError("runtime directory must be private and owned")
        runtime = _read(root, "runtime.json")
        speech = _read(root, "binding.json")
        router = _read(root, "router_binding.json")
        owner = runtime["setup"]["manifest"]["id"]
        if (runtime["setup"].get("contract_profile") != "surface-0.2" or not _id(owner, "coglet:")
                or speech.get("permitted_coglets") != [owner] or router.get("permitted_coglets") != [owner]
                or not _id(speech.get("surface"), "surface:") or not _id(router.get("surface"), "surface:")
                or speech["surface"] == router["surface"]
                or surface in (speech["surface"], router["surface"])):
            raise ValueError("MCP requires distinct installed identities and the actual singleton coglet")
        catalog = ROOT / "apps/softmax-mac/Resources/Catalogs/mcp.catalog.v1.json"
        pin = catalog.with_suffix(".sha256").read_text().strip()
        if hashlib.sha256(catalog.read_bytes()).hexdigest() != pin:
            raise ValueError("MCP catalog pin mismatch")
        for name in (".mcp-install-reserved", "mcp-binding.json", "mcp-surface"):
            try:
                os.stat(name, dir_fd=root, follow_symlinks=False)
            except FileNotFoundError:
                continue
            raise ValueError("existing MCP identity/history requires reconciliation, not reinstallation")
        # Reserve before writing any identity/history. Even a failed/partial run
        # cannot create a second blank history for this installation unnoticed.
        _write_new(root, ".mcp-install-reserved", b"MCP identity installation reserved; do not remove to reset history\n")
        os.fsync(root)
        binding = {"surface": surface, "permitted_coglets": [owner]}
        _write_new(root, "mcp-binding.json", (json.dumps(binding, sort_keys=True) + "\n").encode())
        os.fsync(root)
        os.mkdir("mcp-surface", mode=0o700, dir_fd=root)
        ledger = os.open("mcp-surface", os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC, dir_fd=root)
        try:
            # Fully identity/catalog-fenced SDK state, never an empty map that a
            # replaced/lost history could silently reinterpret as a new identity.
            _write_new(ledger, "ledger.cbor", encode({
                "identity": surface, "contract_profile": "surface-0.2", "catalog_pin": pin,
                "epoch": 0, "work_epoch": 0, "sequence": 0, "killed": False,
                "running": False, "records": {},
            }))
            os.fsync(ledger)
        finally:
            os.close(ledger)
        os.fsync(root)
        return binding
    finally:
        os.close(root)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--runtime-directory", type=Path, required=True)
    parser.add_argument("--surface", required=True, help="Explicit distinct installed surface:<64 lowercase hex>")
    args = parser.parse_args()
    print(json.dumps(provision(args.runtime_directory, args.surface), sort_keys=True))


if __name__ == "__main__":
    main()
