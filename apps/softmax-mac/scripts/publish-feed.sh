#!/bin/bash
# Offer a signed appcast on an update channel: publish-feed.sh stable|preview APPCAST
#
# The feeds live on their own branch because GitHub locks a published release's
# assets. Raw branch files are public, need no token and can be replaced.
set -euo pipefail
channel=$1 appcast=$2 branch=softmax-mac-updates
[[ "$channel" == stable || "$channel" == preview ]] || { echo "Unknown channel: $channel" >&2; exit 2; }
file="$channel/appcast.xml"
scripts=$(cd "$(dirname "$0")" && pwd)
build() { PYTHONPATH="$scripts" python3 -c 'import sys, release_policy; print(release_policy.appcast_build(sys.argv[1]))' "$1"; }

work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
export GIT_INDEX_FILE="$work/index"
new=$(build "$appcast")
tip=$(git ls-remote origin "refs/heads/$branch" | cut -f1)
parent=()
if [[ -n "$tip" ]]; then
  git fetch --quiet --depth=1 origin "$tip"
  parent=(-p "$tip")
  git read-tree "$tip"
  if [[ -n "$(git ls-files ":/$file")" ]]; then
    git cat-file blob "$tip:$file" > "$work/current.xml"
    # Re-running an older failed release must not move the feed back.
    current=$(build "$work/current.xml")
    if (( current > new )); then echo "The $channel feed already offers build $current."; exit 0; fi
    if cmp -s "$appcast" "$work/current.xml"; then echo "The $channel feed already offers this build."; exit 0; fi
  fi
fi
# No filters: the feed signature covers these exact bytes.
blob=$(git hash-object -w --no-filters "$appcast")
git update-index --add --cacheinfo "100644,$blob,$file"
export GIT_AUTHOR_NAME='github-actions[bot]' GIT_AUTHOR_EMAIL='41898282+github-actions[bot]@users.noreply.github.com'
export GIT_COMMITTER_NAME=$GIT_AUTHOR_NAME GIT_COMMITTER_EMAIL=$GIT_AUTHOR_EMAIL
commit=$(git commit-tree "$(git write-tree)" ${parent[@]+"${parent[@]}"} \
  -m "Offer build $new on the $channel feed" -m 'Softmax reads its updates from this branch; do not delete it.')
# Never forced: a concurrent publisher makes this fail instead of losing its feed.
git push --quiet origin "$commit:refs/heads/$branch"
git fetch --quiet --depth=1 origin "refs/heads/$branch"
git cat-file blob "FETCH_HEAD:$file" | cmp - "$appcast"
echo "The $channel feed now offers build $new."
