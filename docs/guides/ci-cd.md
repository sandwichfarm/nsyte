---
title: CI/CD Guide
description: Setting up continuous integration and deployment for nsyte sites
---

# CI/CD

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

Use [nsite-action](https://github.com/sandwichfarm/nsite-action) for a deploy step, or install the
binary directly to run commands such as `scan` and `validate`.

### Pinned Linux binary

Set the repository variable `CLI_VERSION` to a
[release version](https://github.com/sandwichfarm/nsyte/releases) without the leading `v`. The
example below runs on x86-64 Linux. Add your build steps where indicated, then save the workflow as
`.github/workflows/deploy-nsite.yml`.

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
          curl -fsSLo "$RUNNER_TEMP/nsyte" \
            "https://github.com/sandwichfarm/nsyte/releases/download/v${VERSION}/nsyte-linux-${VERSION}"
          chmod +x "$RUNNER_TEMP/nsyte"
          "$RUNNER_TEMP/nsyte" --version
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

### Deno and JSR

For an existing Deno workflow, replace just the binary installation step with the following steps to
continue running the TypeScript package.

```yaml
- uses: denoland/setup-deno@v2
  with:
    deno-version: v2.x
- run: deno install -A -f -g -n nsyte jsr:@nsyte/cli
```
