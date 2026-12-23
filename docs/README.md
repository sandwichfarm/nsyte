# Next documentation

The `rust` branch owns the preview downloads at `/next/` and VitePress site at `/next/docs/`. Stable
documentation lives in [main](https://github.com/sandwichfarm/nsyte/tree/main/docs) and is published
separately at `/docs/`. Edit this branch for Next-specific examples and screenshots.

Use Node.js 22, pnpm (pinned in `docs/package.json`) and Deno 2.x. Run from the repository root.

```bash
deno task docs:dev          # live preview under /next/docs/
deno task docs:build        # dist/next/docs/
deno task site:build        # dist/next/ with downloads, docs and compressed assets
deno task site:serve        # local switcher at http://127.0.0.1:8000/ with Python 3
node --test scripts/next-site.test.mjs
```

Use relative `.md` links between pages. VitePress resolves them with the Next base path and the
build creates directory aliases for clean URLs with trailing slashes. The theme, local search and
assets live under that base. Every HTML response, including the download page, error page and
aliases, must contain `noindex, nofollow`. Keep crawlers able to read that tag. Do not list these
pages in the public sitemap.

`README.md`, `JSR_SETUP.md`, `PACKAGE_MANAGERS.md` and `RELEASING.md` are maintainer notes excluded
from VitePress. See [the release guide](../RELEASE.md) for how the preview reaches testers.

Run `deno task check-doc-drift` for the TypeScript reference and skills. Run
`cargo test --locked --test documentation --test parity` for the native command reference, config
examples, channel links and help fixtures.
