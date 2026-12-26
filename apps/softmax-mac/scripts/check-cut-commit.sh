#!/bin/bash
# Print commit=SHA if it may be released: check-cut-commit.sh COMMIT MAIN_SHA
#
# Main keeps moving during the hour-long Mac run, so a cut names the commit that
# passed. Needs full history and tags.
set -euo pipefail
commit=$1 main=$2 repo=${GITHUB_REPOSITORY:?}
refuse() { echo "Cannot cut $commit: $1" >&2; exit 1; }
[[ "$commit" =~ ^[0-9a-f]{40}$ ]] || refuse "not a full commit SHA."
git merge-base --is-ancestor "$commit" "$main" || refuse "not on main."
# Each RC gets a higher build number, so Macs would "update" to older code.
released=$(git tag --list 'softmax-mac-v*' --contains "$commit" | tr '\n' ' ')
[[ -z "$released" ]] || refuse "already released in $released"
# GitHub denies the workflow token a ref whose workflow files differ from main's.
git diff --quiet "$commit" "$main" -- .github/workflows ||
  refuse "workflow files changed on main since. Choose a newer commit."
# A release installs itself on every Mac that follows the preview feed, so an app or bot may
# cut one a day. Releases that failed count too.
if [[ "${ACTOR:?}" == *'[bot]' ]]; then
  since=$(python3 -c 'import time; print(time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(time.time() - 86400)))')
  recent=$(gh api "repos/$repo/actions/workflows/softmax-mac-release.yml/runs?created=%3E%3D$since&per_page=100" --paginate \
    --jq '.workflow_runs[] | select((.display_title | startswith("Release softmax-mac-v")) or (.head_branch // "" | startswith("softmax-mac-v"))) | "\(.display_title) (\(.head_branch))"' | tr '\n' ' ')
  [[ -z "${recent// }" ]] || refuse "$ACTOR may cut one release in 24 hours, and there was $recent"
fi
# A run that skipped its Mac jobs proves nothing about the app.
runs=$(gh api "repos/$repo/actions/workflows/softmax-mac-deep.yml/runs?head_sha=$commit&status=success&per_page=100" \
  --jq '.workflow_runs[] | select(.head_branch == "main" and .event != "pull_request") | .id')
for run in $runs; do
  passed=$(gh api "repos/$repo/actions/runs/$run/jobs?per_page=100" --jq '[.jobs[] | select(.conclusion == "success") | .name] | join(" ")')
  complete=true
  for job in macos-swift-packages macos-snapshots macos-runtime-conformance macos-app-release; do
    [[ " $passed " == *" $job "* ]] || complete=false
  done
  if $complete; then echo "commit=$commit"; exit 0; fi
done
refuse "no passing full Mac run. Dispatch softmax-mac-deep.yml on main first."
