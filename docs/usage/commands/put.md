---
title: put
description: Upload one file and update an existing site manifest
---

# put

Upload a single local file to the configured Blossom servers and update the site's manifest event so
the new blob is referenced at the given remote path. The command requires an existing manifest —
`put` is for incremental edits to a site that has already been published with [`deploy`](deploy.md)
or created empty with [`create`](create.md). If the remote path looks like a directory (ends in `/`
or has no extension), the local file's basename is appended automatically.

`put` does not need `.nsite/config.json`: pass the signing key with `--sec` or `--prompt-sec`. The
file is uploaded to `--servers`, or else the servers listed in the manifest, or else the key's
Blossom server list. The updated manifest is published to the relays it was found on, the manifest's
relays, and the key's outbox relays. On success `put` prints the file's gateway URL.

## Usage

```bash
nsyte put <local-file> <remote-path> [options]
```

## Arguments

- `<local-file>` — Path to the local file to upload
- `<remote-path>` — Path inside the site manifest where the file should be recorded (e.g.
  `/about.html`, `assets/`). When the path looks like a directory, the local file's basename is used
  as the final segment.

## Options

- `--sec <secret>` — Secret for signing (auto-detects format: nsec, nbunksec, bunker:// URL, or
  64-char hex)
- `--prompt-sec` — Prompt for the signing secret at runtime instead of `--sec` (keeps it out of
  shell history)
- `--bunker <pubkey>` — Sign with a stored bunker (hex pubkey, npub, or NIP-05; see
  `nsyte bunker list`) instead of the bunker in `.nsite/config.json`. Cannot be combined with
  `--sec` or `--prompt-sec`
- `-n, -d, --name <name>` — The site identifier for named sites (kind 35128). If not provided,
  updates the root site (kind 15128). `-d` matches `create`, `get`, `ls` and `delete`
- `-r, --relays <relays>` — Relays used to find the site manifest (comma separated). The updated
  manifest is published to these, the manifest's relays, and your outbox relays
- `-s, --servers <servers>` — Blossom servers to upload to (comma separated). Defaults to the
  manifest's servers, then your Blossom server list
- `--dry-run` — Preview the upload and manifest update without uploading or publishing (default:
  false)
- `--dry-run-output <dir>` — Directory to write dry-run event JSON files
- `--dry-run-show-kinds <kinds>` — Also print events of these kinds to stdout (comma-separated kind
  numbers)

## Examples

Replace a single file in the root site:

```bash
nsyte put ./dist/index.html /index.html
```

Upload a new asset into a directory path (basename is appended):

```bash
nsyte put ./logo.svg assets/
```

Update a file in a named site:

```bash
nsyte put ./dist/about.html /about.html -n docs
```

Add a file to a named site without a project config:

```bash
nsyte put ./report.html /report.html -n notes --sec "$NOSTR_SECRET"
```

Preview the manifest update without uploading the file:

```bash
nsyte put ./dist/index.html /index.html --dry-run --dry-run-show-kinds 15128
```

## See Also

- [`nsyte create`](create.md) — Create an empty site manifest for `put`
- [`nsyte deploy`](deploy.md) — Deploy an entire directory at once
- [`nsyte get`](get.md) — Download a single file from a site manifest

Inherits global options. See [global options](_global-options.md).
