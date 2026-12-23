---
title: Local Development Setup
description: Setting up nsyte for local development and testing
---

# Local Development Setup

## Preview a site locally

[Install nsyte](../installation.md) and build your site. The native CLI can preview a directory and
scan it for secrets without a signing key, Deno or a Rust toolchain.

```bash
nsyte --version
nsyte scan ./dist
nsyte serve --dir ./dist
```

Open `http://localhost:8080` and press Ctrl+C in the terminal to stop the server. To try it with an
empty project, create a sample site first.

```bash
mkdir -p test-site/dist
cd test-site
echo '<html><body><h1>Test Site</h1></body></html>' > dist/index.html
nsyte serve --dir ./dist
```

## Preview a deployment

From the project directory, configure a signing method, relays and Blossom servers. A NIP-46 bunker
is one way to sign. Use a separate project and test credentials for development.

```bash
nsyte init
nsyte validate
nsyte deploy ./dist --dry-run
```

A dry run writes the event templates locally. Inspect the paths in the manifest before publishing.

## Local Development Workflow

### Building Your Site

Build your static site using your preferred tools:

```bash
# React/Next.js
npm run build

# Jekyll
bundle exec jekyll build

# Hugo
hugo

# Or any other static site generator
```

### Testing Before Deploy

Serve the directory your generator writes. For example, use `nsyte serve --dir ./public` for Hugo's
default output directory.

### Deploy to Test Environment

Once the project points at your test relays and servers, publish the site and inspect its file tree.

```bash
nsyte deploy ./dist
nsyte list
```

The [list command](../usage/commands/ls.md) also accepts the alias `ls`.

## Development Commands

### Native CLI

For changes to nsyte itself, install Git, stable Rust, Cargo and your platform's build tools. Run
these commands from a checkout.

```bash
git clone https://github.com/sandwichfarm/nsyte.git
cd nsyte
cargo run --locked -- --help
cargo test --locked
cargo build --locked --release
```

The executable is `target/release/nsyte` or `target\release\nsyte.exe` on Windows. Use
`cargo install --locked --path .` to install your checkout. With Deno 2.x installed, the existing
`deno task dev`, `deno task test` and `deno task compile` shortcuts also invoke Cargo.

### JSR and TypeScript development

With Deno 2.x, use `deno install -A -f -g -n nsyte jsr:@nsyte/cli` to install the published
TypeScript CLI. To compare it with the native implementation, run both from the repository root.

```bash
deno task dev:deno deploy --help
cargo run --locked -- deploy --help
deno task test:deno
cargo test --locked --test parity --test documentation
deno task check-doc-drift
```

To install the local TypeScript source as a command, run
`deno install -A -f -g -n nsyte src/cli.ts`. If another `nsyte` is installed, check your shell's
search order as described in [Installation](../installation.md#verification-and-troubleshooting).

### Debug Mode

Use verbose output for debugging:

```bash
nsyte deploy ./dist --dry-run --verbose
```

## Configuration Tips

### Multiple Environments

Use the global `-c, --config <path>` flag (inherited by every subcommand) to target a different
config file per environment. The flag accepts an absolute path or one relative to the current
working directory; the default is `.nsite/config.json`.

```bash
# Development
nsyte --config .nsyte-dev.json init

# Production
nsyte --config .nsyte-prod.json init

# The flag works on every subcommand:
nsyte --config .nsyte-prod.json deploy ./dist
```

### Ignore Files

Create `.nsyte-ignore` to exclude development files:

```
node_modules/
.git/
*.log
.env
.nsyte-dev.json
```

The legacy filename `.nsite-ignore` is also recognized by the file scanner for backwards
compatibility, but `.nsyte-ignore` is the canonical name (matching the README and configuration
reference).

## Troubleshooting

### Common Issues

**Permission Errors**

- For a JSR install, ensure Deno has permission to read and write the project files
- Check file system permissions
- Verify bunker connection

**Connection Issues**

- Test relay connectivity manually
- Check network/firewall settings
- Verify relay URLs are correct

**Authentication Problems**

- Reconnect bunker signer
- Check bunker permissions
- Generate new CI token if needed

### Getting Help

- [GitHub Issues](https://github.com/sandwichfarm/nsyte/issues)
- [Deployment Guide](./deployment.md)
- [Security Guide](./security.md)

## Next Steps

- [Set up CI/CD automation](./ci-cd.md)
- [Configure production deployment](./deployment.md)
- [Review security practices](./security.md)
