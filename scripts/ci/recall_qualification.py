#!/usr/bin/env python3
"""Version-aware recall coverage; never substitutes another qualification tree."""
from pathlib import Path
import subprocess

from ci_inputs import HEX_OID_RE

# First executable recall guest. Only older PR heads may defer this coverage;
# merge_group/push/schedule/workflow_call always qualify the integrated recall guest.
RECALL_INTRODUCTION = "c456d60b4267cc7613594367005c1c862ff745ed"
RECALL_INPUTS = (
    "Cargo.toml", "Cargo.lock", "src/lib.rs", "src/commands.rs",
    "tests/guest.rs", "tests/compiled.rs", "tests/sdk_compat.rs",
    "tests/support/mod.rs",
)


def recall_required(repo: Path, sha: str, event: str, *, introduction=RECALL_INTRODUCTION) -> bool:
    if not HEX_OID_RE.fullmatch(sha) or not HEX_OID_RE.fullmatch(introduction):
        raise ValueError("recall qualification requires immutable commit SHAs")
    if event not in ("pull_request", "push", "merge_group", "workflow_call", "workflow_dispatch", "schedule"):
        raise ValueError("unsupported qualification event")
    for rev in (sha, introduction):
        subprocess.run(["git", "-C", str(repo), "cat-file", "-e", f"{rev}^{{commit}}"], check=True)
    ancestor = subprocess.run(
        ["git", "-C", str(repo), "merge-base", "--is-ancestor", introduction, sha],
        check=False,
    ).returncode
    if ancestor not in (0, 1):
        raise ValueError("cannot establish recall source ancestry")
    entries = subprocess.check_output(
        ["git", "-C", str(repo), "ls-tree", "-r", "-z", sha, "--", "coglets/recall"]
    )
    required = event != "pull_request" or ancestor == 0 or bool(entries)
    if required:
        for name in RECALL_INPUTS:
            path = "coglets/recall/" + name
            entry = subprocess.check_output(
                ["git", "-C", str(repo), "ls-tree", "-z", sha, "--", path]
            ).split(b"\t", 1)
            if (len(entry) != 2 or entry[1] != path.encode() + b"\0"
                    or entry[0].split()[:2] not in ([b"100644", b"blob"], [b"100755", b"blob"])):
                raise ValueError(f"required recall input is not a regular Git blob: {path}")
    return required


if __name__ == "__main__":
    import os
    print(str(recall_required(Path.cwd(), os.environ["SELECTED_SHA"], os.environ["EVENT_NAME"])).lower())
