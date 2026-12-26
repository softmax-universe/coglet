#!/usr/bin/env bash
# Print commit=SHA of a tag that may be signed and published: check-release-tag.sh TAG MAIN_SHA
set -euo pipefail
tag=$1 main=$2
refuse() { echo "Can't release $tag: $1" >&2; exit 1; }
[[ "$tag" =~ ^softmax-mac-v[0-9]+\.[0-9]+\.[0-9]+(-(rc|beta)[0-9]+)?$ ]] || refuse "expected softmax-mac-vX.Y.Z, optionally with -rcN or -betaN"
# An app or bot releases by a cut, which checks the commit and its daily limit. The cut starts
# this as github-actions[bot].
if [[ "${ACTOR:?}" == *'[bot]' ]]; then
  [[ "$ACTOR" == 'github-actions[bot]' ]] || refuse "$ACTOR may only release with cut_rc"
  [[ "$tag" == *-rc* ]] || refuse "only a person may release this version"
fi
commit=$(git rev-parse --verify -q "refs/tags/$tag^{commit}") || refuse "there is no such tag"
# The release job runs this commit's scripts next to the signing keys, so main must contain it.
git merge-base --is-ancestor "$commit" "$main" || refuse "its commit is not on main"
echo "commit=$commit"
