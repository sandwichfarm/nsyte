// Run after scripts/build-site.sh. Check what the CDN will serve, including aliases.
import assert from "node:assert/strict";
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { brotliDecompressSync, gunzipSync } from "node:zlib";
import { nextRelease } from "./next.mjs";

const root = "dist/next";
const read = (file) => readFileSync(join(root, file), "utf8");
const files = readdirSync(root, { recursive: true }).filter((file) => file.endsWith(".html"));

test("the download switcher always starts on Stable and uses separate destinations", () => {
  const stable = readFileSync("website/src/index.html", "utf8");
  const next = read("index.html");
  assert.match(stable, /href="\/" aria-current="page">Stable/);
  assert.match(stable, /href="https:\/\/nsyte\.run\/next\/" rel="nofollow">Next/);
  assert.match(stable, /data-copy="curl -fsSL https:\/\/nsyte\.run\/get\/install\.sh \| bash"/);
  assert.match(next, /href="\/next\/" aria-current="page">Next/);
  assert.match(next, /href="\/">Stable/);
  assert.match(next, /href="\/next\/docs\/installation\/"/);
  assert.doesNotMatch(next, /\{\{|<!-- downloads -->|releases\/latest|install\.sh/);
  assert.match(next, /preview of our Rust rewrite/);
});

test("exact Next release links work without executing client code", () => {
  const base = JSON.parse(readFileSync("deno.json", "utf8")).version;
  const { tag, url, downloads } = nextRelease(base);
  const html = read("index.html");
  assert.ok(html.includes(`<code>${tag}</code>`));
  assert.ok(html.includes(`releases/tag/${tag}"`));
  const links = Array.from(
    html.matchAll(/href="([^"]+\/releases\/download\/[^"]+)"/g),
    (m) => m[1],
  );
  assert.deepEqual(links, [...downloads.map(({ file }) => `${url}/${file}`), `${url}/SHA256SUMS`]);
});

test("the docs wordmark uses a lowercase superscript in the hero and navigation", () => {
  const html = read("docs/index.html");
  assert.match(html, /<h1 id="docs-landing-title">nsyte<sup> next<\/sup><\/h1>/);
  assert.match(html.split("</header>")[0], /nsyte<sup> next<\/sup>/);
});

test("all Next pages discourage indexing, including the 404 and directory aliases", () => {
  for (
    const required of [
      "index.html",
      "docs/index.html",
      "docs/404.html",
      "docs/installation/index.html",
    ]
  ) {
    assert.ok(files.includes(required), required);
  }
  assert.ok(!existsSync(join(root, "docs/sitemap.xml")));
  assert.ok(!existsSync(join(root, "docs/robots.txt")));
  for (const file of files) {
    const html = read(file);
    const head = html.split("</head>")[0];
    assert.match(head, /<meta name="robots" content="noindex, nofollow"\s*\/?>/, file);
    assert.match(head, /<title>[^<]*nsyte Next/, file);
    assert.equal(gunzipSync(readFileSync(join(root, file + ".gz"))).toString(), html, file);
    assert.equal(
      brotliDecompressSync(readFileSync(join(root, file + ".br"))).toString(),
      html,
      file,
    );
    if (!file.endsWith("index.html") && file !== "docs/404.html") {
      assert.equal(read(file.replace(/\.html$/, "/index.html")), html);
    }
  }
});

test("every local documentation link and asset stays inside the Next tree and resolves", () => {
  const hasFile = (name) => existsSync(name) && statSync(name).isFile();
  for (const file of files) {
    const html = read(file);
    for (const [, href] of html.matchAll(/(?:src|href)="([^"]+)"/g)) {
      if (href.startsWith("#")) continue;
      if (file === "index.html" && href === "/") continue;
      const link = new URL(href, `https://nsyte.run/next/${file}`);
      if (link.origin !== "https://nsyte.run") continue;
      // Only explicit cross-channel links may send readers to Stable docs.
      if (href.startsWith("https://nsyte.run/docs/")) continue;
      assert.ok(link.pathname.startsWith("/next/"), `${file}: ${href}`);
      const path = join("dist", decodeURIComponent(link.pathname));
      assert.ok([path, path + ".html", join(path, "index.html")].some(hasFile), `${file}: ${href}`);
    }
  }
});
