// Exercise the real release and deploy scripts in a disposable repository. No network or credentials.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { execFileSync, spawnSync } from "node:child_process";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { buildPlan, checksums, nextRelease } from "./next.mjs";

const next = nextRelease("1.2.3");

test("only the opted-in rust push can omit the hosted Apple Silicon runner", () => {
  const trusted = {
    NEXT_LOCAL_MAC: "true",
    GITHUB_EVENT_NAME: "push",
    GITHUB_REPOSITORY: "sandwichfarm/nsyte",
    GITHUB_REPOSITORY_ID: "956644924",
    GITHUB_REF: "refs/heads/rust",
  };
  const full = buildPlan({});
  assert.equal(full.localMac, false);
  assert.deepEqual(full.matrix.include.map(({ runner }) => runner), [
    "macos-26",
    "macos-26-intel",
    "ubuntu-24.04",
    "windows-latest",
  ]);
  assert.deepEqual(
    full.matrix.include.flatMap(({ asset, extension }) => [
      asset + "-" + next.version + extension,
      asset + "-compressed-" + next.version + extension,
    ]),
    next.files,
  );
  const local = buildPlan(trusted);
  assert.equal(local.localMac, true);
  assert.deepEqual(
    local.matrix.include,
    full.matrix.include.filter(({ name }) => name !== "macos-arm"),
  );
  assert.deepEqual(local.matrix.include.map(({ target }) => target), [
    "x86_64-apple-darwin",
    "x86_64-unknown-linux-gnu",
    "x86_64-pc-windows-msvc",
  ]);
  for (
    const change of [
      { NEXT_LOCAL_MAC: undefined },
      { NEXT_LOCAL_MAC: "false" },
      { GITHUB_REF: "refs/heads/main" },
      { GITHUB_EVENT_NAME: "pull_request" },
      { GITHUB_EVENT_NAME: "pull_request_target" },
      { GITHUB_EVENT_NAME: "workflow_dispatch" },
      { GITHUB_REPOSITORY: "fork/nsyte" },
      { GITHUB_REPOSITORY_ID: "1" },
    ]
  ) assert.deepEqual(buildPlan({ ...trusted, ...change }), full);
  assert.equal(
    execFileSync(process.execPath, ["scripts/next.mjs", "plan"], {
      encoding: "utf8",
      env: trusted,
    }),
    "local_mac=true\nmatrix=" + JSON.stringify(local.matrix) + "\n",
  );
});

test("only plain Stable versions can produce a Next tag", () => {
  for (
    const invalid of ["1.2", "v1.2.3", "1.2.3-rust", "1.2.3-rc.2", "01.2.3", "1.2.3/other", null]
  ) {
    assert.throws(() => nextRelease(invalid), /Stable version/);
  }
  assert.equal(next.tag, "v1.2.3-rust");
  assert.equal(nextRelease("0.0.0").version, "0.0.0-rust");
  assert.equal(new Set(next.files).size, 8);
  assert.ok(next.files.includes("nsyte-windows-compressed-1.2.3-rust.exe"));
  assert.ok(next.files.includes("nsyte-macos-arm64-1.2.3-rust"));
  const sha = createHash("sha256").update("ok").digest("hex");
  assert.equal(
    checksums(next, () => Buffer.from("ok")),
    next.files.map((name) => `${sha}  ${name}\n`).join(""),
  );
  assert.throws(() => checksums(next, () => Buffer.alloc(0)), /Empty release file/);
});

