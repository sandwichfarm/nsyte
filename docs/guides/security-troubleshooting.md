---
title: Security Troubleshooting
description: Troubleshooting guide for credential storage issues
---

# Security Troubleshooting

This guide helps resolve common issues with nsyte's credential storage system.

## Quick Diagnostics

### Check Storage Backend

Check the installed command and list stored bunker public keys under the same OS account that
created the connection.

```bash
nsyte --version
nsyte bunker list
```

Both the native CLI and the JSR package install a command named `nsyte`. Use `which -a nsyte` on
macOS and Linux or `where.exe nsyte` on Windows if troubleshooting after an upgrade.

### Check Configuration

Run `nsyte validate` from your site project. If the expected connection is listed but the project
uses a different public key, select the saved connection with `nsyte bunker use`. Check the
[storage locations](#storage-locations) for your OS before changing any files.

## Common Issues

### 1. "Keychain Not Found" on macOS

Unlock your login keychain and retry from an interactive terminal. If macOS prompts for access,
check the requesting program before allowing it.

If you have a saved connection but it is missing from the list, rebuild the index with
`nsyte bunker migrate`. For a known public key, use `nsyte bunker migrate <pubkey>`. You can also
choose encrypted file storage for a new connection with
`nsyte bunker connect --force-encrypted-storage`.

### 2. "secret-tool: command not found" on Linux

::: danger Symptoms

- Error about missing secret-tool
- Falls back to encrypted storage
- No native keychain integration

:::

**Solutions**:

```bash
# Install libsecret-tools
# Ubuntu/Debian:
sudo apt update && sudo apt install libsecret-tools

# Fedora/RHEL:
sudo dnf install libsecret

# Arch Linux:
sudo pacman -S libsecret

# Verify installation:
which secret-tool
```

The native CLI needs a D-Bus session and a running keyring for Secret Service. If your environment
has neither, nsyte can save the connection in an encrypted file.

### 3. Credential Manager access denied on Windows

Run `nsyte bunker list` under the account that saved the credentials. Open Credential Manager with
`control keymgr.dll` and check for entries named `nsyte:<account>`. Leave existing entries in place
until you have verified that the expected connection works.

### 4. Encrypted Storage Initialization Failed

Check available disk space and that your account owns and can write the
[credential directory](#storage-locations). If the machine name, architecture, OS or user name
changed, the existing `secrets.enc` may no longer be readable. Restore access from the original
environment or reconnect with your signer.

The native CLI reports errors when it cannot store credentials. The TypeScript CLI can fall back to
plain JSON with a warning. Resolve the storage problem before saving a connection.

### 5. Migration Issues

The native CLI checks for a legacy `secrets.json` when it opens credential storage. It keeps the
file if any entry is malformed, conflicts with a newer connection, or fails to migrate. Use
`nsyte bunker list` to check the available connections. Keep the legacy file private and intact
until you have confirmed the migration. Never paste its contents into an issue or log.

### 6. CI/CD Authentication Issues

Generate a dedicated credential with `nsyte ci` in a private local terminal. Check that your
pipeline supplies the secret to the deploy step, with no extra spaces or newlines. Verify its
presence without printing it.

```bash
test -n "$NBUNK_SECRET" || { echo "Missing deployment credential" >&2; exit 1; }
nsyte validate
nsyte scan ./dist --quiet
```

These checks confirm the variable is set and validate the project files. Signing also requires an
available bunker. See the [CI/CD guide](./ci-cd.md) for a deployment example.

### 7. Permission Denied Errors

Check that the credential store belongs to your user, the keychain is unlocked and the current
session can reach it. Compare the user account and home directory used when the connection was saved
with the ones used by your current terminal or service.

## Advanced Debugging

### Enable Debug Logging

```bash
LOG_LEVEL=debug nsyte bunker list
```

Inspect the output locally. Redact credentials, full bunker URLs and any other sensitive values
before sharing a report.

### Manual Backend Testing

From a source checkout, use `cargo test --locked --lib bunker::` for the native storage tests. The
[security guide](./security.md#test-storage-backend) also covers the optional Deno diagnostic for
the TypeScript CLI.

### Storage Locations

| Platform | Directory                                     |
| -------- | --------------------------------------------- |
| macOS    | `~/Library/Application Support/nsyte`         |
| Linux    | `$XDG_CONFIG_HOME/nsite` or `~/.config/nsite` |
| Windows  | `%APPDATA%\nsite`                             |

The file `secrets.enc` can contain an index of keychain accounts or encrypted credentials. See
[Platform-Specific Security](./security-platforms.md) for details.

## Security Best Practices

### Regular Maintenance

1. **Audit Stored Credentials**:
   ```bash
   nsyte bunker list
   ```

2. **Rotate nbunksec Strings**:
   ```bash
   # Generate new connection
   nsyte bunker connect bunker://...

   # Remove old connection
   nsyte bunker remove <old-pubkey>
   ```

3. **Monitor Access Logs**:
   - Check system logs for keychain access
   - Review authentication attempts
   - Monitor for unexpected prompts

### Security Hardening

1. **Use Strong User Authentication**:
   - Enable 2FA on user accounts
   - Use strong passwords
   - Enable biometric authentication

2. **Keep Systems Updated**:
   - Apply OS security updates
   - Update nsyte regularly
   - Update keychain/credential manager software

3. **Backup Strategy**:
   - Export critical nbunksec strings securely
   - Document bunker configurations
   - Test restore procedures

## Getting Help

::: info Need More Help?

If you're still experiencing issues:

1. **Check GitHub Issues**: [nsyte Issues](https://github.com/sandwichfarm/nsyte/issues)
2. **Create Bug Report**: Include redacted logs and system information
3. **Security Issues**: Report privately to security@sandwichfarm.com

:::

### Information to Include

When reporting issues, include:

- Operating system and version
- nsyte version (`nsyte --version`)
- Storage backend being used (from test output)
- Redacted error messages and logs
- Steps to reproduce
- Whether issue affects existing installations or new setups
