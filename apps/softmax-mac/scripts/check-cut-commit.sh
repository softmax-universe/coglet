#!/bin/bash
# Print commit=SHA if it may be released:
#   check-cut-commit.sh [--auto-preview] COMMIT MAIN_SHA
#
# Main keeps moving during the hour-long Mac run, so a cut names the commit that
# passed. Needs full history and tags.
# With --auto-preview, non-eligible states (already released, 24h preview
# cooldown, workflow drift, or no full passing Mac run) print should_cut=false
# and exit 0 so scheduled workflow_run triggers skip cleanly instead of failing.
set -euo pipefail
auto_preview=false
if [[ "${1:-}" == "--auto-preview" ]]; then
  auto_preview=true
  shift
fi
commit=$1 main=$2 repo=${GITHUB_REPOSITORY:?}
refuse() {
  if $auto_preview; then
    echo "Skipping auto-preview cut for $commit: $1" >&2
    echo "should_cut=false"
    exit 0
  fi
  echo "Cannot cut $commit: $1" >&2
  exit 1
}
[[ "$commit" =~ ^[0-9a-f]{40}$ ]] || refuse "not a full commit SHA."
git merge-base --is-ancestor "$commit" "$main" || refuse "not on main."
# Each RC gets a higher build number, so Macs would "update" to older code.
released=$(git tag --list 'softmax-mac-v*' --contains "$commit" | tr '\n' ' ')
[[ -z "$released" ]] || refuse "already released in $released"
# GitHub denies the workflow token a ref whose workflow files differ from main's.
git diff --quiet "$commit" "$main" -- .github/workflows ||
  refuse "workflow files changed on main since. Choose a newer commit, or have a person push the tag."
# A release installs itself on every Mac that follows the preview feed, so an app,
# bot, or automated preview cut may cut at most one a day. Releases that failed count too.
if $auto_preview || [[ "${ACTOR:?}" == *'[bot]' ]]; then
  since=$(python3 -c 'import time; print(time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(time.time() - 86400)))')
  recent=$(gh api "repos/$repo/actions/workflows/softmax-mac-release.yml/runs?created=%3E%3D$since&per_page=100" --paginate \
    --jq '.workflow_runs[] | select(.head_branch // "" | startswith("softmax-mac-v")) | .head_branch' | tr '\n' ' ')
  [[ -z "${recent// }" ]] || refuse "${ACTOR:-auto-preview} may cut one release in 24 hours, and there was $recent"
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
  if $complete; then
    echo "commit=$commit"
    if $auto_preview; then echo "should_cut=true"; fi
    exit 0
  fi
done
refuse "no passing full Mac run. Dispatch softmax-mac-deep.yml on main first."
