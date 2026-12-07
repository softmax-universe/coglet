#!/usr/bin/env python3
"""Bound the canonical spine and its subsystem map (stdlib only).

Not a YAML or Markdown engine: the manifest section accepts two-space subsystem
keys and four-space fields with JSON double-quoted strings/string lists, exactly
as used by repo-loop.yaml. Unsupported syntax fails closed. The map uses the
explicit heading below and a three-column pipe table; literal pipes are escaped.
Only inline local path links are supported, not reference links or anchors.
Commands are compared as text, never executed.
"""
import argparse
from collections import Counter
import json
from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parents[1]
MANIFEST = Path(".repopt/repo-loop.yaml")
SPINE = Path("docs/cogent-design/README.md")
MAP_HEADING = "## Implementation and verification map"
MAX_LINES = 2000


def read(root, path):
    try:
        return (root / path).read_text(encoding="utf-8")
    except (OSError, UnicodeError) as error:
        raise ValueError(f"{path}: cannot read: {error}") from error


def subsystems(text):
    """Read only the simple subsystem section; never guess at YAML semantics."""
    lines = text.splitlines()
    # Quoted top-level keys could encode a second subsystem declaration (even
    # with YAML escapes). This simple manifest dialect uses plain root keys.
    if any(line.startswith(('"', "'", "?", "&", "!", "<<", "---", "%")) for line in lines):
        raise ValueError(f"{MANIFEST}: unsupported top-level manifest syntax")
    headers = [line for line in lines if re.match(r"subsystems\s*:", line)]
    if headers != ["subsystems:"]:
        raise ValueError(f"{MANIFEST}: expected one plain subsystems section")
    result = {}
    current = None
    for line in lines[lines.index("subsystems:") + 1:]:
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        if not line[0].isspace():
            break
        match = re.fullmatch(r"  ([a-z][a-z0-9_]*):", line)
        if match:
            current = match[1]
            if current in result:
                raise ValueError(f"{MANIFEST}: duplicate subsystem {current}")
            result[current] = {}
            continue
        match = re.fullmatch(r"    (paths|required_capabilities|fast_check): (.+)", line)
        if current is None or not match:
            raise ValueError(f"{MANIFEST}: unsupported subsystem syntax: {line.strip()}")
        key, raw = match.groups()
        if key in result[current]:
            raise ValueError(f"{MANIFEST}: {current}: duplicate field {key}")
        try:
            value = json.loads(raw)
        except ValueError as error:
            raise ValueError(f"{MANIFEST}: {current}.{key}: unsupported scalar/list") from error
        valid = isinstance(value, str) and bool(value.strip()) if key == "fast_check" else (
            isinstance(value, list) and bool(value)
            and all(isinstance(item, str) and item.strip() for item in value)
        )
        if not valid:
            raise ValueError(f"{MANIFEST}: {current}.{key}: expected nonempty string{' list' if key != 'fast_check' else ''}")
        result[current][key] = value
    if not result:
        raise ValueError(f"{MANIFEST}: no subsystems")
    for name, fields in result.items():
        if not {"paths", "fast_check"} <= fields.keys():
            raise ValueError(f"{MANIFEST}: {name}: missing paths or fast_check")
    return result


def inspect(root):
    root = root.resolve()
    findings = []
    try:
        manifest = subsystems(read(root, MANIFEST))
        text = read(root, SPINE)
    except ValueError as error:
        return [str(error)]
    lines = text.splitlines()
    if len(lines) > MAX_LINES:
        findings.append(f"{SPINE}: {len(lines)} lines exceeds cap {MAX_LINES}")
    if lines.count(MAP_HEADING) != 1:
        return sorted(findings + [f"{SPINE}: expected one {MAP_HEADING!r} section"])
    section = []
    for line in lines[lines.index(MAP_HEADING) + 1:]:
        if line.startswith("## "):
            break
        if line.startswith("|"):
            section.append(line)
    header = "| Subsystem | Canonical docs / implementation roots | Fast check (from repository root) |"
    separator = "| --- | --- | --- |"
    if section[:2] != [header, separator]:
        return sorted(findings + [f"{SPINE}: unsupported map table header"])
    counts = Counter()
    for line in section[2:]:
        cells = [cell.strip().replace(r"\|", "|") for cell in re.split(r"(?<!\\)\|", line)[1:-1]]
        if not line.endswith("|") or len(cells) != 3:
            findings.append(f"{SPINE}: malformed map row: {line}")
            continue
        name, links, command = cells
        counts[name] += 1
        if name not in manifest:
            findings.append(f"{SPINE}: unknown subsystem row {name}")
        elif command != f"`{manifest[name]['fast_check']}`":
            findings.append(f"{SPINE}: {name}: fast_check differs from manifest")
        targets = re.findall(r"\[[^\]\n]+\]\(([^()\s]+)\)", links)
        remainder = re.sub(r"\[[^\]\n]+\]\(([^()\s]+)\)", "", links)
        if not targets or remainder.strip(" ,·"):
            findings.append(f"{SPINE}: {name}: expected inline local path links")
        for target in targets:
            path = (root / SPINE.parent / target).resolve()
            if ":" in target or "#" in target or "?" in target or not path.is_relative_to(root):
                findings.append(f"{SPINE}: {name}: not a local map target: {target}")
            elif not path.exists():
                findings.append(f"{SPINE}: {name}: missing map target: {target}")
    for name in sorted(manifest.keys() | counts.keys()):
        if counts[name] != 1:
            findings.append(f"{SPINE}: {name}: expected one row, found {counts[name]}")
    return sorted(findings)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    args = parser.parse_args()
    findings = inspect(args.root)
    if findings:
        print("\n".join(findings), file=sys.stderr)
        return 1
    print("Architecture spine and subsystem map: OK")
    return 0


if __name__ == "__main__":
    sys.exit(main())
