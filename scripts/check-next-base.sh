#!/usr/bin/env bash
# Squash merges lose ancestry. Pin the main snapshot whose reference CLI we test.
set -euo pipefail

base=$(cat .github/next-base)
[[ "$base" =~ ^[0-9a-f]{40}$ ]]
git merge-base --is-ancestor "$base" origin/main
git diff --exit-code "$base" -- src deno.lock
git show "$base:deno.json" | jq -e --slurpfile next deno.json '.imports == $next[0].imports' >/dev/null || {
  echo "Reference imports differ from main at $base. See CONTRIBUTING.md." >&2
  exit 1
}
main_version=$(git show "$base:deno.json" | jq -er .version)
[[ "$main_version" == "$(jq -er .version deno.json)" ]] || {
  echo "Version mismatch with main at $base. See CONTRIBUTING.md." >&2
  exit 1
}
echo "Following main at $base (v$main_version)"
