#!/usr/bin/env python3
"""Check Cargo layering, control-message sealing rights and case-only path collisions.

Python 3.11+, stdlib only. All manifests, including standalone coglets and nested
workspaces, participate; optional, target, build and dev dependencies are read.
Direct edges of every kind obey boundaries. Transitive checks and cycle detection
use production/build edges: Cargo dev graphs intentionally contain cycles and the
guest SDK's native test harness reaches the router through coglet-mock. This is
not permission for a production guest dependency on that harness.

The Rust check is a conservative source lint, NOT a Rust resolver or security
sandbox: token identifiers (including imports/aliases, comments and strings) and
explicit Type::seal references are reserved to the authority's canonical crate.
Private fields and non-deserializable tokens complement this lint. Authorities
must never export their tokens, sealing wrappers, or trust serialized envelopes.
"""
import argparse
from collections import deque
import os
from pathlib import Path
import re
import subprocess
import sys
import tomllib

ROOT = Path(__file__).resolve().parents[1]
SKIP_DIRS = {".git", "target", "node_modules", "__pycache__"}
DEPENDENCY_KINDS = {"dependencies", "build-dependencies", "dev-dependencies"}
IDEA_STATUSES = {"idea", "proposed", "ready", "in-progress", "passed", "weak-evidence", "rejected", "shipped"}
# (authority package, canonical directory, token). Opening is read-only and not
# exclusive: patch/rollback/set-aside -> fast-loop/installer; attestation -> router.
# Retired optimizer envelopes have no live sealing owner. Keep their tokens
# reserved to Types contract tests rather than granting a replacement authority.
MESSAGE_RIGHTS = {
    "AcceptedPolicyPatch": ("coglet-hub", "crates/coglet-hub/src/gate", "GateSealer"),
    "GateAttestation": ("coglet-hub", "crates/coglet-hub/src/gate", "GateSealer"),
    "RollbackRequest": ("coglet-types", "crates/coglet-types", "OptimizerSealer"),
    "SetAsideStatements": ("coglet-types", "crates/coglet-types", "OptimizerSealer"),
}


def files(root):
    for directory, dirs, names in os.walk(root):
        dirs[:] = sorted(d for d in dirs if d not in SKIP_DIRS)
        for name in sorted(names):
            if name == "Cargo.toml" or name.endswith(".rs"):
                yield Path(directory) / name


def dependency_tables(table):
    for key, value in table.items():
        if key in DEPENDENCY_KINDS:
            yield key, value
        elif key == "target":
            for target in value.values():
                yield from dependency_tables(target)


def forbidden(source, destination, directory):
    if destination == "coglet-mcp-surface":
        # Host adapter process with operator authority: nothing links it.
        return True
    if source in {"coglet-types", "coglet-actors"}:
        return True
    if source == "coglet-extension-catalog":
        # Shared host-only leaf: its parser must not grow host authority.
        return destination != "coglet-types"
    guest = directory in {"sdk/guest-rust", "sdk/fast-loop", "sdk/memory", "sdk/skills", "sdk/coglet-kinds"}
    # sim/coglet-gate is Python-only, so it has no Cargo graph entry.
    # Match identities too, so a rename/move cannot silently drop the boundary.
    guest |= source in {"coglet-guest-rust", "coglet-fast-loop", "coglet-memory", "coglet-skills", "coglet-kinds"}
    if guest or source.startswith("coglet-engine") or source == "coglet-gate":
        return destination in {"coglet-hub", "coglet-llm"} or (
            guest and destination == "coglet-extension-catalog")
    return False


