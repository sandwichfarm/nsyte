import { encodeHex } from "@std/encoding/hex";
import { type EventTemplate, type NostrEvent, relaySet } from "applesauce-core/helpers";
import { getBlossomServersFromList } from "applesauce-common/helpers";
import { isManifestHashtreeKey } from "./hashtree.ts";

// Constants for nsite manifest kinds (flat path-tag and Hashtree directory root)
export const NSITE_ROOT_SITE_KIND = 15128;
export const NSITE_NAME_SITE_KIND = 35128;
export const NSITE_SNAPSHOT_KIND = 5128;

export const NSITE_HASHTREE_ROOT_SITE_KIND = 15138;
export const NSITE_HASHTREE_NAME_SITE_KIND = 35138;
export const NSITE_HASHTREE_SNAPSHOT_KIND = 5138;

export const NSITE_ROOT_MANIFEST_KINDS = [NSITE_ROOT_SITE_KIND, NSITE_HASHTREE_ROOT_SITE_KIND];
export const NSITE_NAME_MANIFEST_KINDS = [NSITE_NAME_SITE_KIND, NSITE_HASHTREE_NAME_SITE_KIND];
export const NSITE_ALL_SITE_MANIFEST_KINDS = [
  NSITE_ROOT_SITE_KIND,
  NSITE_NAME_SITE_KIND,
  NSITE_HASHTREE_ROOT_SITE_KIND,
  NSITE_HASHTREE_NAME_SITE_KIND,
];

export function isHashtreeManifestKind(kind: number): boolean {
  return (
    kind === NSITE_HASHTREE_ROOT_SITE_KIND ||
    kind === NSITE_HASHTREE_NAME_SITE_KIND ||
    kind === NSITE_HASHTREE_SNAPSHOT_KIND
  );
}

export function isRootSiteManifestKind(kind: number): boolean {
  return kind === NSITE_ROOT_SITE_KIND || kind === NSITE_HASHTREE_ROOT_SITE_KIND;
}

export function isNamedSiteManifestKind(kind: number): boolean {
  return kind === NSITE_NAME_SITE_KIND || kind === NSITE_HASHTREE_NAME_SITE_KIND;
}

const SNAPSHOT_COPYABLE_TAGS = new Set([
  "A",
  "app",
  "description",
  "path",
  "relay",
  "server",
  "source",
  "title",
]);

/** Returns the servers from a manifest event */
export function getManifestServers(manifest: NostrEvent): URL[] {
  return getBlossomServersFromList(manifest);
}

/** Returns the relays from a manifest event */
export function getManifestRelays(manifest: NostrEvent): string[] {
  return relaySet(manifest.tags.filter((tag) => tag[0] === "relay").map((tag) => tag[1]));
}

/** Returns the title from a manifest event */
export function getManifestTitle(manifest: NostrEvent): string | undefined {
  return manifest.tags.find((tag) => tag[0] === "title")?.[1];
}

/** Returns the description from a manifest event */
export function getManifestDescription(manifest: NostrEvent): string | undefined {
  return manifest.tags.find((tag) => tag[0] === "description")?.[1];
}

/**
 * File path mapping for site manifest
 */
export interface FilePathMapping {
  path: string;
  sha256: string;
  key?: string;
  size?: number;
}

/** Minimal upload-response shape needed by manifest assembly. */
export interface ManifestUploadInput {
  success: boolean;
  file: FilePathMapping;
}

function normalizeManifestPath(path: string): string {
  return path.replace(/^\/+/, "/").toLowerCase();
}

/**
 * Resolve the configured fallback file to a scanned `FilePathMapping`. Pure:
 * callers log user-facing warnings when `fallbackPath` is set but no matching
 * file was scanned.
 */
export function findFallbackFile<T extends FilePathMapping>(
  fallbackPath: string | undefined,
  includedFiles: readonly T[],
): T | null {
  if (!fallbackPath) return null;
  const normalized = fallbackPath.startsWith("/") ? fallbackPath : `/${fallbackPath}`;
  return includedFiles.find((f) => f.path === normalized) ?? null;
}

/**
 * Build the final file→hash list that a site manifest event should contain.
 * Single source of truth shared by the real deploy path and the dry-run path,
 * so both paths always produce identical manifests for the same inputs.
 *
 * - Prefers upload-response hashes on duplicates (upload pipeline is authoritative
 *   for files that were just pushed; scanned hashes fill in files that weren't
 *   re-uploaded this run).
 * - Synthesizes the `/404.html` entry from `fallbackFile`, preferring the upload
 *   response hash when the fallback file itself was part of this upload.
 */
