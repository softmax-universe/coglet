#!/usr/bin/env python3
"""Fail a pull request or merge queue job that takes a minute or longer.

Usage:
  Start of job:
    echo "CI_JOB_START_EPOCH=$(date +%s)" >> "$GITHUB_ENV"

  End of job:
    python3 scripts/ci/check_ci_budget.py --job <name> --budget 55

The clock runs between those two steps. GitHub spends up to five seconds more on
setting up and cleaning up the runner, so a 55s budget keeps the job under 60s.
"""
from __future__ import annotations

import argparse
import os
import sys
import time


def check_budget(job: str, start_epoch: float, now_epoch: float, budget_s: int = 55) -> tuple[bool, int, str]:
    elapsed = max(0, int(round(now_epoch - start_epoch)))
    if elapsed > budget_s:
        return False, elapsed, (
            f"::error::CI budget exceeded for `{job}`: {elapsed}s > {budget_s}s. "
            "Pull request and merge queue jobs must finish within a minute."
        )
    return True, elapsed, f"CI budget ok for `{job}`: {elapsed}s <= {budget_s}s"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--job", required=True)
    parser.add_argument("--budget", type=int, default=55)
    parser.add_argument("--start-epoch", type=float, default=None)
    args = parser.parse_args(argv)

    start = args.start_epoch
    if start is None:
        raw = os.environ.get("CI_JOB_START_EPOCH", "").strip()
        if not raw:
            print(f"::error::CI_JOB_START_EPOCH not set for `{args.job}`", file=sys.stderr)
            return 2
        start = float(raw)

    ok, _elapsed, msg = check_budget(args.job, start, time.time(), budget_s=args.budget)
    print(msg)
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
