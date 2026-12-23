---
"@nsyte/cli": patch
---

Commands that look up a pubkey (such as `ls`, `status` and `sites`) now fail with a clear error when no `--pubkey`, `--sec` or configured bunker is given and no terminal is attached, instead of waiting on an interactive key picker.
