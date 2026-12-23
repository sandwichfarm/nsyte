#!/usr/bin/env bash
# Publish only the validated Next tree. Never upload dist/ or purge the whole zone.
set -euo pipefail
if [[ "${DRY_RUN:-}" != 1 ]]; then
  [[ "${GITHUB_REPOSITORY:-}" == sandwichfarm/nsyte && "${GITHUB_EVENT_NAME:-}" == push &&
     "${GITHUB_REF:-}" == refs/heads/rust ]] || {
    echo 'Only the rust push workflow can deploy Next.' >&2
    exit 1
  }
  : "${BUNNY_ACCESS_KEY:?BUNNY_ACCESS_KEY is required}"
fi
test -s dist/rust/index.html
test -s dist/rust/docs/index.html
BUNNY_STORAGE_ENDPOINT=https://storage.bunnycdn.com BUNNY_STORAGE_ZONE=nsyte/rust \
  ./scripts/deploy-bunny-storage.sh dist/rust
if [[ "${DRY_RUN:-}" != 1 ]]; then
  curl --fail --silent --show-error --retry 3 --max-time 60 --request POST \
    --header "AccessKey: $BUNNY_ACCESS_KEY" \
    'https://api.bunny.net/purge?url=https%3A%2F%2Fnsyte.run%2Frust%2F%2A'
fi
