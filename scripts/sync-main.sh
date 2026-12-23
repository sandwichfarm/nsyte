#!/usr/bin/env bash
# Stage the net change since our previous sync. The repository squash-merges PRs,
# so a plain merge-base against rust would replay already reviewed main changes.
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"
branch=$(git branch --show-current)
if [[ -z "$branch" || "$branch" == main || "$branch" == rust || -n "$(git status --porcelain)" ]]; then
  echo "Use a clean topic branch based on rust. See CONTRIBUTING.md." >&2
  exit 1
fi

base=$(cat .github/next-base)
target=$(git rev-parse --verify --end-of-options "${1:-origin/main}^{commit}")
[[ "$base" =~ ^[0-9a-f]{40}$ ]]
git merge-base --is-ancestor "$base" "$target"
git merge-base --is-ancestor "$target" origin/main
if [[ "$base" == "$target" ]]; then
  echo "Already following $target"
  exit 0
fi

echo "Bringing main changes from $base through $target onto $branch"
git log --oneline "$base..$target"
# Main consumes its own changesets. Contributor and release instructions describe
# different processes on the two branches. Surface those changes for manual review.
if ! git diff --quiet "$base" "$target" -- CONTRIBUTING.md RELEASE.md; then
  echo "Review branch-specific instructions separately:"
  git diff --stat "$base" "$target" -- CONTRIBUTING.md RELEASE.md
fi
changes=("$base" "$target" -- . ':(exclude).changeset/*.md' ':(exclude)CONTRIBUTING.md' ':(exclude)RELEASE.md')
if ! git diff --quiet "${changes[@]}"; then
  if ! git diff --binary --full-index "${changes[@]}" | git apply --3way --index; then
    echo "Review the full diff and resolve conflicts before recording $target as the new base." >&2
    echo "See CONTRIBUTING.md for the remaining sync steps." >&2
    exit 1
  fi
fi
printf '%s\n' "$target" > .github/next-base
git add .github/next-base
echo "Review the staged diff, run deno task version --from-package and port the behavior."
