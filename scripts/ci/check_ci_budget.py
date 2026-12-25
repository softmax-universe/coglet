#!/usr/bin/env python3
"""Fail a pull request or merge queue job whose own work takes a minute or longer.

Usage:
  Start of job:
    echo "CI_JOB_START_EPOCH=$(date +%s)" >> "$GITHUB_ENV"

  Right after actions/checkout, which must directly follow the start step:
    echo "CI_CHECKOUT_DONE_EPOCH=$(date +%s)" >> "$GITHUB_ENV"

  End of job:
    python3 scripts/ci/check_ci_budget.py --job <name> --budget 55

The clock runs between those two steps. GitHub spends up to five seconds more on
setting up and cleaning up the runner, so a 55s budget keeps the job under 60s.

The checkout's own time is left out: how fast GitHub hands over the repository is
not something this repository controls. The job's `timeout-minutes` still bounds
it. Without CI_CHECKOUT_DONE_EPOCH the whole time counts.
"""
from __future__ import annotations

import argparse
import os
import sys
import time

SLOW_CHECKOUT_S = 10


def checkout_report(job: str, checkout_s: float) -> str:
    seconds = int(round(checkout_s))
    msg = f"Checkout for `{job}` took {seconds}s, not counted against the CI budget"
    return f"::warning::{msg}. GitHub was slow." if seconds > SLOW_CHECKOUT_S else msg


def check_budget(job: str, start_epoch: float, now_epoch: float, budget_s: int = 55,
                 checkout_s: float = 0) -> tuple[bool, int, str]:
    elapsed = max(0, int(round(now_epoch - start_epoch - checkout_s)))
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
    parser.add_argument("--checkout-done-epoch", type=float, default=None)
    args = parser.parse_args(argv)

    start = args.start_epoch
    if start is None:
        raw = os.environ.get("CI_JOB_START_EPOCH", "").strip()
        if not raw:
            print(f"::error::CI_JOB_START_EPOCH not set for `{args.job}`", file=sys.stderr)
            return 2
        start = float(raw)

    done = args.checkout_done_epoch
    if done is None:
        raw = os.environ.get("CI_CHECKOUT_DONE_EPOCH", "").strip()
        done = float(raw) if raw else None
    checkout_s = 0.0
    if done is not None:
        checkout_s = max(0.0, done - start)
        print(checkout_report(args.job, checkout_s))

    ok, _elapsed, msg = check_budget(args.job, start, time.time(), budget_s=args.budget,
                                     checkout_s=checkout_s)
    print(msg)
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
