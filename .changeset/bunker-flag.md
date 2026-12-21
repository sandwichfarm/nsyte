---
"@nsyte/cli": minor
---

Add `--bunker <pubkey|npub|nip05>` to `deploy`, `put`, `create`, `snapshot`, `announce`, `delete`, and `undeploy` to sign with a bunker already stored by `nsyte bunker connect` or `import`, without a `bunkerPubkey` in `.nsite/config.json` or a secret on the command line (it also works with `deploy --no-config --non-interactive`). `nsyte bunker list` now prints each stored bunker's full npub to pass to `--bunker`.
