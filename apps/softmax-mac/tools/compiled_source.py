"""Exact regular-file source snapshot for managed compiled preparation.

Uses the ADR-0035 Git SHA-256 object framing, without creating a repository.
The caller checks the same snapshot again after compilation/qualification.
"""
import hashlib
import subprocess
from pathlib import Path


def object_id(kind, body):
    return hashlib.sha256(f"{kind} {len(body)}\0".encode() + body).digest()


def tree_id(files):
    root = {}
    for path, raw in files.items():
        parts = path.split("/")
        if any(p in ("", ".", "..") for p in parts):
            raise ValueError("invalid source path")
        node = root
        for part in parts[:-1]:
            node = node.setdefault(part, {})
        node[parts[-1]] = raw
    def tree(node):
        entries = []
        for name, value in node.items():
            directory = isinstance(value, dict)
            entries.append((name.encode() + (b"/" if directory else b""),
                (b"40000 " if directory else b"100644 ") + name.encode() + b"\0" +
                (tree(value) if directory else object_id("blob", value))))
        return object_id("tree", b"".join(body for _, body in sorted(entries)))
    # code_tree_hash hashes the absolute /code subtree, not just its contents.
    return tree({"code": root}).hex()


def snapshot(repo):
    names = subprocess.check_output(["git", "ls-files", "-z"], cwd=repo).split(b"\0")
    files = {}
    for name in names:
        if not name:
            continue
        relative = name.decode()
        path = Path(repo) / relative
        # Materialize in-repository source aliases as regular snapshot bytes.
        # Never follow an alias outside this build's source custody.
        if not path.resolve().is_relative_to(Path(repo).resolve()) or not path.is_file():
            raise ValueError("managed source snapshot requires in-repository regular files")
        files[relative] = path.read_bytes()
    if not files:
        raise ValueError("empty source snapshot")
    return tree_id(files)
