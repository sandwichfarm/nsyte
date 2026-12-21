---
title: delete
description: Delete a site, or remove specific paths from it, and optionally its blobs from blossom servers
---

# `nsyte delete`

Delete a whole site, or remove specific paths from an existing site, and
optionally delete blobs from blossom servers. Without paths, this command
creates a NIP-09 delete event for the site manifest. With paths, it publishes
an updated manifest without those files and leaves the rest of the site in
place.

`delete` does not need `.nsite/config.json`: sign with `--sec` or
`--prompt-sec`, and pass `-y` when no terminal is attached. Relays come from
`--relays`, the config, or nsyte's defaults, plus the key's outbox relays and
the relays listed in the manifest. When a config exists, its relays, servers and
`bunkerPubkey` are used as defaults.

> **Note**: The `purge` and `prg` aliases still work but are deprecated.
> Please use `delete` instead.

## Usage

```bash
nsyte delete [options]              # delete the whole site
nsyte delete [options] <paths...>   # remove only these paths from the site
```

## Arguments

- `[paths...]` — Optional. One or more site paths to remove from the root site
  (or the named site given with `-d`). Paths are normalized: a leading `/` is
  added and repeated slashes collapse, so `old.html` and `/old.html` are the
  same. A path ending in `/` (for example `drafts/`) removes every file under
  that directory; `/` on its own is refused. With no paths, the whole site is
  deleted as before.

## Options

- `-r, --relays <relays>` — Nostr relays to publish delete events to
  (comma-separated)
- `-s, --servers <servers>` — Blossom servers to delete blobs from
  (comma-separated)