export function buildManifestFileMappings(
  includedFiles: readonly FilePathMapping[],
  uploadResponses: readonly ManifestUploadInput[],
  fallbackFile: FilePathMapping | null,
): FilePathMapping[] {
  const mappings = new Map<string, FilePathMapping>();

  for (const response of uploadResponses) {
    if (response.success) {
      const entry: FilePathMapping = {
        path: response.file.path,
        sha256: response.file.sha256,
      };
      if (response.file.key) entry.key = response.file.key;
      if (typeof response.file.size === "number") entry.size = response.file.size;
      mappings.set(response.file.path, entry);
    }
  }

  for (const local of includedFiles) {
    const normalized = normalizeManifestPath(local.path);
    const alreadyInMap = Array.from(mappings.keys()).some(
      (mapped) => normalizeManifestPath(mapped) === normalized,
    );
    if (!alreadyInMap) {
      const entry: FilePathMapping = { path: local.path, sha256: local.sha256 };
      if (local.key) entry.key = local.key;
      if (typeof local.size === "number") entry.size = local.size;
      mappings.set(local.path, entry);
    }
  }

  if (fallbackFile) {
    const normalizedFallback = normalizeManifestPath(fallbackFile.path);
    const fallbackUpload = uploadResponses.find(
      (r) => r.success && normalizeManifestPath(r.file.path) === normalizedFallback,
    );
    const fallbackHash = fallbackUpload?.file.sha256 ?? fallbackFile.sha256;
    const fallbackKey = fallbackUpload?.file.key ?? fallbackFile.key;
    const fallbackSize = fallbackUpload?.file.size ?? fallbackFile.size;
    if (fallbackHash) {
      const entry: FilePathMapping = { path: "/404.html", sha256: fallbackHash };
      if (fallbackKey) entry.key = fallbackKey;
      if (typeof fallbackSize === "number") entry.size = fallbackSize;
      mappings.set("/404.html", entry);
    }
  }

  return Array.from(mappings.values());
}

/** Returns the named-site identifier from a manifest event */
export function getManifestIdentifier(manifest: NostrEvent): string | undefined {
  return manifest.tags.find((tag) => tag[0] === "d")?.[1];
}

/** Returns the first uppercase lineage tag from a manifest event */
export function getManifestLineageOrigin(manifest: NostrEvent): string | undefined {
  return manifest.tags.find((tag) => tag[0] === "A")?.[1];
}

/** Returns the aggregate x tag value if present */
export function getManifestAggregateHash(manifest: NostrEvent): string | undefined {
  return manifest.tags.find((tag) => tag[0] === "x" && tag[2] === "aggregate")?.[1];
}

export interface HashtreeRootRef {
  sha256: string;
  key?: string;
}

/**
 * Returns the Hashtree directory root hash (and optional root decryption key)
 * for a NIP-5A Hashtree manifest (kinds 15138 / 35138 / 5138), or undefined.
 */
export function getManifestHashtreeRef(
  manifest: Pick<NostrEvent, "kind" | "tags">,
): HashtreeRootRef | undefined {
  if (!isHashtreeManifestKind(manifest.kind)) return undefined;
  const roots = manifest.tags.filter((t) => t[0] === "x");
  const keys = manifest.tags.filter((t) => t[0] === "key");
  if (roots.length !== 1) return undefined;
  const hash = roots[0][1];
  if (!hash || !/^[0-9a-f]{64}$/.test(hash)) return undefined;
  if (keys.length === 0) return { sha256: hash };
  if (keys.length !== 1 || !isManifestHashtreeKey(keys[0][1])) return undefined;
  return { sha256: hash, key: keys[0][1] };
}

/** Returns the Hashtree directory root hash if present. */
export function getManifestHashtreeRoot(
  manifest: Pick<NostrEvent, "tags"> & { kind?: number },
): string | undefined {
  if (typeof manifest.kind === "number" && isHashtreeManifestKind(manifest.kind)) {
    return getManifestHashtreeRef(manifest as Pick<NostrEvent, "kind" | "tags">)?.sha256;
  }
  const tag = manifest.tags.find((t) => t[0] === "x" && t[2] === "hashtree");
  const hash = tag?.[1];
  return hash && /^[0-9a-f]{64}$/.test(hash) ? hash : undefined;
}

