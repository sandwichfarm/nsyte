---
title: CI/CD Guide
description: Setting up continuous integration and deployment for nsyte sites
---

# CI/CD

Use Stable for production. Test Next in a separate workflow with a test identity and isolated
endpoints.

Build the site into a dedicated output directory such as `dist/`. The standalone release binary runs
on a CI runner without Deno or Rust. Commit your project's public relays and Blossom servers in
`.nsite/config.json` or supply them to `deploy` with `--relays` and `--servers`.

## Generating a token

To generate a token you will need to have `nsyte` installed locally.

```bash
nsyte ci
```

Connect to a bunker when prompted. Copy the resulting `nbunksec` directly into your CI secret store
as `NBUNK_SECRET`. The command prints it once and does not save it in the project.

## GitHub Actions

For Stable, see [nsite-action](https://github.com/sandwichfarm/nsite-action). To test Next, download
the pinned executable directly.

### Pinned Linux binary

Set `CLI_VERSION` to the version shown on [Next downloads](https://nsyte.run/rust/), including
`-rust` and omitting the leading `v`. The example below runs on x86-64 Linux. Add your build steps
where indicated, then save the workflow as `.github/workflows/deploy-nsite.yml`.

```yaml
name: Deploy nsite

on:
  push:
    branches: [main]

permissions:
  contents: read

jobs:
  deploy:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7

      # Build your static site into ./dist here.

      - name: Install nsyte
        env:
          VERSION: ${{ vars.CLI_VERSION }}
        run: |
          [[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+-rust$ ]] || exit 1
          curl -fsSLo "$RUNNER_TEMP/nsyte" \
            "https://github.com/sandwichfarm/nsyte/releases/download/v${VERSION}/nsyte-linux-${VERSION}"
          chmod +x "$RUNNER_TEMP/nsyte"
          "$RUNNER_TEMP/nsyte" --version | grep -Fx "nsyte $VERSION"
          echo "$RUNNER_TEMP" >> "$GITHUB_PATH"

      - name: Check config and site files
        run: |
          nsyte validate
          nsyte scan ./dist --quiet

      - name: Deploy
        env:
          NBUNK_SECRET: ${{ secrets.NBUNK_SECRET }}
        run: nsyte deploy ./dist --non-interactive --sec "$NBUNK_SECRET"
```

The validation step expects `.nsite/config.json`. To supply all settings on the command line, omit
that step's `nsyte validate` invocation and add `--no-config`, `--relays` and `--servers` to the
deploy command.

### Return to Stable

For production, use the [Stable CI guide](https://nsyte.run/docs/guides/ci-cd/). The standard
installer, `releases/latest` URL and JSR package all select Stable.
