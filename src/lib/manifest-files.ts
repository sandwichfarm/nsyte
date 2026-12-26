/**
 * Resolves the file list of a site manifest, whether it carries flat `path`
 * tags or only a Hashtree directory root (`["x", "<sha256>", "hashtree"]`).
 */

import { colors } from "@cliffy/ansi/colors";
import type { NostrEvent } from "applesauce-core/helpers";
import { type HashtreeBlobFetcher, resolveHashtreeDirectory } from "./hashtree.ts";
import { createLogger } from "./logger.ts";
import {
  type FilePathMapping,
  getManifestFiles,
  getManifestHashtreeRef,
  getManifestServers,
  isHashtreeManifestKind,
} from "./manifest.ts";
import { getUserBlossomServers } from "./nostr.ts";

const log = createLogger("manifest-files");

const DEFAULT_BLOB_FETCH_TIMEOUT_MS = 15_000;
/** Directory manifests are small (≤174 links); refuse anything implausibly large. */
const MAX_HASHTREE_MANIFEST_BYTES = 4 * 1024 * 1024;

async function readCappedBody(response: Response, maxBytes: number): Promise<Uint8Array | null> {
  const declared = Number(response.headers.get("content-length") ?? "");
  if (Number.isFinite(declared) && declared > maxBytes) {
    await response.body?.cancel();
    return null;
  }
  if (!response.body) return new Uint8Array();
  const reader = response.body.getReader();
  const chunks: Uint8Array[] = [];
  let total = 0;
  while (true) {
    const { done, value } = await reader.read();
    if (done) break;
    total += value.length;
    if (total > maxBytes) {
      await reader.cancel();
      return null;
    }
    chunks.push(value);
  }
  const out = new Uint8Array(total);
  let offset = 0;
  for (const chunk of chunks) {
    out.set(chunk, offset);
    offset += chunk.length;
  }
  return out;
}

export interface ResolvedManifestFiles {
  /** Site files (path, sha256 and, for Hashtree manifests, size). */
  files: Array<FilePathMapping & { size?: number }>;
  /** Hashtree directory/fanout manifest blob hashes (empty for path-tag manifests). */
  treeBlobHashes: string[];
  /** Where the file list came from. */
  source: "path" | "hashtree" | "empty";
}

export interface ResolveManifestFilesOptions {
  /** Blossom servers to try first when fetching Hashtree manifest blobs. */
  servers?: string[];
  /** Whether to also consult the author's kind 10063 server list. Default true. */
  useUserServers?: boolean;
  /** Override blob fetching (tests). */
  fetchBlob?: HashtreeBlobFetcher;
  /** Per-request timeout in milliseconds. */
  timeoutMs?: number;
}

/** True when the manifest is a NIP-5A Hashtree manifest (kinds 15138/35138/5138). */
export function isHashtreeOnlyManifest(manifest: Pick<NostrEvent, "kind" | "tags">): boolean {
  return isHashtreeManifestKind(manifest.kind) && getManifestHashtreeRef(manifest) !== undefined;
}

function normalizeServer(server: string): string {
  return server.endsWith("/") ? server : `${server}/`;
}

/** Creates a fetcher that tries each Blossom server in order for a blob. */
export function createBlossomBlobFetcher(
  servers: string[],
  timeoutMs = DEFAULT_BLOB_FETCH_TIMEOUT_MS,
): HashtreeBlobFetcher {
  const unique = Array.from(new Set(servers.filter(Boolean).map(normalizeServer)));
  return async (sha256: string) => {
    for (const server of unique) {
      try {
        const response = await fetch(`${server}${sha256}`, {
          signal: AbortSignal.timeout(timeoutMs),
        });
        if (!response.ok) {
          await response.body?.cancel();
          log.debug(`Hashtree blob ${sha256} not available on ${server} (${response.status})`);
          continue;
        }
        const bytes = await readCappedBody(response, MAX_HASHTREE_MANIFEST_BYTES);
        if (bytes) return bytes;
        log.debug(`Hashtree blob ${sha256} on ${server} exceeds the manifest size limit`);
      } catch (error) {
        log.debug(`Failed to fetch Hashtree blob ${sha256} from ${server}: ${error}`);
      }
    }
    return null;
  };
}