/** Builds the canonical address string for a root or named site manifest */
export function buildSiteAddress(manifest: Pick<NostrEvent, "kind" | "pubkey" | "tags">): string {
  if (isRootSiteManifestKind(manifest.kind)) {
    return `${manifest.kind}:${manifest.pubkey}:`;
  }

  if (!isNamedSiteManifestKind(manifest.kind)) {
    throw new Error(`Unsupported manifest kind for site address: ${manifest.kind}`);
  }

  const identifier = getManifestIdentifier(manifest as NostrEvent);
  if (!identifier) {
    throw new Error("Named site manifest is missing d tag");
  }

  return `${manifest.kind}:${manifest.pubkey}:${identifier}`;
}

/**
 * Computes the NIP-5A aggregate hash using only raw path tags.
 * The hash is the sha256 of sorted `<sha256> <absolute-path>\n` lines.
 */
export async function computeManifestAggregateHash(
  manifest: Pick<NostrEvent, "tags">,
): Promise<string> {
  const lines = manifest.tags
    .filter((tag) => tag[0] === "path")
    .map((tag) => {
      const path = tag[1];
      const sha256 = tag[2];
      if (!path || !sha256) {
        throw new Error("Manifest contains an invalid path tag");
      }

      return `${sha256} ${path}\n`;
    })
    .sort();

  if (lines.length === 0) {
    throw new Error("Manifest must include at least one path tag");
  }

  const data = new TextEncoder().encode(lines.join(""));
  const digest = await crypto.subtle.digest("SHA-256", data);
  return encodeHex(new Uint8Array(digest));
}

/**
 * Returns the aggregate x tag for a manifest, computing it from path tags when absent.
 * Rejects manifests that include multiple aggregate x tags.
 */
export async function getOrComputeManifestAggregateTag(
  manifest: Pick<NostrEvent, "tags"> & { kind?: number },
): Promise<["x", string, "aggregate"] | ["x", string]> {
  if (typeof manifest.kind === "number" && isHashtreeManifestKind(manifest.kind)) {
    const ref = getManifestHashtreeRef(manifest as Pick<NostrEvent, "kind" | "tags">);
    if (!ref) {
      throw new Error("Hashtree manifest is missing a valid root x tag");
    }
    return ["x", ref.sha256];
  }

  const aggregateTags = manifest.tags.filter((tag) => tag[0] === "x" && tag[2] === "aggregate");

  if (aggregateTags.length > 1) {
    throw new Error("Manifest contains multiple aggregate x tags");
  }

  if (aggregateTags.length === 1) {
    const hash = aggregateTags[0][1];
    if (!hash) {
      throw new Error("Manifest aggregate x tag is missing a hash value");
    }

    return ["x", hash, "aggregate"];
  }

  return ["x", await computeManifestAggregateHash(manifest), "aggregate"];
}

/**
 * Caller-supplied descriptive tags for a snapshot, replacing the values inherited
 * from the source manifest. An empty string drops the inherited tag entirely.
 * Verifiable data (the aggregate hash and the file set) is never overridable.
 */
export interface SnapshotTagOverrides {
  title?: string;
  description?: string;
}

const SNAPSHOT_OVERRIDABLE_TAGS = ["title", "description"] as const;

/**
 * Builds a snapshot event template from an existing root or named site manifest.
 * Descriptive tags are copied from the source manifest unless `overrides` supplies
 * its own values.
 */
