# Documentation Structure

This directory contains the nsyte documentation served by VitePress.

Use Node.js and pnpm (the version is pinned in `docs/package.json`). The scripts install the
dependencies from `docs/pnpm-lock.yaml` before invoking VitePress. Run the commands below from the
repository root. You can also run the shell scripts directly without Deno.

## Build

```bash
deno task docs:build        # or ./scripts/build-docs.sh
```

## Develop

```bash
deno task docs:dev          # or ./scripts/serve-docs.sh
```

## Check the command reference

Run `deno task check-doc-drift` with Deno 2.x to check the command pages and skills against the
TypeScript CLI in `src/`. Run `cargo test --locked --test documentation` to check the native command
options, configuration examples and installer snippets. `cargo test --locked --test parity` compares
CLI help and argument handling with the reference fixtures.

The VitePress config and custom theme live in `docs/.vitepress/`. `README.md` and `JSR_SETUP.md` are
contributor notes and are excluded from the published documentation build.

Link to other pages with relative `.md` paths in the source. The VitePress configuration resolves
these links against the source page before adding the `/docs/` base. The build also copies each page
to `<page>/index.html`, so both clean URLs and URLs with a trailing slash work.
