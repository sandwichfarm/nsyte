import { strict as assert } from "node:assert";
import { createHash } from "node:crypto";
import { execFileSync, spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { importNextMac } from "./import-next-mac.mjs";

const sha = "a".repeat(40);
const owner = { id: 299465, login: "dskvr" };
const repo = { id: 956644924 };
const file = "nsyte-macos-arm64-1.2.3-rust";
const compressed = "nsyte-macos-arm64-compressed-1.2.3-rust";
const endpoint = "https://api.github.com/repos/sandwichfarm/nsyte/";
const storage = "https://release-assets.githubusercontent.com/binary?signature=test";
const hash = (bytes) => "sha256:" + createHash("sha256").update(bytes).digest("hex");

// A synthetic Mach-O header is sufficient. No binary is ever launched.
const bytes = Buffer.alloc(1024 * 1024);
[0xfeedfacf, 0x0100000c, 0, 2, 1, 32].forEach((value, i) => bytes.writeUInt32LE(value, 4 * i));
const asset = {
  id: 42,
  uploader: owner,
  state: "uploaded",
  name: file,
  size: bytes.length,
  digest: hash(bytes),
  created_at: "2026-01-03T00:00:00Z",
};
const release = {
  id: 17,
  tag_name: "next-mac-123",
  target_commitish: sha,
  author: owner,
  draft: true,
  prerelease: true,
  published_at: null,
  created_at: "2026-01-01T00:00:00Z",
  assets: [asset],
};
const run = {
  id: 123,
  event: "push",
  path: ".github/workflows/rust.yml",
  head_branch: "rust",
  head_sha: sha,
  repository: repo,
  head_repository: repo,
  created_at: "2026-01-02T00:00:00Z",
};
const cleanup = ["--cleanup", "17", asset.digest];
const withAsset = (fields) => ({ ...release, assets: [{ ...asset, ...fields }] });

function fixture(t, changes = {}) {
  const cwd = mkdtempSync(join(tmpdir(), "nsyte-mac-"));
  t.after(() => rmSync(cwd, { force: true, recursive: true }));
  writeFileSync(join(cwd, "deno.json"), '{"version":"1.2.3"}');
  const output = join(cwd, "output");
  const out = join(cwd, "artifacts");
  const env = {
    GITHUB_REPOSITORY: "sandwichfarm/nsyte",
    GITHUB_REPOSITORY_ID: String(repo.id),
    GITHUB_EVENT_NAME: "push",
    GITHUB_REF: "refs/heads/rust",
    GITHUB_RUN_ID: "123",
    GITHUB_SHA: sha,
    GITHUB_OUTPUT: output,
    GH_TOKEN: "fake-api-token",
    ...changes.env,
  };
  const draft = changes.draft ?? release;
  const calls = [];
  let elapsed = 0;
  let polls = 0;
  let refs = 0;
  const request = (url, options) => {
    assert.equal(options.redirect, "manual");
    assert.ok(options.signal instanceof AbortSignal);
    if (url === storage) {
      assert.equal(options.headers, undefined);
      return new Response(bytes);
    }
    assert.ok(url.startsWith(endpoint), "Unexpected destination");
    assert.equal(options.headers.Authorization, "Bearer fake-api-token");
    const path = url.slice(endpoint.length);
    calls.push(options.method + " " + path);
    if (changes.temporary?.length) {
      const next = changes.temporary.shift();
      if (next instanceof Error) throw next;
      return new Response("temporary", { status: next });
    }
    if (options.method === "DELETE") {
      assert.equal(path, "releases/17");
      if (changes.brokenDelete) return new Response(null, { status: 503 });
      return new Response(null, { status: 204 });
    }
    assert.equal(options.method, "GET");
    switch (path) {
      case "actions/runs/123":
        return Response.json({ ...run, ...changes.run });
      case "git/ref/heads/rust":
        refs++;
        return Response.json({ object: { sha: changes.staleAt === refs ? "b".repeat(40) : sha } });
      case "releases?per_page=100&page=1":
        polls++;
        return Response.json(changes.page ? changes.page(polls) : [draft]);
      case "releases?per_page=100&page=2":
        return Response.json(changes.secondPage);
      case "releases/17":
        return changes.status
          ? new Response(null, { status: changes.status })
          : Response.json(changes.after ?? draft);
      case "releases/assets/42":
        assert.equal(options.headers.Accept, "application/octet-stream");
        if (changes.dropout && changes.dropout.shift()) {
          return new Response(
            new ReadableStream({
              start(c) {
                c.error(new TypeError("terminated"));
              },
            }),
          );
        }
        if (changes.redirect) return Response.redirect(changes.redirect, 302);
        return new Response(changes.body ?? bytes);
      default:
        assert.fail("Unexpected path " + path);
    }
  };
  return {
    out,
    env,
    cwd,
    output,
    calls,
    start: (args = []) =>
      importNextMac(args, {
        env,
        cwd,
        request,
        head: changes.head ?? sha,
        now: () => elapsed,
        sleep(ms) {
          assert.ok(ms === 30_000 || ms === 5_000);
          elapsed += changes.interval ?? ms;
        },
      }),
    async denied(pattern, args = []) {
      await assert.rejects(this.start(args), pattern);
      assert.equal(existsSync(output), false);
      assert.equal(existsSync(out), false);
      assert.ok(!calls.some((entry) => entry.startsWith("DELETE ")));
    },
  };
}

test("polls until upload finishes and sends no credentials to GitHub storage", async (t) => {
  const queued = [[], [{ ...release, assets: [] }], [
    withAsset({ state: "starter", size: 0, digest: null }),
  ]];
  const f = fixture(t, { redirect: storage, page: () => queued.shift() ?? [release] });
  await f.start();
  assert.equal(queued.length, 0);
  assert.deepEqual(readdirSync(f.out).sort(), [file, compressed]);
  for (const name of [file, compressed]) assert.deepEqual(readFileSync(join(f.out, name)), bytes);
  assert.equal(readFileSync(f.output, "utf8"), `handoff_id=17\ndigest=${asset.digest}\n`);
  assert.ok(f.calls.every((entry) => entry.startsWith("GET ")));
});

test("supports a directly streamed asset, checks pagination and refuses ambiguous drafts", async (t) => {
  const others = Array(100).fill({ tag_name: "not-this-run" });
  const f = fixture(t, { page: () => others, secondPage: [release] });
  await f.start();
  assert.deepEqual(readFileSync(join(f.out, file)), bytes);
  await fixture(t, { page: () => [release, ...others.slice(1)], secondPage: [release] }).denied(
    /Duplicate/,
  );
  await fixture(t, { page: () => ({}) }).denied(/release list/);
});

test("rejects foreign, untrusted or mismatched checkouts before accessing the API", async (t) => {
  for (
    const env of [
      { GITHUB_REPOSITORY: "fork/nsyte" },
      { GITHUB_REPOSITORY_ID: "1" },
      { GITHUB_EVENT_NAME: "pull_request" },
      { GITHUB_REF: "refs/heads/main" },
      { GITHUB_RUN_ID: "0001" },
      { GITHUB_RUN_ID: "../" },
      { GH_TOKEN: "" },
      { GITHUB_SHA: "a".repeat(7) },
      { GITHUB_SHA: "a".repeat(39) + "\n" },
      { GITHUB_SHA: "c".repeat(40) },
    ]
  ) {
    const f = fixture(t, { env });
    await f.denied(/checked-out rust push/);
    assert.deepEqual(f.calls, []);
  }
  for (
    const override of [
      { id: 999 },
      { head_sha: "b".repeat(40) },
      { head_branch: "main" },
      { event: "pull_request" },
      { path: ".github/workflows/other.yml" },
      { repository: { id: 1 } },
      { head_repository: { id: 1 } },
      { created_at: null },
    ]
  ) await fixture(t, { run: override }).denied(/Next push/);
});

test("checks tip before waiting, while polling and after the download", async (t) => {
  await fixture(t, { staleAt: 1 }).denied(/branch has moved/);
  await fixture(t, { staleAt: 2, page: () => [] }).denied(/branch has moved/);
  await fixture(t, { staleAt: 2 }).denied(/branch has moved/);
  await fixture(t, { page: () => [], interval: 70 * 60_000 }).denied(/Timed out/);
});

test("refuses a published, foreign or mismatched handoff without downloading it", async (t) => {
  const impostor = { ...owner, id: 300000 };
  for (
    const override of [
      { id: 0 },
      { author: impostor },
      { author: { ...owner, login: "other" } },
      { draft: false },
      { prerelease: false },
      { published_at: "2026-01-03T00:00:00Z" },
      { target_commitish: "rust" },
      { assets: [asset, asset] },
      { assets: null },
    ]
  ) await fixture(t, { draft: { ...release, ...override } }).denied(/Unexpected Mac draft/);
  for (
    const override of [
      { id: "42" },
      { name: compressed },
      { uploader: impostor },
      { uploader: null },
      { created_at: "2026-01-01T00:00:00Z" },
      { created_at: "bad" },
      { size: 0 },
      { size: 1023 },
      { size: 100 * 1024 * 1024 + 1 },
      { state: "failed" },
      { digest: null },
      { digest: asset.digest + "\nattack" },
    ]
  ) {
    const f = fixture(t, { draft: withAsset(override) });
    await f.denied(/Mac upload/);
    assert.ok(!f.calls.includes("GET releases/assets/42"));
  }
});

test("checks the domain, bounded byte count, SHA-256 and executable architecture", async (t) => {
  for (
    const redirect of [
      "https://other.invalid/binary",
      "http://objects.githubusercontent.com/binary",
      "https://token@release-assets.githubusercontent.com/binary",
      "https://objects.githubusercontent.com.evil.invalid/",
    ]
  ) await fixture(t, { redirect }).denied(/storage redirect/);
  await fixture(t, { body: bytes.subarray(1) }).denied(/mismatch/);
  await fixture(t, { body: Buffer.concat([bytes, Buffer.alloc(1)]) }).denied(/exceeds/);
  await fixture(t, { body: Buffer.alloc(bytes.length) }).denied(/SHA-256 mismatch/);
  for (
    const [offset, value] of [[0, 0], [4, 0x01000007], [12, 6], [16, 0], [20, 1], [
      20,
      bytes.length,
    ]]
  ) {
    const body = Buffer.from(bytes);
    body.writeUInt32LE(value, offset);
    await fixture(t, { body, draft: withAsset({ digest: hash(body) }) }).denied(/Mach-O/);
  }
  await fixture(t, { after: withAsset({ id: 56 }) }).denied(/changed during download/);
  await fixture(t, { after: { ...release, draft: false } }).denied(/Unexpected Mac draft/);
});

test("leaves preexisting artifacts alone", async (t) => {
  const f = fixture(t);
  mkdirSync(f.out);
  writeFileSync(join(f.out, file), "existing");
  await assert.rejects(f.start(), /empty artifact directory/);
  assert.equal(readFileSync(join(f.out, file), "utf8"), "existing");
  assert.equal(existsSync(f.output), false);
});

test("cleanup deletes only the exact, still private handoff and tolerates a missing draft", async (t) => {
  const f = fixture(t);
  await f.start(cleanup);
  assert.deepEqual(f.calls, [
    "GET actions/runs/123",
    "GET git/ref/heads/rust",
    "GET releases/17",
    "DELETE releases/17",
  ]);
  const gone = fixture(t, { status: 404 });
  await gone.start(cleanup);
  assert.equal(gone.calls.at(-1), "GET releases/17");
  await fixture(t, { status: 403 }).denied(/HTTP 403/, cleanup);
  for (
    const override of [
      { id: 18 },
      { draft: false },
      { tag_name: "next-mac-999" },
      { author: null },
      { target_commitish: "main" },
      { assets: [] },
      { assets: [{ ...asset, digest: "sha256:" + "0".repeat(64) }] },
    ]
  ) {
    await fixture(t, { after: { ...release, ...override } }).denied(
      /Mac draft|before cleanup/,
      cleanup,
    );
  }
  for (
    const args of [
      ["--cleanup", "../17", asset.digest],
      ["--cleanup", "17", "bad"],
      ["--cleanup", "17"],
      ["--run"],
    ]
  ) await fixture(t).denied(/Usage/, args);
});

test("retries temporary connection and server failures within the same deadline", async (t) => {
  const f = fixture(t, { temporary: [new TypeError("fetch failed"), 503] });
  await f.start();
  assert.equal(f.calls.filter((call) => call === "GET actions/runs/123").length, 3);
  await fixture(t, { temporary: [502, 503, 504] }).denied(/HTTP 504/);
  const dropout = fixture(t, { dropout: [true] });
  await dropout.start();
  assert.equal(dropout.calls.filter((c) => c === "GET releases/assets/42").length, 2);
  const timeout = new DOMException("Timeout", "TimeoutError");
  await fixture(t, { temporary: [timeout, timeout, timeout] }).denied(/Timeout/);
});

test("never retries a rejected request, invalid metadata, unsafe redirect or DELETE", async (t) => {
  for (
    const [changes, error] of [
      [{ temporary: [403] }, /HTTP 403/],
      [{ draft: { ...release, draft: false } }, /Unexpected Mac draft/],
      [{ redirect: "https://other.invalid/file" }, /storage redirect/],
    ]
  ) {
    const f = fixture(t, changes);
    await f.denied(error);
    assert.equal(new Set(f.calls).size, f.calls.length);
  }
  const f = fixture(t, { brokenDelete: true });
  await assert.rejects(f.start(cleanup), /HTTP 503/);
  assert.equal(f.calls.filter((c) => c.startsWith("DELETE ")).length, 1);
});

test("the CLI refuses a mismatched HEAD and never logs API credentials or signed URLs", (t) => {
  const { cwd, env } = fixture(t);
  const command = fileURLToPath(new URL("./import-next-mac.mjs", import.meta.url));
  execFileSync("git", ["init", "-q"], { cwd });
  writeFileSync(join(cwd, ".git", "HEAD"), sha + "\n");
  const prelude =
    "globalThis.fetch = () => { throw new Error(process.env.GH_TOKEN + '?signature=hide-me'); }";
  function invoke(head, stub = prelude, args = []) {
    return spawnSync(process.execPath, [
      "--import",
      "data:text/javascript," + encodeURIComponent(stub),
      command,
      ...args,
    ], {
      env: {
        ...env,
        GITHUB_SHA: head,
        PATH: process.env.PATH,
        NODE_V8_COVERAGE: process.env.NODE_V8_COVERAGE,
      },
      cwd,
      encoding: "utf8",
    });
  }
  assert.match(invoke("b".repeat(40)).stderr, /checked-out rust push/);
  const result = invoke(sha);
  assert.equal(result.status, 1);
  assert.match(result.stderr, /failed during I\/O/);
  assert.doesNotMatch(result.stdout + result.stderr, /fake-api-token|hide-me/);
  const gone = `globalThis.fetch = url => {
    if(url.endsWith('/actions/runs/123')) return Response.json(${JSON.stringify(run)});
    if(url.endsWith('/git/ref/heads/rust')) return Response.json({object:{sha:'${sha}'}});
    return new Response(null,{status:404});
  }`;
  assert.equal(invoke(sha, gone, cleanup).status, 0);
});