- `--include-blobs` — Also delete blobs from blossom servers (default: false)
- `--sec <secret>` — Secret for signing (auto-detects: nsec, nbunksec,
  bunker://, hex)
- `--prompt-sec` — Prompt for the signing secret at runtime instead of
  `--sec` (keeps it out of shell history)
- `--bunker <pubkey>` — Sign with a stored bunker (hex pubkey, npub, or
  NIP-05; see `nsyte bunker list`) instead of the bunker in
  `.nsite/config.json`. Cannot be combined with `--sec` or `--prompt-sec`
- `-d, --name <name>` — Site identifier for named sites. If not provided,
  deletes root site
- `--dry-run` — Preview delete events without publishing or deleting blobs
  (default: false)
- `--dry-run-output <dir>` — Directory to write dry-run event JSON files
- `--dry-run-show-kinds <kinds>` — Also print events of these kinds to stdout
  (comma-separated kind numbers)
- `-y, --yes` — Skip confirmation prompts (default: false)

## Examples

Delete root site with confirmation:

```bash
nsyte delete
```

Delete a named site:

```bash
nsyte delete -d blog
```

Delete site and its blobs from blossom servers:

```bash
nsyte delete --include-blobs
```

Delete without confirmation (for CI/CD):

```bash
nsyte delete -y
```

Preview delete events and blob counts without changing anything:

```bash
nsyte delete --include-blobs --dry-run --dry-run-show-kinds 5
```

Remove one file from a named site without a project config:

```bash
nsyte delete /old.html -d notes --sec "$NOSTR_SECRET" -y
```

Delete with custom relays and servers:

```bash
nsyte delete -r wss://relay1.com,wss://relay2.com -s https://server1.com
```

Delete named site including blobs:

```bash
nsyte delete -d blog --include-blobs -y
```

Remove one file from the root site:

```bash
nsyte delete /old.html
```

Remove two files from a named site, and their blobs if nothing else uses them:

```bash
nsyte delete /old.html assets/x.png -d notes --include-blobs
```

Remove a whole directory, previewing the updated manifest first:

```bash
nsyte delete drafts/ --dry-run --dry-run-show-kinds 15128
```

## How it Works

1. **Identifies site**: Determines which site to delete (root or named)
2. **Fetches manifest**: Retrieves current site manifest from relays
3. **Confirmation**: Shows preview of files to be deleted (first 5 + count)
4. **Creates delete event**: Publishes NIP-09 Kind 5 delete event for the site
   manifest
5. **Deletes blobs** (if `--include-blobs`): Attempts to delete blobs from
   blossom servers using BUD-04 auth

### Removing specific paths

When paths are given:

1. **Fetches manifest**: Retrieves the current root or named site manifest
2. **Matches paths**: Every requested path must be in the manifest. If any is
   missing, the command lists them and publishes nothing
3. **Confirmation**: Lists every path that will be removed. If they are the
   last files, it warns that the site will have no files
4. **Publishes updated manifest**: Signs a replacement manifest with the same
   kind, content and other tags, minus the removed `path` tags. No NIP-09
   delete event is published
5. **Deletes blobs** (if `--include-blobs`): Deletes only blobs of removed
   paths that no remaining path still references. Servers come from
   `--servers`, then the project config, then the manifest's `server` tags

`--dry-run` writes the updated manifest template instead of publishing it.

## Blob Deletion

When using `--include-blobs`, nsyte attempts to delete the actual blob files
from blossom servers. In every mode the servers come from `--servers`, then the
project config, then the manifest's `server` tags; if none are found, blobs are
left in place and nsyte says so.

- **Batch deletion**: Signs batch delete auth tokens (up to 20 hashes per token)
- **Best effort**: Some servers may not support deletion or may reject the
  request

Note: Delete events only remove references from relays. Use `--include-blobs` to
also remove the actual files from storage servers.

## NIP-09 Delete Events

The delete command creates
[NIP-09](https://github.com/nostr-protocol/nips/blob/master/09.md) delete
events:

- Each delete event references the original nsite event
- Relays may or may not honor delete requests
- Some relays might keep deleted events for historical purposes
- Deletion is not guaranteed and may take time to propagate

## Authentication

The delete command requires authentication to:

- Sign delete events
- Authenticate blob deletion requests

Authentication options (in order of precedence):

1. `--sec` (or `--prompt-sec`) command line option
2. Bunker configured in the project (`bunkerPubkey`), when a config exists

The site owner is always the signing key: `delete` only removes sites and paths
that key published.

## Safety Features

### Confirmation Prompts

By default, the command shows:

- List of files to be deleted (first 5 + count)
- Confirmation prompt before proceeding

### Preview

The command shows what would be deleted before actually doing it:

```
This will delete root site (15 files):
  - /index.html
  - /about.html
  - /assets/style.css
  ...and 12 more files

Are you sure you want to delete the root site? This cannot be undone. (y/N)
```

## Error Handling

### Relay Errors

- If some relays fail, the command continues with available relays
- Shows warnings for failed relay operations
- At least one successful relay publish is required

### Blossom Server Errors

- Continues if some servers fail blob deletion
- Shows warnings for failed deletions
- Non-fatal (delete events are still published)

### Network Issues

- Shows progress and error details
- Graceful handling of timeouts

## Limitations

### Not Truly Permanent

- Relays may not honor delete requests
- Data might be cached or archived elsewhere
- Consider this "request for deletion" rather than guaranteed deletion

### No Undo

- Once delete events are published, they cannot be undone
- You would need to re-deploy files to restore them
- Always double-check before confirming

### Server Dependencies

- Depends on relay and blossom server cooperation
- Some servers might not implement deletion
- Results may vary across different servers

## Best Practices

### Backup Before Deleting

Keep local copies of important files:

```bash
# Download files before deleting
nsyte download ./backup

# Then delete
nsyte delete
```

## Related Commands

- [`nsyte deploy`](deploy.md) - Deploy files to create nsites
- [`nsyte undeploy`](undeploy.md) - Completely remove a deployed site
- [`nsyte ls`](ls.md) - List published files before deleting
- [`nsyte download`](download.md) - Download files for backup
- [`nsyte debug`](debug.md) - Debug connectivity issues

Inherits global options. See [global options](_global-options.md).