function fixture(t) {
  const cwd = mkdtempSync(join(tmpdir(), "nsyte next "));
  t.after(() => rmSync(cwd, { force: true, recursive: true }));
  for (
    const dir of [".github", ".changeset", "scripts", "stubs", "src", "artifacts", "dist/next/docs"]
  ) {
    mkdirSync(join(cwd, dir), { recursive: true });
  }
  const write = (file, value) => writeFileSync(join(cwd, file), value, { mode: 0o755 });
  const read = (file) => readFileSync(join(cwd, file), "utf8");
  const env = {
    PATH: `${cwd}/stubs:${process.env.PATH}`,
    HOME: cwd,
    GIT_CONFIG_NOSYSTEM: "1",
    GITHUB_EVENT_NAME: "push",
    GITHUB_REF: "refs/heads/rust",
    GITHUB_REPOSITORY: "sandwichfarm/nsyte",
    GITHUB_OUTPUT: join(cwd, "outputs"),
    BUNNY_STORAGE_PASSWORD: "test",
    BUNNY_ACCESS_KEY: "test",
  };
  const git = (...args) => execFileSync("git", args, { cwd, env, encoding: "utf8" }).trim();
  const commit = () => {
    git("add", ".");
    git(
      "-c",
      "user.email=test@example.invalid",
      "-c",
      "user.name=Test",
      "commit",
      "-qm",
      "fixture",
    );
    env.GITHUB_SHA = git("rev-parse", "HEAD");
  };
  for (
    const file of [
      "release.sh",
      "next.mjs",
      "release-status.sh",
      "deploy-next.sh",
      "deploy-bunny-storage.sh",
      "check-next-base.sh",
      "sync-main.sh",
    ]
  ) {
    copyFileSync(`scripts/${file}`, join(cwd, "scripts", file));
  }
  write(
    "stubs/gh",
    `#!/usr/bin/env bash
set -eu
echo "$*" >> calls
case "$1 $2" in
  'api repos/sandwichfarm/nsyte/git/ref/heads/rust') echo "\${REMOTE_HEAD:-$GITHUB_SHA}" ;;
  'api repos/sandwichfarm/nsyte/releases/latest') echo "\${LATEST:-v1.2.3}" ;;
  'release create') exit "\${CREATE_EXIT:-0}" ;;
  'release view') cat published.json ;;
  'run list') ;;
  *) exit 88 ;;
esac
`,
  );
  write("stubs/curl", '#!/bin/sh\necho "$*" >> calls\n');
  write("src/cli.ts", "// Stable");
  write("deno.json", '{"version":"1.2.3"}');
  git("init", "-q", "-b", "main");
  write(
    ".git/info/exclude",
    "stubs/\nscripts/\ndist/\nartifacts/\ncalls\noutputs\npublished.json\n",
  );
  commit();
  git("update-ref", "refs/remotes/origin/main", "HEAD");
  git("tag", "v1.2.3");
  git("switch", "-qc", "rust");
  write(".github/next-base", env.GITHUB_SHA);
  write(".github/next-release.md", "Preview");
  commit();
  for (const file of next.files) write(`artifacts/${file}`, file);
  write("artifacts/nsyte-linux", "not a preview");
  const published = {
    tagName: next.tag,
    isDraft: false,
    isPrerelease: true,
    assets: [...next.files, "SHA256SUMS"].map((name) => ({ name, size: 32, state: "uploaded" })),
  };
  write("published.json", JSON.stringify(published));
  const run = (script, args = [], overrides = {}, success = true) => {
    write("calls", "");
    write("outputs", "");
    const result = spawnSync("bash", [`scripts/${script}.sh`, ...args], {
      cwd,
      env: { ...env, ...overrides },
      encoding: "utf8",
    });
    assert.equal(result.status === 0, success, `${script}: ${result.stdout}\n${result.stderr}`);
    return { calls: read("calls"), outputs: read("outputs"), log: result.stdout };
  };
  const publish = (overrides, success) => run("release", ["--publish"], overrides, success);
  return { run, publish, git, commit, env, published, write, read };
}

test("rehearsals check all assets and contact no service", (t) => {
  const { run, read, write } = fixture(t);
  assert.equal(run("release", ["--check"]).calls, "");
  assert.equal(read("artifacts/SHA256SUMS").trim().split("\n").length, 8);
  assert.match(run("release-status").calls, /run list .*--branch rust --event push/);
  assert.equal(run("release", ["--draft", "1.2.3"], {}, false).calls, "");
  write(`artifacts/${next.files[0]}`, "");
  assert.equal(run("release", ["--publish"], {}, false).calls, "");
});

test("only a current rust push can publish, and only for the matching Stable release", (t) => {
  const { publish, env } = fixture(t);
  for (
    const context of [
      { GITHUB_REF: "refs/heads/main" },
      { GITHUB_REF: "refs/tags/v1.2.3-rust" },
      { GITHUB_EVENT_NAME: "pull_request" },
      { GITHUB_REPOSITORY: "fork/nsyte" },
      { GITHUB_SHA: "stale" },
    ]
  ) assert.equal(publish(context, false).calls, "");
  for (const context of [{ LATEST: "v1.2.4" }, { REMOTE_HEAD: "changed" }]) {
    const { calls, outputs } = publish(context);
    assert.doesNotMatch(calls, /release create/);
    assert.equal(outputs, "");
  }
  assert.equal(publish({ CREATE_EXIT: "1" }, false).outputs, "");
  const { calls, outputs } = publish();
  const create = calls.split("\n").find((line) => line.startsWith("release create"));
  assert.ok(create.startsWith("release create v1.2.3-rust "));
  assert.ok(create.includes(`--target ${env.GITHUB_SHA} --prerelease --latest=false`));
  assert.ok(create.includes("artifacts/SHA256SUMS"));
  for (const file of next.files) assert.ok(create.includes(`artifacts/${file} `));
  assert.doesNotMatch(calls, /artifacts\/nsyte-linux |workflow run|release (delete|edit)/);
  assert.equal(outputs, "deploy=true\n");
});

