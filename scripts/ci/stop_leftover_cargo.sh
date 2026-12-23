#!/usr/bin/env bash
# Stop cargo and rustc after a job is cancelled or reaches its time limit.
# The runner stops only the step's shell. Leftover builds keep writing to
# target/, which can break the archive that rust-cache makes next.
set -euo pipefail

pkill -x cargo || true
pkill -x rustc || true
for _ in {1..40}; do
  pgrep -x 'cargo|rustc' >/dev/null || exit 0
  sleep 0.5
done
echo "::warning::cargo or rustc is still running"
