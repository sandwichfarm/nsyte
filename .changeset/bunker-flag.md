---
"@nsyte/cli": minor
---

Add `--bunker <pubkey|npub|nip05>` to `deploy`, `put`, `snapshot`, `announce`, `delete`, and `undeploy` to sign with a bunker already stored by `nsyte bunker connect` or `import`, without a `bunkerPubkey` in `.nsite/config.json` or a secret on the command line (it also works with `deploy --no-config --non-interactive`).
