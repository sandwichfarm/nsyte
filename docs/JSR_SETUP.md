# JSR Publishing Setup

The JSR package `@nsyte/cli` runs the TypeScript command in `src/cli.ts` with Deno 2.x. GitHub
Releases distributes the native Rust CLI. Both follow the
[changesets release process](../RELEASE.md).

## Prerequisites

1. **JSR Account**: Create an account at [jsr.io](https://jsr.io)
2. **Package Scope**: Create a scope for your package (e.g., `@nsyte`)
3. **GitHub Repository**: Your package must be in a GitHub repository

## Setup Instructions

### 1. Link GitHub Repository to JSR

1. Go to your package page on JSR: `https://jsr.io/@nsyte/cli`
2. Click on "Settings" tab
3. Under "GitHub Repository", link your GitHub repository:
   - Username/Organization: `your-github-username`
   - Repository: `nsyte`
4. Click "Save"

This enables OIDC (OpenID Connect) authentication, allowing GitHub Actions to publish without
requiring a separate token.

### 2. Verify GitHub Actions Permissions

The release workflow already includes the necessary permissions:

```yaml
permissions:
  contents: read
  id-token: write # Required for OIDC authentication with JSR
```

The `id-token: write` permission is crucial - it allows GitHub Actions to authenticate with JSR
using OIDC.

### 3. Package Configuration

The root `deno.json` declares the package name `@nsyte/cli` and exports `./src/cli.ts`. The Version
Packages PR synchronizes the release version across the JSR manifest, the private changesets package
and Cargo. Run `deno task version --check` to verify them together.

## How It Works

1. After a Version Packages PR merges, `changesets.yml` invokes `release.yml` with the version in
   `deno.json`.
2. `build-binaries.yml` builds and checks the native binaries.
3. The JSR job checks for an existing version. For a new version, it runs a dry run and uses GitHub
   Actions OIDC to publish the TypeScript package unless the workflow is in dry-run mode.
4. The GitHub release job publishes the native binaries and dispatches package updates.

To install the JSR package, use

```bash
deno install -A -f -g -n nsyte jsr:@nsyte/cli
```

## Troubleshooting

### Package Already Exists Error

JSR versions are immutable. The workflow skips an existing version when retrying a release. Use a
changeset for a new release.

### Authentication Errors

If authentication fails:

1. Verify the GitHub repository is linked in JSR settings
2. Ensure the workflow has `id-token: write` permission
3. Check that your JSR scope and package name match `deno.json`

### Dry Run Testing

Test the publish process without actually publishing:

```bash
deno publish --dry-run
```

## Additional Resources

- [JSR Documentation](https://jsr.io/docs)
- [Publishing Packages Guide](https://jsr.io/docs/publishing-packages)
- [Using JSR with Deno](https://jsr.io/docs/with/deno)
