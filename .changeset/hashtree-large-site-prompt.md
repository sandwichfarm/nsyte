---
"@nsyte/cli": minor
---

When a flat site manifest exceeds 64 KiB or 2000 tags, `nsyte deploy` offers to switch to Hashtree. Non-interactive deploys warn by default. Use `--auto-hashtree` in CI to switch only oversized sites to Hashtree. Both `--hashtree` and `--encrypt` skip the size check.