export async function createSnapshotTemplate(
  sourceManifest: NostrEvent,
  createdAt?: number,
  overrides: SnapshotTagOverrides = {},
): Promise<EventTemplate> {
  if (
    !isRootSiteManifestKind(sourceManifest.kind) &&
    !isNamedSiteManifestKind(sourceManifest.kind)
  ) {
    throw new Error(`Snapshots can only be created from root or named site manifests`);
  }

  const isHashtree = isHashtreeManifestKind(sourceManifest.kind);
  const tags: string[][] = [];
  tags.push(["a", buildSiteAddress(sourceManifest)]);

  const originTag = sourceManifest.tags.find((tag) => tag[0] === "A");
  if (originTag) {
    tags.push([...originTag]);
  }

  const overridden = new Map<string, string>();
  for (const name of SNAPSHOT_OVERRIDABLE_TAGS) {
    const value = overrides[name];
    if (value !== undefined) {
      overridden.set(name, value);
    }
  }
  const applied = new Set<string>();

  for (const tag of sourceManifest.tags) {
    if (!SNAPSHOT_COPYABLE_TAGS.has(tag[0]) || tag[0] === "A") {
      continue;
    }

    if (tag[0] === "x" || (isHashtree && tag[0] === "path")) {
      continue;
    }

    const override = overridden.get(tag[0]);
    if (override !== undefined) {
      // Replace the inherited tag in place, at most once.
      if (applied.has(tag[0])) continue;
      applied.add(tag[0]);
      if (override !== "") {
        tags.push([tag[0], override]);
      }
      continue;
    }

    tags.push([...tag]);
  }

  for (const [name, value] of overridden) {
    if (applied.has(name) || value === "") continue;
    tags.push([name, value]);
  }

  tags.push(await getOrComputeManifestAggregateTag(sourceManifest));
  if (isHashtree) {
    const ref = getManifestHashtreeRef(sourceManifest);
    if (ref?.key) {
      tags.push(["key", ref.key]);
    }
  }
  tags.push(["client", "nsyte"]);

  return {
    kind: isHashtree ? NSITE_HASHTREE_SNAPSHOT_KIND : NSITE_SNAPSHOT_KIND,
    created_at: createdAt ?? Math.floor(Date.now() / 1000),
    tags,
    content: "",
  };
}

/** Returns the files from a manifest event */
export function getManifestFiles(manifest: NostrEvent): FilePathMapping[] {
  if (isHashtreeManifestKind(manifest.kind)) return [];
  return manifest.tags.filter((tag) => tag[0] === "path").map((tag) => ({
    path: tag[1],
    sha256: tag[2],
  }));
}

/**
 * Create a site manifest event (NIP-5A)
 * @param files - Array of file path mappings (path -> sha256)
 * @param identifier - Optional site identifier for named sites (kind 35128 / 35138). If not provided, creates root site (kind 15128 / 15138)
 * @param metadata - Optional metadata (title, description, servers, relays, hashtreeRoot, hashtreeKey)
 */
export function createSiteManifestTemplate(
  files: FilePathMapping[],
  identifier?: string,
  metadata?: {
    title?: string;
    description?: string;
    servers?: string[];
    relays?: string[];
    source?: string;
    hashtreeRoot?: string;
    hashtreeKey?: string;
    omitPaths?: boolean;
  },
  createdAt?: number,
): EventTemplate {
  const tags: string[][] = [];
  const isHashtree = Boolean(metadata?.hashtreeRoot);

  // Add d tag for named sites (kind 35128 / 35138)
  if (identifier) {
    tags.push(["d", identifier]);
  }

  if (isHashtree) {
    tags.push(["x", metadata!.hashtreeRoot!]);
    if (metadata?.hashtreeKey) {
      if (!isManifestHashtreeKey(metadata.hashtreeKey)) {
        throw new Error("Hashtree manifest root key must use an uncompressed suite (01 or 02)");
      }
      tags.push(["key", metadata.hashtreeKey]);
    }
  } else {
    for (const file of files) {
      const normalizedPath = file.path.startsWith("/") ? file.path : `/${file.path}`;
      tags.push(["path", normalizedPath, file.sha256]);
    }
  }

  // Add optional server tags
  if (metadata?.servers && metadata.servers.length > 0) {
    for (const server of metadata.servers) {
      tags.push(["server", server]);
    }
  }

  // Add optional relay tags
  if (metadata?.relays && metadata.relays.length > 0) {
    for (const relay of metadata.relays) {
      tags.push(["relay", relay]);
    }
  }

  // Add optional title and description
  if (metadata?.title) {
    tags.push(["title", metadata.title]);
  }
  if (metadata?.description) {
    tags.push(["description", metadata.description]);
  }

  // Add optional source tag (repository URL)
  if (metadata?.source) {
    tags.push(["source", metadata.source]);
  }

  tags.push(["client", "nsyte"]);

  const kind = isHashtree
    ? (identifier ? NSITE_HASHTREE_NAME_SITE_KIND : NSITE_HASHTREE_ROOT_SITE_KIND)
    : (identifier ? NSITE_NAME_SITE_KIND : NSITE_ROOT_SITE_KIND);

  return {
    kind,
    created_at: createdAt ?? Math.floor(Date.now() / 1000),
    tags,
    content: "",
  };
}

