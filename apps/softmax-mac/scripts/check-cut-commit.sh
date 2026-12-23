#!/bin/bash
# Print commit=SHA if it may be released: check-cut-commit.sh COMMIT MAIN_SHA
#
# Main keeps moving during the hour-long Mac run, so a cut names the commit that
# passed. A run that skipped its Mac jobs proves nothing about the app.
set -euo pipefail
commit=$1 main=$2 repo=${GITHUB_REPOSITORY:?}
[[ "$commit" =~ ^[0-9a-f]{40}$ ]] || { echo "Not a full commit SHA: $commit" >&2; exit 1; }
status=$(gh api "repos/$repo/compare/$commit...$main" --jq .status)
[[ "$status" == ahead || "$status" == identical ]] || { echo "$commit is not on main." >&2; exit 1; }
runs=$(gh api "repos/$repo/actions/workflows/softmax-mac-deep.yml/runs?head_sha=$commit&status=success&per_page=100" \
  --jq '.workflow_runs[] | select(.head_branch == "main") | .id')
for run in $runs; do
  passed=$(gh api "repos/$repo/actions/runs/$run/jobs?per_page=100" --jq '[.jobs[] | select(.conclusion == "success") | .name] | join(" ")')
  complete=true
  for job in macos-swift-packages macos-snapshots macos-runtime-conformance macos-app-release; do
    [[ " $passed " == *" $job "* ]] || complete=false
  done
  if $complete; then echo "commit=$commit"; exit 0; fi
done
echo "$commit has no passing full Mac run. Dispatch softmax-mac-deep.yml on main first." >&2
exit 1
