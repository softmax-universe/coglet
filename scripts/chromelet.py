#!/usr/bin/env python3
"""The files that Coglet takes from softmax-universe/chromelet.

    chromelet.py check           the copies are what scripts/chromelet.lock.json records
    chromelet.py status SOURCE   compare them with a chromelet checkout: the recorded
                                 commit and its HEAD; fails when they differ
    chromelet.py sync SOURCE     take them from the checkout's HEAD

Never edit a copy here. Change chromelet, then sync. The workflow
.github/workflows/chromelet-refresh.yml does that for chromelet's main.
"""

import argparse
import hashlib
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LOCK = "scripts/chromelet.lock.json"
CHROME = "crates/coglet-hub/src/app_presence/chrome"
BROWSER = "crates/coglet-llm/src/computer"
FIXTURES = "apps/softmax-mac/Tests/BrowserExtensionFixtures"

# Taken as they are: path here -> path in chromelet.
VERBATIM = {
    f"{CHROME}/coglets.wasm": "extension/graph/coglets.wasm",
    f"{CHROME}/graph.json": "coglets/chrome/graph.json",
    f"{BROWSER}/browser.pack.json": "skills/browser.pack.json",
    f"{FIXTURES}/unicode-snapshots.json": "extension/tests/fixtures/unicode-snapshots.json",
}
MANIFEST = "extension/manifest.json"
# Chromelet's coglets and Coglet's planner say the same words about these tools.
SHARED = {name: f"coglets/chrome/src/{name}.rs" for name in ("attach", "script")}
# The planner's names of the tools start with chrome_.
TOOLS = r"add_script|attach_file|edit"
SOURCES = sorted([*VERBATIM.values(), MANIFEST, *SHARED.values()])


def wording(name: str, source: str) -> dict[str, bytes]:
    """The instructions and the tool's arguments, out of one of chromelet's modules."""
    said = re.search(r'pub const INSTRUCTIONS: &str = r#"(.*?)"#;', source, re.S)
    properties = re.search(r"json!\((\{.*?\})\),\s*json!\(\[", source, re.S)
    if not said or not properties:
        raise SystemExit(f"{SHARED[name]}: cannot find INSTRUCTIONS or the tool's arguments")
    text = re.sub(rf"\b([Uu]se) ({TOOLS})\b", r"\1 chrome_\2", said[1])
    if re.search(r"(?<!chrome_)\b(add_script|attach_file)\b", text):
        raise SystemExit(f"{SHARED[name]}: a tool is named in a way that sync can't rename")
    arguments = json.dumps(json.loads(properties[1]), indent=2, ensure_ascii=False)
    return {
        f"{BROWSER}/browser/shared/{name}.txt": text.encode(),
        f"{BROWSER}/browser/shared/{name}.json": f"{arguments}\n".encode(),
    }


def copies(sources: dict[str, bytes]) -> dict[str, bytes]:
    """What Coglet's files hold for these chromelet files."""
    out = {here: sources[there] for here, there in VERBATIM.items()}
    key = json.dumps({"key": json.loads(sources[MANIFEST])["key"]}, indent=2)
    out[f"{FIXTURES}/manifest-key.json"] = f"{key}\n".encode()
    for name, path in SHARED.items():
        out.update(wording(name, sources[path].decode()))
    return out


def blob(data: bytes) -> str:
    """Git's name for a file with these bytes."""
    return hashlib.sha1(b"blob %d\0" % len(data) + data).hexdigest()


def git(source: Path, *args: str) -> bytes:
    return subprocess.run(["git", "-C", str(source), *args], check=True, capture_output=True).stdout


def read(source: Path, commit: str) -> dict[str, bytes]:
    return {path: git(source, "show", f"{commit}:{path}") for path in SOURCES}


def differing(root: Path, expected: dict[str, str]) -> list[str]:
    """The files whose content is not the expected blob."""
    return sorted(
        path
        for path, name in expected.items()
        if not (root / path).is_file() or blob((root / path).read_bytes()) != name
    )


def check(root: Path) -> list[str]:
    lock = json.loads((root / LOCK).read_text())
    expected = set(VERBATIM) | {f"{FIXTURES}/manifest-key.json"} | {
        f"{BROWSER}/browser/shared/{name}.{suffix}"
        for name in SHARED for suffix in ("txt", "json")
    }
    recorded = set(lock["copies"])
    problems = [f"{path}: missing from chromelet copy record" for path in sorted(expected - recorded)]
    problems += [f"{path}: unexpected chromelet copy record" for path in sorted(recorded - expected)]
    wrong = differing(root, {path: lock["copies"][path] for path in expected & recorded})
    return problems + [f"{path}: not the copy of chromelet {lock['commit']}" for path in wrong]


def status(root: Path, source: Path) -> list[str]:
    lock = json.loads((root / LOCK).read_text())
    commit = lock["commit"]
    recorded = read(source, commit)
    wrong = differing(root, {path: blob(data) for path, data in copies(recorded).items()})
    problems = [f"{path}: not the copy of chromelet {commit}" for path in wrong]
    old, new = copies(recorded), copies(read(source, "HEAD"))
    problems += [f"behind: {path} changed in chromelet" for path in sorted(new) if new[path] != old[path]]
    return problems


def sync(root: Path, source: Path) -> bool:
    """Write the copies of the checkout's HEAD. Says whether anything changed: a newer
    commit that leaves the copies alone is not recorded."""
    new = copies(read(source, "HEAD"))
    lock = {
        "commit": git(source, "rev-parse", "HEAD").decode().strip(),
        "copies": {path: blob(data) for path, data in sorted(new.items())},
    }
    if (root / LOCK).is_file():
        old = json.loads((root / LOCK).read_text())
        if old["copies"] == lock["copies"] and not differing(root, lock["copies"]):
            return False
    for path, data in new.items():
        (root / path).parent.mkdir(parents=True, exist_ok=True)
        (root / path).write_bytes(data)
    (root / LOCK).parent.mkdir(parents=True, exist_ok=True)
    (root / LOCK).write_text(json.dumps(lock, indent=2) + "\n")
    return True


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("command", choices=("check", "status", "sync"))
    parser.add_argument("source", nargs="?", type=Path, help="a chromelet checkout")
    args = parser.parse_args(argv)
    if args.command != "check" and args.source is None:
        parser.error(f"{args.command} needs a chromelet checkout")
    if args.command == "sync":
        print("updated" if sync(ROOT, args.source) else "already current")
        return 0
    problems = check(ROOT) if args.command == "check" else status(ROOT, args.source)
    print("\n".join(problems) or "chromelet copies: ok")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