def inspect(root):
    root = root.resolve()
    inventory = list(files(root))
    manifests = {p.parent: tomllib.loads(p.read_text()) for p in inventory if p.name == "Cargo.toml"}
    packages = {p: m["package"]["name"] for p, m in manifests.items() if "package" in m}
    names = {}
    for path, name in packages.items():
        if name in names:
            raise ValueError(f"duplicate internal package identity {name}")
        names[name] = path
    graph = {name: set() for name in names}
    edges = []
    findings = []
    for directory, source in packages.items():
        manifest = manifests[directory]
        for kind, dependencies in dependency_tables(manifest):
            for alias, original in dependencies.items():
                dep = original if isinstance(original, dict) else {}
                base = directory
                if dep.get("workspace"):
                    owner = next((p for p in (directory, *directory.parents)
                                  if p in manifests and "workspace" in manifests[p]), None)
                    if owner is None:
                        raise ValueError(f"{source}: no workspace for dependency {alias}")
                    dep = manifests[owner]["workspace"].get("dependencies", {}).get(alias)
                    if dep is None:
                        raise ValueError(f"{source}: missing workspace dependency {alias}")
                    dep = dep if isinstance(dep, dict) else {}
                    base = owner
                destination = dep.get("package", alias)
                if "path" in dep:
                    target = (base / dep["path"]).resolve()
                    if target in packages:
                        destination = packages[target]
                    elif target.is_relative_to(root):
                        raise ValueError(f"{source}: unresolved internal path dependency {alias}: {target}")
                    else:
                        # Legacy proof tools may refer outside this repository;
                        # never mistake those for an internal package by alias.
                        continue
                if destination not in names:
                    continue
                edges.append((source, destination, kind))
                relative = directory.relative_to(root).as_posix()
                if forbidden(source, destination, relative):
                    findings.append(f"{relative}/Cargo.toml: forbidden {kind}: {source} -> {destination}")
                if kind != "dev-dependencies":
                    graph[source].add(destination)

    # Production/build reachability prevents routing through a new helper crate.
    # Do not traverse dev edges: those are native qualification, not shipped code.
    for source in sorted(graph):
        queue = deque([(source, [source])])
        seen = {source}
        while queue:
            node, chain = queue.popleft()
            for destination in sorted(graph[node]):
                if destination == source:
                    findings.append("production dependency cycle: " + " -> ".join(chain + [source]))
                if destination in seen:
                    continue
                seen.add(destination)
                path = chain + [destination]
                if len(path) > 2 and forbidden(source, destination, names[source].relative_to(root).as_posix()):
                    findings.append("forbidden transitive dependency: " + " -> ".join(path))
                queue.append((destination, path))

    for path in inventory:
        if path.suffix != ".rs":
            continue
        owner = next((p for p in path.parents if p in packages), None)
        package = packages.get(owner)
        relative_owner = owner.relative_to(root).as_posix() if owner else None
        if package == "coglet-types" and relative_owner == "crates/coglet-types":
            continue  # Definitions and contract tests must construct every type.
        text = path.read_text()
        for message, (authority, canonical, token) in MESSAGE_RIGHTS.items():
            if package == authority and path.is_relative_to(root / canonical):
                continue
            aliases = {message}
            # Track conventional import/type aliases before checking associated
            # calls. Tokens are reserved even when imported under another name.
            while True:
                found = set(aliases)
                for alias in aliases:
                    found.update(re.findall(rf"\b{alias}\s+as\s+(\w+)", text))
                    found.update(re.findall(rf"\btype\s+(\w+)\s*=\s*(?:[\w]+\s*::\s*)*{alias}\s*;", text))
                if found == aliases:
                    break
                aliases = found
            alternatives = "|".join(re.escape(alias) for alias in sorted(aliases))
            pattern = rf"\b{token}\b|\b(?:{alternatives})\s*>?\s*::\s*seal\b"
            for match in re.finditer(pattern, text):
                line = text.count("\n", 0, match.start()) + 1
                findings.append(f"{path.relative_to(root)}:{line}: unauthorized {message} sealer reference; only {canonical}")
    return findings, packages, edges


def check_ideas_index(root):
    """docs/ideas/*.md frontmatter `status` must be allowed and match the README table."""
    directory = root / "docs/ideas"
    readme = directory / "README.md"
    if not readme.is_file():
        return []
    findings = []
    rows = {}
    for line in readme.read_text().splitlines():
        row = re.match(r"\|\s*\[[^\]]*\]\(([^)#\s]+\.md)\)\s*\|\s*`?([^`|]*?)`?\s*\|", line)
        if row:
            rows[row.group(1)] = row.group(2).strip()
    for path in sorted(directory.glob("*.md")):
        if path.name == "README.md":
            continue
        rel = path.relative_to(root).as_posix()
        head = path.read_text().split("\n---", 1)[0] if path.read_text().startswith("---") else ""
        found = re.search(r"^status:\s*(\S+)\s*(?:#.*)?$", head, re.M)
        if not found:
            findings.append(f"{rel}: missing frontmatter status")
            continue
        status = found.group(1).strip("\"'")
        if status not in IDEA_STATUSES:
            findings.append(f"{rel}: status {status!r} not in allowed set")
        if path.name not in rows:
            findings.append(f"{rel}: missing from docs/ideas/README.md table")
        elif rows[path.name] != status:
            findings.append(f"{rel}: README status {rows[path.name]!r} != frontmatter {status!r}")
    for name in sorted(set(rows) - {p.name for p in directory.glob("*.md")}):
        findings.append(f"docs/ideas/README.md: row for missing file {name}")
    return findings


def check_case_collisions(root):
    """Paths differing only by case cannot coexist on default macOS filesystems."""
    listed = subprocess.run(["git", "-C", str(root), "ls-files", "-z"], capture_output=True)
    if listed.returncode == 0:
        paths = os.fsdecode(listed.stdout).split("\0")
    else:  # Exported trees have no index.
        paths = []
        for directory, dirs, names in os.walk(root):
            dirs[:] = [d for d in dirs if d not in SKIP_DIRS]
            paths += [(Path(directory) / name).relative_to(root).as_posix() for name in names]
    spellings = {}
    for path in filter(None, paths):
        parts = path.split("/")
        for end in range(1, len(parts) + 1):
            prefix = "/".join(parts[:end])
            spellings.setdefault(prefix.casefold(), set()).add(prefix)
    return ["case-only path collision: " + ", ".join(sorted(found))
            for found in spellings.values() if len(found) > 1]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    parser.add_argument("--print-dag", action="store_true", help="print all internal edges with dependency kind")
    args = parser.parse_args()
    try:
        findings, packages, edges = inspect(args.root)
        findings += check_ideas_index(args.root.resolve())
        findings += check_case_collisions(args.root.resolve())
    except (OSError, ValueError, KeyError, TypeError) as error:
        print(f"structure: {error}", file=sys.stderr)
        return 1
    if args.print_dag:
        for source, destination, kind in sorted(set(edges)):
            print(f"{source} -> {destination} [{kind}]")
    for finding in sorted(set(findings)):
        print(finding)
    print(f"structure: {len(set(findings))} finding(s), {len(packages)} packages, {len(set(edges))} internal dependency edges")
    return int(bool(findings))


if __name__ == "__main__":
    sys.exit(main())