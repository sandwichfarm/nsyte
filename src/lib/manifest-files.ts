/**
 * Resolves the file list of a site manifest, whether it carries flat `path`
 * tags or only a Hashtree directory root (`["x", "<sha256>", "hashtree"]`).
 */

import type { NostrEvent } from "applesauce-core/helpers";
import { type HashtreeBlobFetcher, resolveHashtreeDirectory } from "./hashtree.ts";
import { createLogger } from "./logger.ts";
import {
  type FilePathMapping,
  getManifestFiles,
  getManifestHashtreeRoot,
  getManifestServers,
} from "./manifest.ts";
import { getUserBlossomServers } from "./nostr.ts";

const log = createLogger("manifest-files");

const DEFAULT_BLOB_FETCH_TIMEOUT_MS = 15_000;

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

/** True when the manifest has no `path` tags but does carry a Hashtree root. */
export function isHashtreeOnlyManifest(manifest: Pick<NostrEvent, "tags">): boolean {
  return !manifest.tags.some((tag) => tag[0] === "path") &&
    getManifestHashtreeRoot(manifest) !== undefined;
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
        return new Uint8Array(await response.arrayBuffer());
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
  const pathFiles = getManifestFiles(manifest);
  if (pathFiles.length > 0) {
    return { files: pathFiles, treeBlobHashes: [], source: "path" };
  }

  const rootHash = getManifestHashtreeRoot(manifest);
  if (!rootHash) {
    return { files: [], treeBlobHashes: [], source: "empty" };
  }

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

  const resolved = await resolveHashtreeDirectory(rootHash, fetchBlob);
  return {
    files: resolved.files.map((file) => ({
      path: file.path,
      sha256: file.sha256,
      size: file.size,
    })),
    treeBlobHashes: resolved.treeBlobHashes,
    source: "hashtree",
  };
}

/**
 * Returns `["path", path, sha256]` tuples for a manifest (synthesized from the
 * Hashtree when the manifest has no path tags) plus the Hashtree manifest blob
 * hashes, so deletion flows can remove every blob the site references.
 */
export async function resolveManifestPathTags(
  manifest: NostrEvent,
  options: ResolveManifestFilesOptions = {},
): Promise<{ pathTags: string[][]; treeBlobHashes: string[] }> {
  const pathTags = manifest.tags.filter((tag) => tag[0] === "path");
  if (pathTags.length > 0 || !getManifestHashtreeRoot(manifest)) {
    return { pathTags, treeBlobHashes: [] };
  }
  const resolved = await resolveManifestFiles(manifest, options);
  return {
    pathTags: resolved.files.map((file) => ["path", file.path, file.sha256]),
    treeBlobHashes: resolved.treeBlobHashes,
  };
}
