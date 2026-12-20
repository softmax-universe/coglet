#!/usr/bin/env python3
"""Enforce the <60s wall-clock CI budget on fast PR/merge_group Linux checks.

Usage:
  Start of job:
    echo "CI_JOB_START_EPOCH=$(date +%s)" >> "$GITHUB_ENV"

  End of job:
    python3 scripts/ci/check_ci_budget.py --job <name> --budget 60 [--cold-budget 120] [--is-cold 0|1]

Exits non-zero if elapsed seconds exceed `--budget` (or `--cold-budget` when `--is-cold 1`).
"""
from __future__ import annotations

import argparse
import os
import sys
import time


def check_budget(
    job: str,
    start_epoch: float,
    now_epoch: float,
    budget_s: int = 60,
    cold_budget_s: int | None = None,
    is_cold: bool = False,
) -> tuple[bool, int, int, str]:
    elapsed = max(0, int(round(now_epoch - start_epoch)))
    limit = cold_budget_s if (is_cold and cold_budget_s is not None) else budget_s
    if elapsed > limit:
        mode = "cold-cache " if (is_cold and cold_budget_s is not None) else ""
        msg = (
            f"::error::CI budget exceeded for `{job}`: {elapsed}s > {limit}s "
            f"({mode}limit; fast PR checks must stay under {budget_s}s)"
        )
        return False, elapsed, limit, msg
    if is_cold and elapsed > budget_s:
        msg = (
            f"::warning::CI budget cold-cache pass for `{job}`: {elapsed}s "
            f"(exceeded warm {budget_s}s target, within {limit}s cold-seed cap)"
        )
        return True, elapsed, limit, msg
    msg = f"CI budget ok for `{job}`: {elapsed}s <= {limit}s"
    return True, elapsed, limit, msg


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--job", required=True)
    parser.add_argument("--budget", type=int, default=60)
    parser.add_argument("--cold-budget", type=int, default=None)
    parser.add_argument("--is-cold", default="0")
    parser.add_argument("--start-epoch", type=float, default=None)
    args = parser.parse_args(argv)

    start = args.start_epoch
    if start is None:
        raw = os.environ.get("CI_JOB_START_EPOCH", "").strip()
        if not raw:
            print(f"::error::CI_JOB_START_EPOCH not set for `{args.job}`", file=sys.stderr)
            return 2
        start = float(raw)

    is_cold = str(args.is_cold).strip().lower() in ("1", "true", "yes")
    ok, _elapsed, _limit, msg = check_budget(
        args.job,
        start,
        time.time(),
        budget_s=args.budget,
        cold_budget_s=args.cold_budget,
        is_cold=is_cold,
    )
    print(msg)
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