/**
 * Returns a manifest's files. Path tags take precedence; when a manifest has
 * none but carries a Hashtree root, the directory tree is fetched from Blossom
 * (servers from options, the manifest's `server` tags and the author's server
 * list) and every manifest blob is hash-verified. Throws if a Hashtree root is
 * present but cannot be resolved, so callers never mistake it for an empty site.
 */
export async function resolveManifestFiles(
  manifest: NostrEvent,
  options: ResolveManifestFilesOptions = {},
): Promise<ResolvedManifestFiles> {
  const rootRef = getManifestHashtreeRef(manifest);
  if (rootRef) {
    let fetchBlob = options.fetchBlob;
    if (!fetchBlob) {
      const servers = [
        ...(options.servers ?? []),
        ...getManifestServers(manifest).map((url) => url.toString()),
      ];
      if (options.useUserServers !== false) {
        try {
          servers.push(...(await getUserBlossomServers(manifest.pubkey) ?? []));
        } catch (error) {
          log.debug(`Could not load user Blossom server list: ${error}`);
        }
      }
      if (servers.length === 0) {
        throw new Error(
          "Manifest uses a Hashtree root but no Blossom servers are known to fetch it from",
        );
      }
      fetchBlob = createBlossomBlobFetcher(servers, options.timeoutMs);
    }

    const resolved = await resolveHashtreeDirectory(rootRef.sha256, fetchBlob, {
      ...(rootRef.key ? { rootKey: rootRef.key } : {}),
    });
    return {
      files: resolved.files.map((file) => ({
        path: file.path,
        sha256: file.sha256,
        ...(file.key ? { key: file.key } : {}),
        size: file.size,
      })),
      treeBlobHashes: resolved.treeBlobHashes,
      source: "hashtree",
    };
  }

  const pathFiles = getManifestFiles(manifest);
  if (pathFiles.length > 0) {
    return { files: pathFiles, treeBlobHashes: [], source: "path" };
  }

  return { files: [], treeBlobHashes: [], source: "empty" };
}

/**
 * Returns `["path", path, sha256]` tuples for a manifest (synthesized from the
 * Hashtree when the manifest has no path tags) plus the Hashtree manifest blob
 * hashes, so deletion flows can remove every blob the site references.
 */
export async function resolveManifestPathTags(
  manifest: NostrEvent,
  options: ResolveManifestFilesOptions = {},
): Promise<{ pathTags: string[][]; treeBlobHashes: string[]; error?: string }> {
  const rootRef = getManifestHashtreeRef(manifest);
  if (!rootRef) {
    return { pathTags: manifest.tags.filter((tag) => tag[0] === "path"), treeBlobHashes: [] };
  }
  try {
    const resolved = await resolveManifestFiles(manifest, options);
    return {
      pathTags: resolved.files.map((file) => ["path", file.path, file.sha256]),
      treeBlobHashes: resolved.treeBlobHashes,
    };
  } catch (error) {
    // Deleting a site must not depend on its tree still being fetchable:
    // fall back to the root manifest blob and report what could not be enumerated.
    return {
      pathTags: [],
      treeBlobHashes: [rootRef.sha256],
      error: error instanceof Error ? error.message : String(error),
    };
  }
}

/** Prints a warning when a Hashtree site's files could not be enumerated for deletion. */
export function warnUnresolvedHashtree(error: string | undefined): void {
  if (!error) return;
  log.warn(`Could not resolve Hashtree file list: ${error}`);
  console.warn(
    colors.yellow(
      `⚠ Could not enumerate this site's Hashtree files (${error}).\n` +
        "  Only the root directory manifest blob will be deleted; file blobs may remain on servers.",
    ),
  );
}
