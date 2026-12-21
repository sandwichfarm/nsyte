import { encodeHex } from "@std/encoding/hex";
import { type EventTemplate, type NostrEvent, relaySet } from "applesauce-core/helpers";
import { getBlossomServersFromList } from "applesauce-common/helpers";

// Constants for nsite nsite manifest kinds
export const NSITE_ROOT_SITE_KIND = 15128;
export const NSITE_NAME_SITE_KIND = 35128;
export const NSITE_SNAPSHOT_KIND = 5128;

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
    const fallbackSize = fallbackUpload?.file.size ?? fallbackFile.size;
    if (fallbackHash) {
      const entry: FilePathMapping = { path: "/404.html", sha256: fallbackHash };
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

/** Returns the Hashtree directory root hash if present (`["x", "<sha256>", "hashtree"]`) */
export function getManifestHashtreeRoot(
  manifest: Pick<NostrEvent, "tags">,
): string | undefined {
  const tag = manifest.tags.find((t) => t[0] === "x" && t[2] === "hashtree");
  const hash = tag?.[1];
  return hash && /^[0-9a-f]{64}$/.test(hash) ? hash : undefined;
}

/** Builds the canonical address string for a root or named site manifest */
export function buildSiteAddress(manifest: Pick<NostrEvent, "kind" | "pubkey" | "tags">): string {
  if (manifest.kind === NSITE_ROOT_SITE_KIND) {
    return `${NSITE_ROOT_SITE_KIND}:${manifest.pubkey}:`;
  }

  if (manifest.kind !== NSITE_NAME_SITE_KIND) {
    throw new Error(`Unsupported manifest kind for site address: ${manifest.kind}`);
  }

  const identifier = getManifestIdentifier(manifest as NostrEvent);
  if (!identifier) {
    throw new Error("Named site manifest is missing d tag");
  }

  return `${NSITE_NAME_SITE_KIND}:${manifest.pubkey}:${identifier}`;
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
  manifest: Pick<NostrEvent, "tags">,
): Promise<["x", string, "aggregate"] | ["x", string, "hashtree"]> {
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

  const hasPathTags = manifest.tags.some((tag) => tag[0] === "path");
  if (!hasPathTags) {
    const hashtreeTags = manifest.tags.filter((tag) => tag[0] === "x" && tag[2] === "hashtree");
    if (hashtreeTags.length > 1) {
      throw new Error("Manifest contains multiple hashtree x tags");
    }
    if (hashtreeTags.length === 1) {
      const rootHash = getManifestHashtreeRoot(manifest);
      if (!rootHash) {
        throw new Error("Manifest hashtree x tag has an invalid hash value");
      }
      return ["x", rootHash, "hashtree"];
    }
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
    sourceManifest.kind !== NSITE_ROOT_SITE_KIND && sourceManifest.kind !== NSITE_NAME_SITE_KIND
  ) {
    throw new Error(`Snapshots can only be created from root or named site manifests`);
  }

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

    if (tag[0] === "x") {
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
  const hashtreeRoot = getManifestHashtreeRoot(sourceManifest);
  if (
    hashtreeRoot &&
    !tags.some((tag) => tag[0] === "x" && tag[2] === "hashtree")
  ) {
    tags.push(["x", hashtreeRoot, "hashtree"]);
  }
  tags.push(["client", "nsyte"]);

  return {
    kind: NSITE_SNAPSHOT_KIND,
    created_at: createdAt ?? Math.floor(Date.now() / 1000),
    tags,
    content: "",
  };
}

/** Returns the files from a manifest event */
export function getManifestFiles(manifest: NostrEvent): FilePathMapping[] {
  return manifest.tags.filter((tag) => tag[0] === "path").map((tag) => ({
    path: tag[1],
    sha256: tag[2],
  }));
}

/**
 * Create a site manifest event (NIP-XX)
 * @param signer - Signer for the event
 * @param pubkey - Public key of the site owner
 * @param files - Array of file path mappings (path -> sha256)
 * @param identifier - Optional site identifier for named sites (kind 35128). If not provided, creates root site (kind 15128)
 * @param metadata - Optional metadata (title, description, servers, relays)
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
    omitPaths?: boolean;
  },
  createdAt?: number,
): EventTemplate {
  const tags: string[][] = [];

  // Add d tag for named sites (kind 35128)
  if (identifier) {
    tags.push(["d", identifier]);
  }

  // Add path tags unless publishing a Hashtree-only manifest
  if (!(metadata?.omitPaths && metadata?.hashtreeRoot)) {
    for (const file of files) {
      const normalizedPath = file.path.startsWith("/") ? file.path : `/${file.path}`;
      tags.push(["path", normalizedPath, file.sha256]);
    }
  }

  if (metadata?.hashtreeRoot) {
    tags.push(["x", metadata.hashtreeRoot, "hashtree"]);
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

  // Use kind 35128 for named sites, 15128 for root site
  const kind = identifier ? NSITE_NAME_SITE_KIND : NSITE_ROOT_SITE_KIND;

  return {
    kind,
    created_at: createdAt ?? Math.floor(Date.now() / 1000),
    tags,
    content: "",
  };
}
