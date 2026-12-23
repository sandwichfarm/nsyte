---
title: bunker
description: Manage nostr bunker connections and nbunks
---

# bunker

Manage nostr bunker connections and nbunks (NIP-46 remote signing).

## Usage

```bash
nsyte bunker <subcommand> [options]
```

## Subcommands

- `connect [url]` — Connect to a bunker URL and store as nbunksec
- `list` — List all stored bunkers in the system
- `import [nbunksec]` — Import a bunker from an nbunksec string
- `export [pubkey]` — Export a bunker as an nbunksec string
- `use [pubkey]` — Configure current project to use a bunker
- `remove [pubkey]` — Remove a bunker from storage
- `migrate [...pubkeys]` — Rebuild the index for stored bunkers

`export`, `use`, `remove` and `migrate` accept a hex pubkey, npub, nprofile or NIP-05 identifier
(e.g. `alice@example.com`), matching either the user pubkey or the remote signer pubkey. `remove`
also tells the bunker the session is ending (best effort, 2s timeout).

Run `nsyte bunker --help` to display the subcommands.

## Examples

Connect to a bunker interactively:

```bash
nsyte bunker connect
```

Connect to a bunker with a URL:

```bash
nsyte bunker connect 'bunker://pubkey?relay=wss://relay.example&secret=xxx'
```

Connect without storing (ephemeral):

```bash
nsyte bunker connect --no-persist
```

Connect with forced encrypted storage:

```bash
nsyte bunker connect --force-encrypted-storage
```

List all bunkers:

```bash
nsyte bunker list
```

Import a bunker from an nbunksec string:

```bash
nsyte bunker import <nbunksec>
```

Export a bunker as an nbunksec string:

```bash
nsyte bunker export <pubkey>
```

Use a bunker for the current project:

```bash
nsyte bunker use <pubkey>
```

Remove a bunker from storage:

```bash
nsyte bunker remove <pubkey>
```

Rebuild the bunker index for the current project:

```bash
nsyte bunker migrate
```

Migrate specific bunkers:

```bash
nsyte bunker migrate <pubkey1> <pubkey2>
```

## Bunker Migration

Use `nsyte bunker migrate` if a stored bunker is missing from `nsyte bunker list`. The native CLI
reads `bunkerPubkey` from the current project configuration and checks the credential store for that
account. To include other accounts, pass their public keys explicitly. You may need to approve
access to the keychain.

The command adds the credentials it finds to the index and reports how many accounts it indexed. It
writes a migration marker after a successful import.

## Connect Options

The top-level `nsyte bunker` command takes no per-command options of its own (only globals). The
options below apply to the `connect` subcommand (`nsyte bunker connect`):

- `--pubkey <pubkey>` — Bunker public key (alternative to full URL)
- `--relay <relay>` — Relay URL(s), comma separated (alternative to full URL). `wss://` is added
  when the protocol is omitted, as for all relay inputs
- `--secret <secret>` — Connection secret (alternative to full URL)
- `--persist` — Store nbunksec for future use (default: `true`)
- `--no-persist` — Keep the connection temporary without saving its nbunksec
- `--force-encrypted-storage` — Force encrypted file storage instead of OS keychain (default:
  `false`)

### Connection Methods

**Interactive QR Scan**: Displays QR code for scanning with bunker app

**Manual URL**: Paste bunker URL from your bunker provider

**Component-based**: Provide `--pubkey`, `--relay`, and optionally `--secret` separately

## See Also

- [`nsyte ci`](ci.md) - Create ephemeral bunker credentials for CI/CD
- [Security Guide](../../guides/security.md) - Bunker security best practices

Inherits global options. See [global options](_global-options.md).
