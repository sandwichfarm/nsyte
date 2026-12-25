---
"@nsyte/cli": minor
---

Add optional `--hashtree` (and `--encrypt` / `--no-compress`) deploy modes for NIP-5A Hashtree directory manifests (kinds `15138`, `35138`, `5138`) anchored via `["x", "<sha256>"]` and optional `["key", "<key-hex>"]`. `--encrypt` encrypts directory manifests with `chk-v1` (suite `01`) and compresses compressible leaf files (≥ 2 KiB, ≥ 1/8 savings) with `chk-deflate-v1` (suite `03`). `get`, `list`, `status`, `browse`, `serve`/`run`, `download`, `deploy`, `delete` and `undeploy` resolve both flat and Hashtree manifests (picking the newest per NIP-01), decrypt/inflate encrypted leaves, and remove Hashtree manifest blobs on deletion.
