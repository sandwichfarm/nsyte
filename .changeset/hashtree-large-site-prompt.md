---
"@nsyte/cli": minor
---

Detect when a deploy's site manifest is above common relay limits (64 KiB event size or 2000 tags) and offer to deploy with `--hashtree` instead. Non-interactive deploys print a warning; `--auto-hashtree` switches to Hashtree without prompting when needed (for CI); an explicit `--hashtree` skips the check.