test("squash sync checks detect stale versions or a divergent reference CLI", (t) => {
  const { run, commit, write, publish } = fixture(t);
  run("check-next-base");
  write("deno.json", '{"version":"1.2.4"}');
  run("check-next-base", [], {}, false);
  write("deno.json", '{"version":"1.2.3"}');
  write("src/cli.ts", "// changed");
  commit();
  run("check-next-base", [], {}, false);
  assert.doesNotMatch(publish({}, false).calls, /release create/);
});

test("reruns never replace a tag or promote a broken prerelease", (t) => {
  const { publish, git, write, published } = fixture(t);
  git("tag", next.tag);
  const { calls, outputs } = publish();
  assert.doesNotMatch(calls, /release create/);
  assert.equal(outputs, "deploy=true\n");
  for (
    const change of [{ tagName: "v1.2.3" }, { isDraft: true }, { isPrerelease: false }, {
      assets: published.assets.slice(1),
    }]
  ) {
    write("published.json", JSON.stringify({ ...published, ...change }));
    assert.equal(publish({}, false).outputs, "");
  }
});

test("a deploy-only retry rechecks the live tip and assets without writing a release", (t) => {
  const { run, published, write } = fixture(t);
  const verify = (context, success) => run("release", ["--verify"], context, success);
  write(`artifacts/${next.files[0]}`, ""); // Deployment has no local binaries.
  const { calls, outputs } = verify();
  assert.match(calls, /release view v1\.2\.3-rust/);
  assert.doesNotMatch(calls, /release create/);
  assert.equal(outputs, "deploy=true\n");
  assert.equal(verify({ REMOTE_HEAD: "newer" }).outputs, "");
  assert.equal(verify({ LATEST: "v1.2.4" }).outputs, "");
  assert.equal(verify({ GITHUB_EVENT_NAME: "pull_request" }, false).calls, "");
  for (const change of [{ size: 0 }, { state: "starter" }]) {
    const assets = [...published.assets];
    assets[0] = { ...assets[0], ...change };
    write("published.json", JSON.stringify({ ...published, assets }));
    assert.equal(verify({}, false).outputs, "");
  }
});

test("deployment uploads and purges only /next/, with no writes from a PR", (t) => {
  const { run, write } = fixture(t);
  write("dist/index.html", "Stable");
  write("dist/next/index.html", "Next");
  write("dist/next/docs/index.html", "Next docs");
  assert.equal(run("deploy-next", [], { GITHUB_EVENT_NAME: "pull_request" }, false).calls, "");
  assert.equal(run("deploy-next", [], { DRY_RUN: "1" }).calls, "");
  const { calls } = run("deploy-next");
  const requests = calls.trim().split("\n");
  assert.equal(requests.length, 3);
  assert.match(requests[0], /https:\/\/storage.bunnycdn.com\/nsyte\/next\/docs\/index.html$/);
  assert.match(requests[1], /https:\/\/storage.bunnycdn.com\/nsyte\/next\/index.html$/);
  assert.ok(decodeURIComponent(requests[2]).endsWith("purge?url=https://nsyte.run/next/*"));
});

test("sync applies only new main changes and records the reviewed snapshot on a topic branch", (t) => {
  const { run, git, write, read, commit } = fixture(t);
  const old = read(".github/next-base");
  run("sync-main", [], {}, false); // rust itself is protected
  git("switch", "-q", "main");
  write("src/cli.ts", "// new Stable behavior");
  write("deno.json", '{"version":"1.2.4"}');
  write("CONTRIBUTING.md", "Contribute on main");
  write("RELEASE.md", "Release to Stable");
  write(".changeset/pending.md", "Stable version bump");
  git("add", ".changeset/pending.md");
  commit();
  git("update-ref", "refs/remotes/origin/main", "HEAD");
  const latest = git("rev-parse", "HEAD");
  git("switch", "-qc", "sync/next", "rust");
  assert.match(run("sync-main", [old]).log, /Already following/);
  write("work-in-progress", "uncommitted");
  run("sync-main", [], {}, false);
  assert.equal(read(".github/next-base"), old);
  git("add", "work-in-progress");
  commit();
  assert.match(run("sync-main").log, /Review branch-specific instructions/);
  assert.equal(read(".github/next-base").trim(), latest);
  assert.equal(read("src/cli.ts"), "// new Stable behavior");
  assert.equal(read("work-in-progress"), "uncommitted");
  assert.deepEqual(git("diff", "--cached", "--name-only").split("\n"), [
    ".github/next-base",
    "deno.json",
    "src/cli.ts",
  ]);
  run("check-next-base");
  commit();
  assert.match(run("sync-main").log, /Already following/);
  run("sync-main", [old], {}, false);
});
