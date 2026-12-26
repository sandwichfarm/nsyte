// Import test setup FIRST to block all system access
import "../test-setup-global.ts";

import { assertEquals, assertRejects, assertThrows } from "@std/assert";
import { describe, it } from "@std/testing/bdd";
import {
  buildManifestWithoutPathsTemplate,
  computeManifestAggregateHash,
  normalizeSitePath,
  planManifestPathRemoval,
  selectUnreferencedBlobHashes,
} from "../../src/lib/manifest.ts";
import { stub } from "@std/testing/mock";
import { PrivateKeySigner } from "applesauce-signers/signers";
import { deleteBlobsFromServers, resolveBlobDeleteServers } from "../../src/commands/delete.ts";

const manifest = {
  kind: 35128,
  pubkey: "a".repeat(64),
  content: "site content",
  tags: [
    ["d", "notes"],
    ["path", "/index.html", "h-index"],
    ["path", "/old.html", "h-old"],
    ["path", "/assets/x.png", "h-shared"],
    ["path", "/assets/y.png", "h-shared"],
    ["path", "/assets/z.css", "h-z"],
    ["server", "https://blossom.example"],
    ["title", "Notes"],
  ],
};

describe("normalizeSitePath", () => {
  it("adds a leading slash and collapses slashes", () => {
    assertEquals(normalizeSitePath("old.html"), "/old.html");
    assertEquals(normalizeSitePath("//assets//x.png"), "/assets/x.png");
    assertEquals(normalizeSitePath(" assets\\x.png "), "/assets/x.png");
  });
});

describe("planManifestPathRemoval", () => {
  it("matches normalized paths", () => {
    const plan = planManifestPathRemoval(manifest, ["old.html", "//assets/x.png"]);
    assertEquals(plan.removedPathTags.map((t) => t[1]), ["/old.html", "/assets/x.png"]);
    assertEquals(plan.remainingPathTags.map((t) => t[1]), [
      "/index.html",
      "/assets/y.png",
      "/assets/z.css",
    ]);
    assertEquals(plan.missingPaths, []);
  });

  it("reports paths that are not in the manifest", () => {
    const plan = planManifestPathRemoval(manifest, ["/old.html", "/nope.html", "missing/"]);
    assertEquals(plan.missingPaths, ["/nope.html", "missing/"]);
  });

  it("removes everything under a directory path ending in /", () => {
    const plan = planManifestPathRemoval(manifest, ["assets/"]);
    assertEquals(plan.removedPathTags.map((t) => t[1]), [
      "/assets/x.png",
      "/assets/y.png",
      "/assets/z.css",
    ]);
  });

  it("does not treat a file path as a prefix", () => {
    const plan = planManifestPathRemoval(manifest, ["/assets"]);
    assertEquals(plan.removedPathTags, []);
    assertEquals(plan.missingPaths, ["/assets"]);
  });

  it("refuses to remove /", () => {
    assertThrows(() => planManifestPathRemoval(manifest, ["/"]), Error, "Refusing");
  });
});

describe("buildManifestWithoutPathsTemplate", () => {
  it("drops only the matching path tags and keeps everything else", async () => {
    const { template, plan } = await buildManifestWithoutPathsTemplate(
      manifest,
      ["/old.html"],
      1234,
    );
    assertEquals(template.kind, 35128);
    assertEquals(template.pubkey, manifest.pubkey);
    assertEquals(template.content, "site content");
    assertEquals(template.created_at, 1234);
    assertEquals(template.tags, manifest.tags.filter((t) => t[1] !== "/old.html"));
    assertEquals(plan.remainingPathTags.length, 4);
  });

  it("throws listing every missing path and builds nothing", async () => {
    await assertRejects(
      () => buildManifestWithoutPathsTemplate(manifest, ["/old.html", "a.html", "/b.html"]),
      Error,
      "Path(s) not found in the site manifest: /a.html, /b.html",
    );
  });

  it("allows removing the last path", async () => {
    const single = {
      ...manifest,
      tags: [["d", "notes"], ["path", "/index.html", "h-index"]],
    };
    const { template, plan } = await buildManifestWithoutPathsTemplate(single, ["index.html"]);
    assertEquals(template.tags, [["d", "notes"]]);
    assertEquals(plan.remainingPathTags, []);
  });

  it("recomputes an aggregate x tag from the remaining paths", async () => {
    const withAggregate = {
      ...manifest,
      tags: [...manifest.tags, ["x", "stale", "aggregate"]],
    };
    const { template } = await buildManifestWithoutPathsTemplate(withAggregate, ["/old.html"]);
    const aggregate = template.tags.filter((t) => t[0] === "x");
    assertEquals(aggregate, [["x", await computeManifestAggregateHash(template), "aggregate"]]);
  });
});

describe("selectUnreferencedBlobHashes", () => {
  it("keeps hashes still used by a remaining path", () => {
    const plan = planManifestPathRemoval(manifest, ["/old.html", "/assets/x.png"]);
    assertEquals(
      selectUnreferencedBlobHashes(plan.removedPathTags, plan.remainingPathTags),
      ["h-old"],
    );
  });

  it("deletes a shared hash once every path using it is removed", () => {
    const plan = planManifestPathRemoval(manifest, ["/assets/x.png", "/assets/y.png"]);
    assertEquals(
      selectUnreferencedBlobHashes(plan.removedPathTags, plan.remainingPathTags),
      ["h-shared"],
    );
  });
});

describe("resolveBlobDeleteServers", () => {
  const siteManifest = {
    id: "0".repeat(64),
    pubkey: "1".repeat(64),
    created_at: 1,
    kind: 15128,
    content: "",
    sig: "2".repeat(128),
    tags: [["path", "/a.html", "a".repeat(64)], ["server", "https://manifest.example"]],
  };

  it("prefers --servers", () => {
    assertEquals(
      resolveBlobDeleteServers(" https://cli.example , ", ["https://config.example"], siteManifest),
      ["https://cli.example"],
    );
  });

  it("falls back to config servers", () => {
    assertEquals(
      resolveBlobDeleteServers(undefined, ["https://config.example"], siteManifest),
      ["https://config.example"],
    );
  });

  it("falls back to the manifest's server tags without a config", () => {
    assertEquals(resolveBlobDeleteServers(undefined, undefined, siteManifest), [
      "https://manifest.example/",
    ]);
  });
});

Deno.test("blob DELETE resolves hashes at the server root", async () => {
  const hash = "a".repeat(64);
  using request = stub(globalThis, "fetch", () => Promise.resolve(new Response(null)));
  await deleteBlobsFromServers(
    [hash],
    ["https://one.example/", "https://two.example", "https://three.example/base/"],
    new PrivateKeySigner(),
  );
  assertEquals(request.calls.map(({ args }) => [String(args[0]), args[1]?.method]), [
    [`https://one.example/${hash}`, "DELETE"],
    [`https://two.example/${hash}`, "DELETE"],
    [`https://three.example/${hash}`, "DELETE"],
  ]);
});
