---
"@nsyte/cli": minor
---

`nsyte delete` can now remove specific files from a site, for example `nsyte delete /old.html -d notes`, by publishing an updated manifest without them instead of deleting the whole site. `delete` also no longer needs `.nsite/config.json`: it runs with `--sec` and flags alone, and `--include-blobs` falls back to the manifest's servers.
