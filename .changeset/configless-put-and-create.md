---
"@nsyte/cli": minor
---

Add `nsyte create` to publish an empty root or named site, and let `put` run without `.nsite/config.json` (sign with `--sec` or `--prompt-sec`, with new `--relays` and `--servers` options); both now print the public gateway URL. `put` also accepts `-d` for the site name, like `create`, `get`, `ls` and `delete`. A new `nsyte-files` agent skill covers managing single files on an nsite this way.
