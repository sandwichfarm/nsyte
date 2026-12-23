#!/usr/bin/env bash
# Publish only from the isolated Next job. Local runs can prepare and check the same artifacts.
set -euo pipefail

version=$(node scripts/next.mjs version)
tag="v$version"
stable="${tag%-rust}"
repo=sandwichfarm/nsyte

if [[ "$#" != 1 || ( "$1" != --check && "$1" != --publish && "$1" != --verify ) ]]; then
  echo "Usage: scripts/release.sh --check | --publish | --verify" >&2
  exit 1
fi

# The read-only deploy job has only the site artifact. Recheck the live release
# there, since a deploy-only retry can reuse a previous publish job's outputs.
if [[ "$1" != --verify ]]; then
  node scripts/next.mjs checksums
fi
files=$(node scripts/next.mjs files)
assets=(artifacts/SHA256SUMS)
while IFS= read -r file; do
  assets+=("artifacts/$file")
done <<< "$files"

if [[ "$1" == --check ]]; then
  echo "Verified release files for $tag"
  exit 0
fi

if [[ "${GITHUB_REPOSITORY:-}" != "$repo" || "${GITHUB_EVENT_NAME:-}" != push ||
      "${GITHUB_REF:-}" != refs/heads/rust || "${GITHUB_SHA:-}" != "$(git rev-parse HEAD)" ]]; then
  echo "Next releases require a push to $repo's rust branch at the checked-out commit." >&2
  exit 1
fi

# A rerun of an old job must never replace a newer release or its website.
current=$(gh api "repos/$repo/git/ref/heads/rust" --jq .object.sha)
latest=$(gh api "repos/$repo/releases/latest" --jq .tag_name)
if [[ "$current" != "$GITHUB_SHA" || "$latest" != "$stable" ]]; then
  echo "No publication. Current rust is $current and Stable is $latest."
  exit 0
fi

if [[ "$1" == --publish ]]; then
  # GitHub squash-merges the sync PRs. The original Stable commit need not
  # occur in rust's own history, so check the recorded main snapshot.
  ./scripts/check-next-base.sh
  git merge-base --is-ancestor "refs/tags/$stable" "$(cat .github/next-base)"
  if git show-ref --verify --quiet "refs/tags/$tag"; then
    echo "$tag already exists. Keeping its original binaries."
  else
    gh release create "$tag" "${assets[@]}" --repo "$repo" \
      --target "$GITHUB_SHA" --prerelease --latest=false \
      --title "nsyte Next $tag" --notes-file .github/next-release.md
  fi
fi

# Do not link the website to a missing, incomplete, draft or Stable release.
release=$(gh release view "$tag" --repo "$repo" --json tagName,isDraft,isPrerelease,assets)
jq -e --arg tag "$tag" \
  '.tagName == $tag and .isDraft == false and .isPrerelease == true' <<< "$release" >/dev/null
for asset in "${assets[@]}"; do
  jq -e --arg name "${asset##*/}" \
    'any(.assets[]; .name == $name and .state == "uploaded" and .size > 0)' <<< "$release" >/dev/null || {
      echo "Missing, incomplete or empty $asset in $tag" >&2
      exit 1
    }
done
echo "deploy=true" >> "$GITHUB_OUTPUT"