/**
 * Normalize a site path the way `put`, `get` and `delete <path>` compare them:
 * backslashes become slashes, a leading slash is added and repeated slashes collapse.
 */
export function normalizeSitePath(path: string): string {
  const normalized = path.trim().replace(/\\+/g, "/");
  const withLeadingSlash = normalized.startsWith("/") ? normalized : `/${normalized}`;
  return withLeadingSlash.replace(/\/+/g, "/");
}

/** Result of planning the removal of paths from a site manifest. */
export interface ManifestPathRemovalPlan {
  /** Path tags that will be removed, in manifest order */
  removedPathTags: string[][];
  /** Path tags that stay in the manifest, in manifest order */
  remainingPathTags: string[][];
  /** Requested paths (as given) that matched no path tag */
  missingPaths: string[];
}

/**
 * Work out which `path` tags a set of requested paths removes. Each requested path is
 * normalized with {@link normalizeSitePath}; a path ending in `/` removes every file under
 * that directory. Pure: does not throw for missing paths, it reports them.
 */
export function planManifestPathRemoval(
  manifest: Pick<NostrEvent, "tags">,
  paths: string[],
): ManifestPathRemovalPlan {
  const requests = paths.map((original) => {
    const normalized = normalizeSitePath(original);
    const isDirectory = normalized.endsWith("/");
    if (isDirectory && normalized === "/") {
      throw new Error(
        "Refusing to remove '/' (every file). Run 'nsyte delete' without paths to delete the whole site.",
      );
    }
    return { original, normalized, isDirectory, matched: false };
  });

  const removedPathTags: string[][] = [];
  const remainingPathTags: string[][] = [];

  for (const tag of manifest.tags) {
    if (tag[0] !== "path") continue;
    const tagPath = normalizeSitePath(tag[1] ?? "");
    let removed = false;
    for (const request of requests) {
      const matches = request.isDirectory
        ? tagPath.startsWith(request.normalized)
        : tagPath === request.normalized;
      if (matches) {
        request.matched = true;
        removed = true;
      }
    }
    (removed ? removedPathTags : remainingPathTags).push(tag);
  }

  return {
    removedPathTags,
    remainingPathTags,
    missingPaths: requests.filter((request) => !request.matched).map((request) => request.original),
  };
}

/**
 * Build a replacement manifest template with the given paths removed. Keeps kind, content and
 * every other tag; an aggregate `x` tag is recomputed (or dropped when no paths remain) so it
 * stays valid. Throws, listing them, if any requested path is not in the manifest.
 */
export async function buildManifestWithoutPathsTemplate(
  manifest: Pick<NostrEvent, "kind" | "pubkey" | "content" | "tags">,
  paths: string[],
  createdAt?: number,
): Promise<{ template: EventTemplate & { pubkey: string }; plan: ManifestPathRemovalPlan }> {
  const plan = planManifestPathRemoval(manifest, paths);
  if (plan.missingPaths.length > 0) {
    throw new Error(
      `Path(s) not found in the site manifest: ${
        plan.missingPaths.map((path) => normalizeSitePath(path)).join(", ")
      }`,
    );
  }

  const removed = new Set(plan.removedPathTags);
  let tags = manifest.tags.filter((tag) => !removed.has(tag));

  const hasAggregate = tags.some((tag) => tag[0] === "x" && tag[2] === "aggregate");
  if (hasAggregate) {
    tags = tags.filter((tag) => !(tag[0] === "x" && tag[2] === "aggregate"));
    if (plan.remainingPathTags.length > 0) {
      tags.push(["x", await computeManifestAggregateHash({ tags }), "aggregate"]);
    }
  }

  return {
    template: {
      kind: manifest.kind,
      pubkey: manifest.pubkey,
      created_at: createdAt ?? Math.floor(Date.now() / 1000),
      content: manifest.content,
      tags,
    },
    plan,
  };
}

/**
 * Blob hashes referenced by the removed path tags that no remaining path tag still uses.
 * Only these are safe to delete from Blossom servers.
 */
export function selectUnreferencedBlobHashes(
  removedPathTags: string[][],
  remainingPathTags: string[][],
): string[] {
  const stillReferenced = new Set(
    remainingPathTags.map((tag) => tag[2]).filter((hash): hash is string => Boolean(hash)),
  );
  const result = new Set<string>();
  for (const tag of removedPathTags) {
    const hash = tag[2];
    if (hash && !stillReferenced.has(hash)) result.add(hash);
  }
  return Array.from(result);
}
