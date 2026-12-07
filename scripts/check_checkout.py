#!/usr/bin/env python3
"""Read-only, stdlib checkout preflight; not a general YAML/Markdown parser.

Frontmatter supports unindented key: scalar lines, blank lines and comments.
Scalars are plain strings, single-quoted strings (doubled quote escaping), or
JSON double-quoted strings. Whitespace-prefixed # starts a plain comment.
Collections, tags, anchors, aliases, block scalars and multiline values fail
closed. The idea index uses inline Markdown links in pipe-delimited rows;
links outside rows or inside fenced examples do not count as index entries.
"""
import argparse
from collections import Counter
from datetime import date
import json
from pathlib import Path
import re

REQUIRED_FILES = (
    "Cargo.toml", "Cargo.lock", "OPTIMIZE.md", "docs/plan.md",
    "docs/cogent-design/README.md",
)
FIELDS = ("status", "priority", "issue", "source", "created")
STATUSES = {"idea", "proposed", "ready", "in-progress", "passed",
            "weak-evidence", "rejected", "shipped"}
PRIORITIES = {"high", "medium", "low"}
LINK = re.compile(r"(?<!!)\[[^\]\n]*\]\(([^\s()]+)\)")


def scalar(raw):
    """Decode only the explicitly supported scalar subset, or refuse it."""
    raw = raw.strip()
    if raw.startswith('"'):
        value, end = json.JSONDecoder().raw_decode(raw)
        tail = raw[end:].strip()
        if not isinstance(value, str) or (tail and not tail.startswith('#')):
            raise ValueError("invalid quoted scalar")
    elif raw.startswith("'"):
        match = re.fullmatch(r"'((?:[^']|'')*)'\s*(?:#.*)?", raw)
        if not match:
            raise ValueError("invalid quoted scalar")
        value = match[1].replace("''", "'")
    else:
        value = re.split(r"\s+#", raw, maxsplit=1)[0].rstrip()
        if (not value or value[0] in "[]{}&*!|>@`#%,'\""
                or re.search(r":(?:\s|$)", value)
                or value in {"null", "Null", "NULL", "~", "true", "false"}
                or value.startswith(("- ", "? "))):
            raise ValueError("unsupported plain scalar")
    if not value.strip() or any(ord(c) < 32 for c in value):
        raise ValueError("empty or multiline scalar")
    return value


def frontmatter(text, report):
    lines = text.splitlines()
    if not lines or lines[0] != "---":
        report("frontmatter", "missing opening ---")
        return
    try:
        end = lines.index("---", 1)
    except ValueError:
        report("frontmatter", "missing closing ---")
        return
    values = {}
    seen = set()
    for number, line in enumerate(lines[1:end], 2):
        if not line.strip() or line.lstrip().startswith('#'):
            continue
        match = re.fullmatch(r"([A-Za-z_][A-Za-z0-9_-]*):[ \t]*(.*)", line)
        if not match:
            report("frontmatter", f"line {number}: expected key: scalar")
            continue
        key, raw = match.groups()
        if key in seen:
            report(key, "duplicate key")
        seen.add(key)
        try:
            values[key] = scalar(raw)
        except ValueError:
            report(key, f"line {number}: malformed or unsupported scalar")
    for key in FIELDS:
        if key not in seen:
            report(key, "missing required field")
    if "status" in values and values["status"] not in STATUSES:
        report("status", "invalid enum")
    if "priority" in values and values["priority"] not in PRIORITIES:
        report("priority", "invalid enum")
    if "issue" in values and not re.fullmatch(r"[1-9][0-9]*", values["issue"]):
        report("issue", "expected positive integer")
    if "created" in values:
        try:
            if not re.fullmatch(r"[0-9]{4}-[0-9]{2}-[0-9]{2}", values["created"]):
                raise ValueError
            date.fromisoformat(values["created"])
        except ValueError:
            report("created", "expected ISO calendar date YYYY-MM-DD")


def check(root):
    """Return sorted path/field diagnostics without changing the checkout."""
    root = Path(root).resolve()
    findings = []

    def report(path, field, message):
        findings.append(f"{path}: {field}: {message}")

    def read(path):
        try:
            return (root / path).read_text(encoding="utf-8")
        except (OSError, UnicodeError):
            report(path, "file", "cannot read UTF-8 file")
            return None

    for path in REQUIRED_FILES:
        if not (root / path).is_file():
            report(path, "file", "missing required file")
    ideas_dir = root / "docs/ideas"
    if not ideas_dir.is_dir():
        report("docs/ideas", "directory", "missing required directory")
    ideas = sorted(p for p in ideas_dir.glob("*.md") if p.name != "README.md")
    for idea in ideas:
        path = idea.relative_to(root).as_posix()
        text = read(path)
        if text is not None:
            frontmatter(text, lambda field, message, p=path: report(p, field, message))
    index_path = "docs/ideas/README.md"
    index = read(index_path)
    counts = Counter()
    if index is not None:
        fence = None
        for line in index.splitlines():
            stripped = line.lstrip()
            marker = re.match(r"(`{3,}|~{3,})", stripped)
            if marker:
                token = marker[1]
                if fence is None:
                    fence = token
                elif token[0] == fence[0] and len(token) >= len(fence):
                    fence = None
                continue
            if fence or not stripped.startswith('|'):
                continue
            for target in LINK.findall(line):
                if re.match(r"[A-Za-z][A-Za-z0-9+.-]*:", target) or target.startswith('#'):
                    continue
                local = target.split('#', 1)[0].split('?', 1)[0]
                resolved = (ideas_dir / local).resolve()
                if not resolved.is_file():
                    report(index_path, "index", f"missing target {target}")
                counts[resolved] += 1
        for idea in ideas:
            count = counts[idea.resolve()]
            if count != 1:
                report(idea.relative_to(root).as_posix(), "index",
                       f"expected exactly one index row link, found {count}")
    return sorted(findings)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    args = parser.parse_args(argv)
    findings = check(args.root)
    for finding in findings:
        print(finding)
    if not findings:
        print("Checkout health: OK")
    return 1 if findings else 0


if __name__ == "__main__":
    raise SystemExit(main())
