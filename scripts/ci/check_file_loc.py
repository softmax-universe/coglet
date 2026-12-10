#!/usr/bin/env python3
"""Physical-source-line ceiling with a base-revision-validated downward ratchet.

See docs/ci-file-loc.md for scope and baseline maintenance. Standard library only.
"""
import argparse
import json
from pathlib import Path, PurePosixPath
import subprocess
import sys

MAX_LOC = 1000
BASELINE = "ci/file-loc-baseline.json"
SOURCE_SUFFIXES = frozenset({
    ".rs", ".py", ".swift", ".go", ".js", ".mjs", ".cjs", ".ts", ".tsx",
    ".jsx", ".c", ".h", ".cc", ".cpp", ".hpp", ".m", ".mm", ".sh", ".command",
    ".bash", ".rb", ".java", ".kt", ".kts", ".cs", ".html", ".css",
    ".scss", ".sql", ".wat",
})
# Exclude non-production trees, test data/tests and dependencies, not whole SDKs,
# mocks, native bridges, tools or code generators. Inline tests still count.
EXCLUDED_ROOTS = {"archive", "docs", "spikes"}
EXCLUDED_PARTS = {
    "tests", "Tests", "__tests__", "fixtures", "snapshots", "__snapshots__",
    "vendor", "vendored", "third_party", "node_modules",
}
# Explicit checked-in generated/vendor outputs; a self-declared comment such as
# "generated" is deliberately NOT enough to exempt arbitrary hand-written code.
GENERATED_FILES = {
    "sdk/surface-python/coglet_surface/generated.py",
    "apps/softmax-mac/Surface/Sources/SoftmaxAppSurface/Generated/Types.swift",
    "apps/softmax-mac/Design/DesignTokens.swift",
    "apps/softmax-mac/Resources/Overlay/three-core.js",  # vendored Three.js
}
GENERATED_PREFIXES = (
    "sdk/surface-swift/Sources/CogletTypes/Generated/",
    "crates/coglet-types/src/generated/",
    "sdk/surface-go/types/generated_",
)


def is_source(path: str, data: bytes | None = None) -> bool:
    p = PurePosixPath(path)
    if not p.parts or p.parts[0] in EXCLUDED_ROOTS:
        return False
    if any(part in EXCLUDED_PARTS for part in p.parts[:-1]):
        return False
    if path in GENERATED_FILES or path.startswith(GENERATED_PREFIXES):
        return False
    name = p.name
    if ((name.startswith("test_") and p.suffix == ".py") or name.endswith((
        "_test.go", "_test.py", "_tests.rs", "Tests.swift", ".test.js", ".test.mjs",
        ".test.ts", ".test.tsx", ".spec.js", ".spec.ts",
    )) or name == "tests.rs"):
        return False
    # Shebang scripts are source regardless of filename or suffix. With no
    # content, extensionless paths remain candidates for policy queries.
    return bool(data and data.startswith(b"#!")) or p.suffix.lower() in SOURCE_SUFFIXES or (
        not p.suffix and (data is None or data.startswith(b"#!")))


def line_count(data: bytes) -> int:
    """Count physical LF-delimited lines, including an unterminated final line."""
    return data.count(b"\n") + int(bool(data) and not data.endswith(b"\n"))


def git(root: Path, *args: str) -> bytes:
    return subprocess.check_output(["git", "-C", str(root), *args], stderr=subprocess.PIPE)


def source_counts(root: Path, revision: str | None = None) -> dict[str, int]:
    raw = git(root, "ls-tree", "-rz", "--name-only", revision) if revision else git(
        root, "ls-files", "-z")
    counts = {}
    for path in raw.decode("utf-8").split("\0"):
        if not path or not is_source(path, b"#!"):
            continue
        if revision:
            data = git(root, "show", f"{revision}:{path}")
        else:
            target = root / path
            if target.is_symlink():
                raise ValueError(f"source symlink is not supported: {path}")
            if not target.exists():  # locally deleted tracked file
                continue
            with target.open("rb") as stream:
                prefix = stream.read(2)
                if not is_source(path, prefix):
                    continue
                data = prefix + stream.read()
        if is_source(path, data):
            counts[path] = line_count(data)
    return counts


def load_baseline(data: bytes) -> dict[str, int]:
    def unique_pairs(pairs):
        result = {}
        for key, value in pairs:
            if key in result:
                raise ValueError(f"duplicate baseline path: {key}")
            result[key] = value
        return result

    baseline = json.loads(data, object_pairs_hook=unique_pairs)
    if not isinstance(baseline, dict):
        raise ValueError("baseline must be a JSON object mapping paths to ceilings")
    if list(baseline) != sorted(baseline):
        raise ValueError("baseline paths must be sorted")
    for path, ceiling in baseline.items():
        if not is_source(path, b"#!") or type(ceiling) is not int or ceiling <= MAX_LOC:
            raise ValueError(f"invalid baseline entry: {path}: {ceiling!r}")
    return baseline


def check(counts: dict[str, int], baseline: dict[str, int],
          previous: dict[str, int]) -> list[str]:
    errors = []
    for path, ceiling in baseline.items():
        if path not in previous:
            errors.append(f"{path}: cannot add a baseline exception; split to <= {MAX_LOC} lines")
        elif ceiling > previous[path]:
            errors.append(f"{path}: baseline ceiling grew from {previous[path]} to {ceiling}")
        actual = counts.get(path, 0)
        if actual != ceiling:
            errors.append(f"{path}: baseline {ceiling} != actual {actual}; lower/remove the entry if shrunk")
    for path, actual in sorted(counts.items()):
        ceiling = baseline.get(path, MAX_LOC)
        if actual > ceiling:
            errors.append(f"{path}: {actual} lines exceeds ceiling {ceiling}; split the module")
    return errors


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[2])
    parser.add_argument("--base", default="HEAD", help="comparison commit (CI supplies event base)")
    parser.add_argument("--write-baseline", action="store_true",
                        help="refresh current counts; does NOT bypass base validation")
    args = parser.parse_args(argv)
    try:
        root = args.root.resolve()
        base = git(root, "rev-parse", "--verify", "--end-of-options",
                   f"{args.base}^{{commit}}").decode().strip()
        counts = source_counts(root)
        if args.write_baseline:
            (root / BASELINE).parent.mkdir(parents=True, exist_ok=True)
            (root / BASELINE).write_text(json.dumps(
                {p: n for p, n in sorted(counts.items()) if n > MAX_LOC}, indent=2) + "\n")
        baseline = load_baseline((root / BASELINE).read_bytes())
        paths = git(root, "ls-tree", "-rz", "--name-only", base).decode().split("\0")
        if BASELINE in paths:
            previous = load_baseline(git(root, "show", f"{base}:{BASELINE}"))
        else:
            # One-time bootstrap: exceptions must already exist above the default
            # at the comparison commit. New oversized files cannot be blessed.
            previous = {p: n for p, n in source_counts(root, base).items() if n > MAX_LOC}
        errors = check(counts, baseline, previous)
        if errors:
            print("File LOC ratchet failed:\n" + "\n".join(errors), file=sys.stderr)
            return 1
        print(f"File LOC ratchet passed: {len(counts)} sources, {len(baseline)} exceptions, default {MAX_LOC}")
        return 0
    except (ValueError, OSError, subprocess.CalledProcessError) as exc:
        print(f"File LOC ratchet error: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
