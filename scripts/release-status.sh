#!/usr/bin/env bash
set -euo pipefail

# New workflows on a non-default branch may not appear in the workflow picker.
gh run list --repo sandwichfarm/nsyte --branch rust --event push --limit 25 \
  --json workflowName,status,conclusion,url \
  --jq '.[] | select(.workflowName == "Next") | [.status, .conclusion, .url] | @tsv'
