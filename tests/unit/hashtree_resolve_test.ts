import { assertEquals, assertRejects } from "@std/assert";
import { describe, it } from "@std/testing/bdd";
import type { NostrEvent } from "applesauce-core/helpers";
import {
  buildHashtreeDirectoryBlobs,
  decodeHashtreeManifest,
  encodeHashtreeManifest,
  HASHTREE_LINK_BLOB,
  HASHTREE_LINK_DIR,
  type HashtreeBlobFetcher,
  resolveHashtreeDirectory,
} from "../../src/lib/hashtree.ts";
import {
  isHashtreeOnlyManifest,
  resolveManifestFiles,
  resolveManifestPathTags,
} from "../../src/lib/manifest-files.ts";
import { createSiteManifestTemplate } from "../../src/lib/manifest.ts";

function hash(n: number): string {
  return n.toString(16).padStart(2, "0").repeat(32);
}

function fetcherFor(blobs: { sha256: string; bytes: Uint8Array }[]): HashtreeBlobFetcher {
  const map = new Map(blobs.map((blob) => [blob.sha256, blob.bytes]));
  return (sha256) => Promise.resolve(map.get(sha256) ?? null);
}

function toEvent(template: ReturnType<typeof createSiteManifestTemplate>): NostrEvent {
  return { ...template, id: "e".repeat(64), pubkey: "f".repeat(64), sig: "0".repeat(128) };
}

const SITE_FILES = [
  { path: "/index.html", sha256: hash(1), size: 10 },
  { path: "/assets/app.js", sha256: hash(2), size: 20 },
  { path: "/assets/img/logo.png", sha256: hash(3), size: 30 },
  { path: "/404.html", sha256: hash(4), size: 40 },
];

describe("Hashtree decoding and traversal", () => {
  it("decodes what it encodes", () => {
    const node = {
      t: HASHTREE_LINK_DIR as 2,
      l: [
        { h: hash(1), n: "a.txt", s: 300, t: HASHTREE_LINK_BLOB as 0 },
        { h: hash(2), n: "b".repeat(40), s: 70_000, t: HASHTREE_LINK_BLOB as 0 },
      ],
    };
    assertEquals(decodeHashtreeManifest(encodeHashtreeManifest(node)), node);
  });

  it("round-trips a nested site through build and resolve", async () => {
    const built = await buildHashtreeDirectoryBlobs(SITE_FILES);
    const resolved = await resolveHashtreeDirectory(built.rootHash, fetcherFor(built.blobs));

    assertEquals(
      resolved.files.map((f) => [f.path, f.sha256, f.size]).sort(),
      SITE_FILES.map((f) => [f.path, f.sha256, f.size]).sort(),
    );
    assertEquals(
      new Set(resolved.treeBlobHashes),
      new Set(built.blobs.map((b) => b.sha256)),
    );
  });

  it("flattens t = 3 fanout nodes", async () => {
    const files = Array.from({ length: 30 }, (_, i) => ({
      path: `/dir/file-${String(i).padStart(2, "0")}.txt`,
      sha256: hash(i + 1),
      size: i,
    }));
    const built = await buildHashtreeDirectoryBlobs(files, 4);
    const resolved = await resolveHashtreeDirectory(built.rootHash, fetcherFor(built.blobs));

    assertEquals(resolved.files.length, files.length);
    assertEquals(
      resolved.files.map((f) => f.path).sort(),
      files.map((f) => f.path).sort(),
    );
    assertEquals(resolved.treeBlobHashes.length, built.blobs.length);
  });

  it("rejects manifest blobs whose hash does not match", async () => {
    const built = await buildHashtreeDirectoryBlobs(SITE_FILES);
    const tampered = built.blobs.map((blob) => ({
      sha256: blob.sha256,
      bytes: blob.sha256 === built.rootHash
        ? encodeHashtreeManifest({
          t: 2,
          l: [{ h: hash(9), n: "evil.html", s: 1, t: 0 }],
        })
        : blob.bytes,
    }));
    await assertRejects(
      () => resolveHashtreeDirectory(built.rootHash, fetcherFor(tampered)),
      Error,
      "hash mismatch",
    );
  });

  it("fails loudly when a manifest blob is unavailable", async () => {
    const built = await buildHashtreeDirectoryBlobs(SITE_FILES);
    await assertRejects(
      () => resolveHashtreeDirectory(built.rootHash, fetcherFor([])),
      Error,
      "could not be fetched",
    );
  });

  it("rejects path traversal segments in decoded entries", async () => {
    const bytes = encodeHashtreeManifest({
      t: 2,
      l: [{ h: hash(1), n: "..", s: 1, t: 0 }],
    });
    const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
    const rootHash = Array.from(digest, (b) => b.toString(16).padStart(2, "0")).join("");
    await assertRejects(
      () => resolveHashtreeDirectory(rootHash, fetcherFor([{ sha256: rootHash, bytes }])),
      Error,
      "Invalid Hashtree path segment",
    );
  });
});

describe("resolveManifestFiles", () => {
  it("uses path tags when present", async () => {
    const event = toEvent(createSiteManifestTemplate(SITE_FILES, undefined, {}));
    assertEquals(isHashtreeOnlyManifest(event), false);
    const resolved = await resolveManifestFiles(event, {
      fetchBlob: () => Promise.reject(new Error("should not fetch")),
    });
    assertEquals(resolved.source, "path");
    assertEquals(resolved.files.length, SITE_FILES.length);
  });

  it("resolves Hashtree-only manifests and exposes tree blobs for cleanup", async () => {
    const built = await buildHashtreeDirectoryBlobs(SITE_FILES);
    const event = toEvent(createSiteManifestTemplate(SITE_FILES, undefined, {
      hashtreeRoot: built.rootHash,
      omitPaths: true,
    }));
    assertEquals(isHashtreeOnlyManifest(event), true);

    const fetchBlob = fetcherFor(built.blobs);
    const resolved = await resolveManifestFiles(event, { fetchBlob });
    assertEquals(resolved.source, "hashtree");
    assertEquals(
      resolved.files.map((f) => f.path).sort(),
      SITE_FILES.map((f) => f.path).sort(),
    );

    const { pathTags, treeBlobHashes } = await resolveManifestPathTags(event, { fetchBlob });
    assertEquals(pathTags.length, SITE_FILES.length);
    assertEquals(pathTags.every((tag) => tag[0] === "path" && tag.length === 3), true);
    assertEquals(new Set(treeBlobHashes), new Set(built.blobs.map((b) => b.sha256)));
  });

  it("throws rather than returning an empty site when the tree is unreachable", async () => {
    const built = await buildHashtreeDirectoryBlobs(SITE_FILES);
    const event = toEvent(createSiteManifestTemplate(SITE_FILES, undefined, {
      hashtreeRoot: built.rootHash,
      omitPaths: true,
    }));
    await assertRejects(() => resolveManifestFiles(event, { fetchBlob: fetcherFor([]) }));
  });
});
