#!/usr/bin/env bash
set -euo pipefail

# Libtest exits successfully when a stale filter selects zero tests.
log=$(mktemp)
trap 'rm -f "$log"' EXIT
cargo test --release --locked -p coglet-runtime --features native-engine \
  --test native compiled_echo_timer_wake_starts_executes_and_stops \
  -- --ignored --test-threads=1 --format=pretty --color=never | tee "$log"
for mode in ffi socket; do
  grep -Fq "::${mode}_compiled_echo_timer_wake_starts_executes_and_stops ... ok" "$log" || {
    echo "Missing successful $mode echo smoke" >&2
    exit 1
  }
done
