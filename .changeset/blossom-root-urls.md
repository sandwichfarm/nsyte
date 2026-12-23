---
"@nsyte/cli": patch
---

Use the Blossom server root consistently for uploads, downloads, checks, and deletions. A trailing slash in the server URL can no longer cause a blob deletion to report a missing file while leaving it online.
