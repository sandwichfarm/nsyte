#!/usr/bin/env bash
# The rust branch owns only this subtree. Stable owns the homepage and /docs/.
set -euo pipefail

./scripts/build-docs.sh
cat website/static/site.css website/src/next.css > dist/next/site.css
node scripts/next.mjs site
node scripts/compress-site-files.mjs dist/next
echo "Next downloads and documentation are in dist/next/"
