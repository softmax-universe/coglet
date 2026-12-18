#!/usr/bin/env python3
"""Preserve deterministic mtimes for unchanged git-tracked files across CI checkouts.

`actions/checkout` stamps every file with the current wall-clock time on each fresh VM,
which invalidates Cargo's mtime-based fingerprints even when a Blacksmith Sticky Disk
already has fresh build artifacts in `target/`.

This script hashes tracked files (via `git ls-files -z`), restores the cached mtime
stored in `<cache-file>` whenever `(path, sha256)` is unchanged, and records the new
mtime whenever a file's content changed. Any I/O or format error is non-fatal (Cargo
simply falls back to recompiling).
"""
from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys


def main(argv: list[str]) -> int:
    cache_path = Path(argv[1]) if len(argv) > 1 else Path("target/.ci-mtime-cache.json")
    try:
        raw = subprocess.check_output(["git", "ls-files", "-z"])
    except Exception:
        return 0
    files = [p for p in raw.decode("utf-8", errors="surrogateescape").split("\0") if p]
    old: dict[str, list] = {}
    if cache_path.is_file():
        try:
            data = json.loads(cache_path.read_text(encoding="utf-8"))
            if isinstance(data, dict):
                old = data
        except Exception:
            old = {}

    new: dict[str, list] = {}
    restored = 0
    lock_restored = False
    for rel in files:
        p = Path(rel)
        if p.is_symlink() or not p.is_file():
            continue
        try:
            digest = hashlib.blake2b(p.read_bytes(), digest_size=16).hexdigest()
            st = p.stat()
        except OSError:
            continue
        prev = old.get(rel)
        if isinstance(prev, list) and len(prev) == 2 and prev[0] == digest:
            mtime = float(prev[1])
            try:
                os.utime(p, (mtime, mtime))
                new[rel] = [digest, mtime]
                restored += 1
                if rel == "Cargo.lock":
                    lock_restored = True
                continue
            except OSError:
                pass
        new[rel] = [digest, st.st_mtime]

    # Also restore parent directory mtimes to max(child mtimes) bottom-up so
    # `cargo:rerun-if-changed=<dir>` (e.g. coglet-engine-wamr/build.rs `native`)
    # does not trigger a full C/workspace rebuild on every fresh checkout.
    dir_mtimes: dict[Path, float] = {}
    for rel, entry in new.items():
        mt = float(entry[1])
        parent = Path(rel).parent
        while parent != Path(".") and str(parent):
            prev_mt = dir_mtimes.get(parent)
            if prev_mt is None or mt > prev_mt:
                dir_mtimes[parent] = mt
            parent = parent.parent
    for d in sorted(dir_mtimes, key=lambda x: len(x.parts), reverse=True):
        try:
            mt = dir_mtimes[d]
            os.utime(d, (mt, mt))
        except OSError:
            pass

    try:
        cache_path.parent.mkdir(parents=True, exist_ok=True)
        tmp = cache_path.with_suffix(".tmp")
        tmp.write_text(json.dumps(new), encoding="utf-8")
        tmp.replace(cache_path)
    except OSError:
        pass
    is_cold = "0" if (restored > 0 and lock_restored) else "1"
    gh_env = os.environ.get("GITHUB_ENV")
    if gh_env:
        try:
            with open(gh_env, "a", encoding="utf-8") as fh:
                fh.write(f"CI_CACHE_IS_COLD={is_cold}\n")
        except OSError:
            pass
    print(f"restore_mtimes: restored {restored}/{len(new)} tracked files ({cache_path}, cold={is_cold})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
