---
title: Platform-Specific Security
description: Detailed security implementation for each supported platform
---

# Platform-Specific Security

This document provides detailed information about how nsyte's credential storage works on each
supported platform.

## Overview

The native CLI stores saved bunker credentials in the system keychain when available. It can also
use an encrypted file. The file names and directories below are shared with the TypeScript CLI on
JSR. An existing `secrets.json` is a legacy plaintext file. The native CLI attempts to migrate it
and never writes new credentials there.

## macOS

### Native Keychain (Tier 1)

The native CLI uses the macOS Keychain API for the `nsyte` service under your user account. The
TypeScript CLI uses the `security` command. The keychain may prompt for access. If an existing
connection is missing from the index, run `nsyte bunker migrate` and check `nsyte bunker list`.

### Encrypted Storage (Tier 2)

**Location**: `~/Library/Application Support/nsyte/secrets.enc`\
**Encryption**: AES-256-GCM with PBKDF2 key derivation

**Key Derivation Input**:

- System hostname
- Operating system (darwin)
- CPU architecture (`aarch64` or `x86_64`)
- Username

### Legacy storage

**Location**: `~/Library/Application Support/nsyte/secrets.json`\
**Format**: Plaintext JSON for migration

---

## Windows

### Native Keychain (Tier 1)

The native CLI uses Windows Credential Manager for generic credentials named `nsyte:<account>`. It
can use `cmdkey /list` to discover existing entries. Run the CLI as the user who saved the
connection. The TypeScript CLI also uses PowerShell for retrieval.

### Encrypted Storage (Tier 2)

**Location**: `%APPDATA%\nsite\secrets.enc`\
**Encryption**: AES-256-GCM with PBKDF2 key derivation

**Key Derivation Input**:

- System hostname
- Operating system (windows)
- CPU architecture (`x86_64` or `aarch64`)
- Username (%USERNAME%)

### Legacy storage

**Location**: `%APPDATA%\nsite\secrets.json`\
**Format**: Plaintext JSON for migration

::: info Why `nsite` and not `nsyte` on Windows?

The Windows config directory is named `nsite` (and the Linux one is `~/.config/nsite/`) for
historical compatibility with the project's pre-rename storage layout. The macOS path uses `nsyte`.
The path resolvers live in `rust/bunker/storage.rs` and `src/lib/secrets/utils.ts`.

:::

---

## Linux

### Native Keychain (Tier 1)

**Implementation**: Secret Service API via `secret-tool` (libsecret)\
**Location**: D-Bus secret service (usually GNOME Keyring or KDE Wallet)\
**Encryption**: Service-specific encryption

::: info Requirements

- `secret-tool` command installed
- Secret service running (GNOME Keyring, KDE Wallet, etc.)
- D-Bus session

:::

**Installation**:

```bash
# Ubuntu/Debian
sudo apt install libsecret-tools

# Fedora/RHEL
sudo dnf install libsecret

# Arch Linux
sudo pacman -S libsecret
```

**Security Benefits**:

- Integration with desktop keyring services
- Protected by user session authentication
- Service-specific encryption (varies by implementation)

### Encrypted Storage (Tier 2)

**Location**: `~/.config/nsite/secrets.enc` (or `$XDG_CONFIG_HOME/nsite/secrets.enc`)\
**Encryption**: AES-256-GCM with PBKDF2 key derivation

**Key Derivation Input**:

- System hostname
- Operating system (linux)
- CPU architecture, such as `x86_64` or `aarch64`
- Username ($USER)

### Legacy storage

**Location**: `~/.config/nsite/secrets.json`\
**Format**: Plaintext JSON for migration

::: info Why `nsite` and not `nsyte` on Linux?

The Linux config directory is named `nsite` (and the Windows one is `%APPDATA%\nsite\`) for
historical compatibility with the project's pre-rename storage layout. The macOS path uses `nsyte`.
The path resolvers live in `rust/bunker/storage.rs` and `src/lib/secrets/utils.ts`.

:::

---

## Other Platforms

For unsupported platforms, nsyte automatically falls back to encrypted file storage using the same
AES-256-GCM encryption with platform-specific key derivation.

---

## Security Considerations

### Best Practices

1. **Use Native Keychain**: Always prefer native keychain when available
2. **Keep Systems Updated**: Ensure OS security updates are applied
3. **Protect System Access**: Use strong user account passwords/authentication
4. **Monitor Access**: Check for unexpected keychain access prompts
5. **Rotate Credentials**: Periodically rotate nbunksec strings

### Encrypted file storage

The encrypted file uses the host name, OS, CPU architecture and user name for compatibility with
existing credentials. If those values change, nsyte may be unable to read a saved connection. Keep
the directory private and prefer the OS keychain when available.

### Migration Security

The native CLI removes a legacy plaintext file after all entries have migrated successfully. It
retains the original on incomplete migration. If you see a warning, check the
[troubleshooting guide](./security-troubleshooting.md) before making any changes to the store.
