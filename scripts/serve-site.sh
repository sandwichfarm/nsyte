#!/usr/bin/env bash
# Preview both channel links without writing anything to the production site.
set -euo pipefail
./scripts/build-site.sh
preview=$(mktemp -d)
trap 'rm -rf -- "$preview"' EXIT
cp -R dist/rust "$preview/"
cp website/static/site.css "$preview/"
sed -e 's|https://nsyte.run/rust/|/rust/|g' -e 's|href="/docs/|href="https://nsyte.run/docs/|g' \
  website/src/index.html > "$preview/index.html"

echo "Preview the channel switcher at http://127.0.0.1:8000/ and Next at /rust/."
echo "Stable documentation opens on nsyte.run. Use deno task docs:dev for live Next docs edits."
python3 -m http.server 8000 --bind 127.0.0.1 --directory "$preview"
