---
title: create
description: Create an empty site manifest so files can be added with put
---

# create

Publish an empty site manifest for the root site or a named site, so single files can then be added
with [`put`](put.md). `create` refuses to run when a manifest already exists for that site, and
`put` refuses to run when none exists, so use `put` to update an existing site.

Even with `--dry-run`, `create` checks every destination relay for an existing manifest. If any
lookup fails or times out, creation stops. Check the reported relay and retry.

`create` does not need `.nsite/config.json`: pass the signing key with `--sec` or `--prompt-sec`, or
pick a stored bunker with `--bunker`. When a config exists, its `relays`, `servers`, `bunkerPubkey`,
and `gatewayHostnames` are used as defaults.

The manifest records the `--servers` you pass as `server` tags, which `put` uploads to later.
Without `--servers`, the key must already have a Blossom server list (kind 10063); `put` then
uploads there. The manifest is published to the `--relays` you pass (also recorded as `relay` tags),
or else to nsyte's default relays, plus the key's outbox relays.

## Usage

```bash
nsyte create [options]
```

## Options

- `--sec <secret>` — Secret for signing (auto-detects format: nsec, nbunksec, bunker:// URL, or
  64-char hex)
- `--prompt-sec` — Prompt for the signing secret at runtime instead of `--sec` (keeps it out of
  shell history)
- `--bunker <pubkey>` — Sign with a stored bunker (hex pubkey, npub, or NIP-05; see
  `nsyte bunker list`) instead of the bunker in `.nsite/config.json`. Cannot be combined with
  `--sec` or `--prompt-sec`
- `-d, --name <name>` — The site identifier for a named site (kind 35128): 1–13 characters of `a-z`,
  `0-9`, and `-`, not ending in `-`. If not provided, creates the root site (kind 15128)
- `-r, --relays <relays>` — Relays to publish the manifest to and record in it (comma separated)
- `-s, --servers <servers>` — Blossom servers to record in the manifest for later uploads (comma
  separated). Defaults to your Blossom server list
- `--title <title>` — Site title to record in the manifest
- `--description <description>` — Site description to record in the manifest
- `--dry-run` — Preview the manifest without publishing (default: false)
- `--dry-run-output <dir>` — Directory to write dry-run event JSON files
- `--dry-run-show-kinds <kinds>` — Also print events of these kinds to stdout (comma-separated kind
  numbers)

## Output

On success `create` prints the manifest event id, the servers it recorded, the relays that accepted
it, and the gateway URL of the new (still empty) site, e.g. `https://<npub>.nsite.lol/` or
`https://<base36-pubkey><name>.nsite.lol/` for a named site.

## Examples

Create a named site with no project config and add one page to it:

```bash
nsyte create -d notes --sec "$NOSTR_SECRET" -s https://blossom.example.com
nsyte put ./report.html /index.html -d notes --sec "$NOSTR_SECRET"
```

Preview the manifest that would be published:

```bash
nsyte create -d notes --sec "$NOSTR_SECRET" --dry-run --dry-run-show-kinds 35128
```

## See Also

- [`nsyte put`](put.md) — Upload one file into an existing site manifest
- [`nsyte deploy`](deploy.md) — Deploy an entire directory (replaces the whole manifest)

Inherits global options. See [global options](_global-options.md).
