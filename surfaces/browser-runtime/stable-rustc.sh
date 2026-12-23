#!/usr/bin/env bash
# rustc for build.sh. Cargo names a crate by a hash of the path of its sources, and the
# order of the functions in the output follows from that. Its name and version do as well.
set -euo pipefail
args=()
for arg; do
  [[ $arg == metadata=* ]] && arg="metadata=$CARGO_PKG_NAME-$CARGO_PKG_VERSION"
  args+=("$arg")
done
exec "${args[@]}"
