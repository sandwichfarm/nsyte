---
title: Security Guide
description: Comprehensive security guide for nsyte credential storage and deployment
---

# Security Guide

This guide covers nsyte's secure credential storage system and deployment security best practices.

## Credential Storage Security

The native CLI stores saved connections separately from the project. The project config contains a
public `bunkerPubkey` reference. Keep private keys, `nbunksec` strings and full bunker URLs out of
`.nsite/config.json`.

### Storage Tiers

- **System keychain.** The native CLI uses macOS Keychain, Windows Credential Manager or Linux
  Secret Service when available. It keeps an index in `secrets.enc` for listing connections.
- **Encrypted file.** On machines without a supported keychain, nsyte can store connections in
  `secrets.enc`. The file uses AES-256-GCM and a key derived from system attributes. Use
  `nsyte bunker connect --force-encrypted-storage` to choose it explicitly.
- **Legacy files.** The native CLI imports existing `secrets.json` files. It reports an error if it
  cannot save a credential securely. The TypeScript CLI on JSR can fall back to plaintext storage
  with a warning if encrypted storage cannot initialize.

### Storage Locations

**Secure Storage**: Platform-specific keychain or encrypted files

**Config Directories**:

- Linux: `~/.config/nsite` (or `$XDG_CONFIG_HOME/nsite`)
- macOS: `~/Library/Application Support/nsyte`
- Windows: `%APPDATA%\nsite`

::: info Linux/Windows directory name

The Linux and Windows config directories are named `nsite`, not `nsyte`, for historical
compatibility with the pre-rename storage layout. macOS uses `nsyte`. See
[Platform-Specific Security](./security-platforms.md) for details.

:::

### Automatic Migration

When the native CLI opens the credential store, it checks for a legacy `secrets.json` file. It
removes the old file only after all entries have migrated successfully. If the file contains invalid
data or a credential conflicts with one already stored, the native CLI preserves the file. See
[migration troubleshooting](./security-troubleshooting.md#_5-migration-issues).

## Key Management

### Bunker Security

Your bunker key is your primary authentication method. Keep it secure:

**Storage**

- Automatically stored using most secure available backend
- Never commit keys to version control
- Use environment variables or secure secret management for CI/CD
- Use different keys for different environments

**Example secure usage:**

```bash
# Connect interactively
nsyte bunker connect

# Generate CI/CD credentials
nsyte ci
# This creates a dedicated nbunksec for CI/CD use

# Use in CI/CD with secrets
nsyte deploy ./dist --non-interactive --sec "$NBUNK_SECRET"
```

### Key Rotation

- Rotate keys regularly (every 90 days recommended)
- Use `nsyte ci` to generate new tokens for CI/CD
- Keep old keys temporarily for rollback purposes
- Update all deployment environments when rotating

## Relay Security

### Relay Selection

Choose relays carefully:

- Use reputable, well-maintained relays
- Prefer relays with good uptime records
- Consider geographic distribution
- Use multiple relays for redundancy

### Configuration

```bash
# Use multiple trusted relays
nsyte deploy ./dist \
  --relays "wss://relay.damus.io,wss://nos.lol"
```

## Deployment Security

### CI/CD Best Practices

1. **Secrets Management**
   - Use platform-provided secrets (GitHub Secrets, etc.)
   - Never log secrets in CI output
   - Rotate secrets regularly
   - Limit secret access to necessary workflows

2. **Deploy step**

After installing nsyte and building the site, limit the secret to the deploy step. The
[CI/CD guide](./ci-cd.md) includes a complete GitHub Actions example.

```yaml
- name: Deploy
  env:
    NBUNK_SECRET: ${{ secrets.NBUNK_SECRET }}
  run: nsyte deploy ./dist --non-interactive --sec "$NBUNK_SECRET"
```

The `--sec` flag accepts an `nbunksec`, an `nsec`, a `bunker://` URL, or a 64-character hex secret.
For CI/CD use generate a dedicated `nbunksec` with `nsyte ci` and store it in your platform's secret
manager as `NBUNK_SECRET`.

### Content Security

**File Validation**

- Review files before upload
- Avoid uploading sensitive configuration files
- Use `.nsyte-ignore` to exclude unnecessary files
- Validate file sizes and types

**Access Control**

- Use private relays for sensitive content
- Configure appropriate server permissions
- Monitor deployment logs
- Regular security audits

## Best Practices

### General Security

1. **Keep Updated**
   - Update nsyte regularly
   - Monitor security advisories
   - Update dependencies

2. **Monitor Deployments**
   - Check deployment logs
   - Verify uploads completed successfully
   - Monitor relay connectivity

3. **Backup Strategy**
   - Keep backups of your sites
   - Test restore procedures
   - Document recovery processes

### Environment Isolation

- Use separate keys for development/staging/production
- Configure different relay sets per environment
- Test deployments in staging first
- Implement approval processes for production

## Troubleshooting Security Issues

### Authentication Problems

- Verify bunker key format and validity
- Check bunker connection
- Ensure proper permissions
- Review configuration settings

### Deployment Failures

- Check relay connectivity
- Verify authentication credentials
- Review file permissions
- Monitor for rate limiting

## Testing Security Features

### Test Storage Backend

The fastest way to confirm storage is working is to list stored bunkers — if the backend is healthy,
this returns without error:

```bash
nsyte bunker list
```

From a source checkout, use the Rust tests to exercise the credential backends with fixtures.

```bash
cargo test --locked --lib bunker::
```

The optional Deno diagnostic exercises the TypeScript implementation. It writes, reads and removes a
test credential, so run it in a disposable test account.

```bash
deno run --allow-read --allow-write --allow-env --allow-run --allow-sys tests/test-secrets.ts
```

### Verify Bunker Storage

Run `nsyte bunker list` in a new terminal under the same OS user account. Check that the expected
public key is present. Avoid using `nsyte bunker export` as a diagnostic because it outputs the full
credential.

## Getting Help

- [Platform-Specific Details](./security-platforms.md) for implementation specifics
- [Security Troubleshooting](./security-troubleshooting.md) for common issues
- [GitHub Issues](https://github.com/sandwichfarm/nsyte/issues) for bug reports
- [Deployment Guide](./deployment.md) for deployment help
- [CI/CD Guide](./ci-cd.md) for automation setup
