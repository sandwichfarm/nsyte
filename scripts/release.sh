#!/bin/bash

# Script to trigger a release using GitHub CLI
# Usage: ./scripts/release.sh [version] [--draft]

set -e

# Check if gh CLI is installed
if ! command -v gh &> /dev/null; then
    echo "❌ GitHub CLI (gh) is not installed."
    echo "   Install it with: brew install gh"
    echo "   Then authenticate: gh auth login"
    exit 1
fi

# Check authentication
if ! gh auth status &> /dev/null; then
    echo "❌ Not authenticated with GitHub CLI."
    echo "   Run: gh auth login"
    exit 1
fi

# Get version from argument or prompt
VERSION=""
DRAFT="false"
for arg in "$@"; do
    if [[ "$arg" == "--draft" ]]; then
        DRAFT="true"
    elif [[ -n "$VERSION" || "$arg" == -* ]]; then
        echo "Usage: ./scripts/release.sh [version] [--draft]" >&2
        exit 1
    else
        VERSION=$arg
    fi
done
if [ -z "$VERSION" ]; then
    read -r -p "Enter version number (e.g., 1.0.0): " VERSION
fi
VERSION=${VERSION#v}

echo "🚀 Triggering release workflow for v${VERSION}"
echo "   Draft: ${DRAFT}"
echo ""

# Trigger the workflow
gh workflow run release.yml \
    -f version="${VERSION}" \
    -f draft="${DRAFT}"

echo "✅ Workflow triggered!"
echo ""
echo "📊 Monitor progress at:"
echo "   $(gh repo view --json url -q .url)/actions"
echo ""
echo "Or check status with:"
echo "   gh run list --workflow=release.yml"
