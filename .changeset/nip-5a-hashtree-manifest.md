---
"@nsyte/cli": minor
---

Add optional `--hashtree` deploy mode that encodes the site directory into canonical unencrypted Hashtree manifests (`t = 2` directories and `t = 3` fanout nodes), uploads them to Blossom, and anchors the root hash in `["x", "<sha256>", "hashtree"]` on NIP-5A site manifests and snapshots. `get`, `list`, `status`, `browse`, `serve`/`run`, `download`, `deploy`, `delete` and `undeploy` resolve Hashtree-only manifests by fetching and hash-verifying the directory tree, and blob deletion also removes the Hashtree manifest blobs.
