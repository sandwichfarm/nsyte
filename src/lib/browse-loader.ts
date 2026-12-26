import { type Filter, getSeenRelays, type NostrEvent, relaySet } from "applesauce-core/helpers";
import { renderLoadingScreen } from "../ui/browse/renderer.ts";
import { blossomUrl } from "./blossom.ts";
import { createLogger } from "./logger.ts";
import {
  type FilePathMapping,
  getManifestFiles,
  getManifestTitle,
  isNamedSiteManifestKind,
  isRootSiteManifestKind,
  NSITE_ALL_SITE_MANIFEST_KINDS,
  NSITE_NAME_MANIFEST_KINDS,
  NSITE_ROOT_MANIFEST_KINDS,
} from "./manifest.ts";
import { resolveManifestFiles } from "./manifest-files.ts";
import type { FileEntryWithSources } from "./nostr.ts";
import { fetchServerListEvents, getUserOutboxes, syncEvents } from "./nostr.ts";
import { extractServersFromEvent, extractServersFromManifestEvents } from "./utils.ts";

const log = createLogger("browse-loader");

/**
 * Represents a site (root or named) for browsing
 */
export interface SiteInfo {
  event: NostrEvent;
  type: "root" | "named";
  identifier?: string;
  title?: string;
  fileCount: number;
}

// Simple circuit breaker to avoid hammering consistently failing servers
const serverFailureCount = new Map<string, number>();
const MAX_FAILURES_BEFORE_SKIP = 3;

function shouldSkipServer(server: string): boolean {
  const failures = serverFailureCount.get(server) || 0;
  return failures >= MAX_FAILURES_BEFORE_SKIP;
}

function recordServerFailure(server: string): void {
  const current = serverFailureCount.get(server) || 0;
  serverFailureCount.set(server, current + 1);
}

function recordServerSuccess(server: string): void {
  // Reset failure count on success
  serverFailureCount.delete(server);
}

/**
 * Fetch all sites (root + named) for a pubkey
 */
export async function fetchAllSites(
  relays: string[],
  pubkey: string,
): Promise<SiteInfo[]> {
  renderLoadingScreen("Discovering user relays...", "Fetching kind 10002");
  const mergedRelays = relaySet(relays, await getUserOutboxes(pubkey));

  renderLoadingScreen("Fetching sites...", `Querying ${mergedRelays.length} relays`);

  let events: NostrEvent[] = [];

  try {
    events = await syncEvents(mergedRelays, {
      kinds: NSITE_ALL_SITE_MANIFEST_KINDS,
      authors: [pubkey],
    });
  } catch (error) {
    log.debug(`Error fetching sites: ${error}`);
  }

  if (events.length === 0) {
    return [];
  }

  renderLoadingScreen("Processing sites...", `${events.length} manifest events found`);

  // Group sites: keep latest root site and latest of each named site
  const sites: SiteInfo[] = [];
  let latestRootSite: NostrEvent | null = null;
  const namedSitesMap = new Map<string, NostrEvent>();

  for (const event of events) {
    if (isRootSiteManifestKind(event.kind)) {
      if (
        !latestRootSite ||
        event.created_at > latestRootSite.created_at ||
        (event.created_at === latestRootSite.created_at && event.id < latestRootSite.id)
      ) {
        latestRootSite = event;
      }
    } else if (isNamedSiteManifestKind(event.kind)) {
      const identifier = event.tags.find((tag) => tag[0] === "d")?.[1];
      if (identifier) {
        const existing = namedSitesMap.get(identifier);
        if (
          !existing ||
          event.created_at > existing.created_at ||
          (event.created_at === existing.created_at && event.id < existing.id)
        ) {
          namedSitesMap.set(identifier, event);
        }
      }
    }
  }

  // Add root site if exists
  if (latestRootSite) {
    const files = getManifestFiles(latestRootSite);
    sites.push({
      event: latestRootSite,
      type: "root",
      title: getManifestTitle(latestRootSite) || "Root Site",
      fileCount: files.length,
    });
  }

  // Add named sites
  for (const [identifier, event] of namedSitesMap.entries()) {
    const files = getManifestFiles(event);
    sites.push({
      event,
      type: "named",
      identifier,
      title: getManifestTitle(event) || identifier,
      fileCount: files.length,
    });
  }

  return sites;
}

export async function listRemoteFilesWithProgress(
  relays: string[],
  pubkey: string,
  checkBlossomServers = true,
  siteIdentifier?: string | null, // null = root site, undefined = all sites, string = specific named site
): Promise<FileEntryWithSources[]> {
  // First, fetch kind 10002 to get user's preferred relays
  renderLoadingScreen("Discovering user relays...", "Fetching kind 10002");
  const mergedRelays = relaySet(relays, await getUserOutboxes(pubkey));

  const eventMap = new Map<string, { event: NostrEvent; foundOnRelays: Set<string> }>();
  const filter: Filter = { authors: [pubkey] };
  if (siteIdentifier === null) {
    filter.kinds = NSITE_ROOT_MANIFEST_KINDS;
  } else if (siteIdentifier === undefined) {
    filter.kinds = NSITE_ALL_SITE_MANIFEST_KINDS;
  } else {
    filter.kinds = NSITE_NAME_MANIFEST_KINDS;
    filter["#d"] = [siteIdentifier];
  }

  const events = await syncEvents(mergedRelays, filter, (status) => {
    const completed = Object.values(status.relays).filter((relay) =>
      ["complete", "incomplete", "error", "skipped"].includes(relay.state)
    ).length;
    renderLoadingScreen(
      "Loading files from relays...",
      `${completed} / ${mergedRelays.length} relays • ${status.loaded} events loaded`,
    );
  });
  for (const event of events) {
    eventMap.set(event.id, { event, foundOnRelays: new Set(getSeenRelays(event) ?? []) });
  }

  if (eventMap.size === 0) {
    log.warn(`No site manifest events found for user ${pubkey} from any relays`);
    return [];
  }

  renderLoadingScreen("Processing files...", `${eventMap.size} manifest events`);

  const fileEntries: FileEntryWithSources[] = [];
  const now = Math.floor(Date.now() / 1000);

  // Parse path tags from each manifest event
  for (const [eventId, { event, foundOnRelays }] of eventMap) {
    // Resolve files from path tags, or from the Hashtree root for Hashtree-only manifests
    let manifestFiles: FilePathMapping[];
    try {
      manifestFiles = (await resolveManifestFiles(event)).files;
    } catch (error) {
      log.warn(`Could not resolve Hashtree files for manifest ${eventId}: ${error}`);
      continue;
    }

    for (const { path, sha256 } of manifestFiles) {
      if (path && sha256) {
        fileEntries.push({
          path,
          sha256,
          eventId,
          event,
          foundOnRelays: Array.from(foundOnRelays),
          availableOnServers: [], // Will be populated with actual availability check
        });
      }
    }
  }

  renderLoadingScreen("Deduplicating files...", `${fileEntries.length} files`);

  // Deduplicate by path, keeping the newest manifest event version
  const uniqueFiles = fileEntries.reduce((acc, current) => {
    const existingIndex = acc.findIndex((file) => file.path === current.path);
    const currentTs = Math.min(current.event?.created_at ?? 0, now);

    if (existingIndex === -1) {
      return [...acc, current];
    } else {
      const existing = acc[existingIndex];

      const existingTs = Math.min(existing.event?.created_at ?? 0, now);

      // Keep the most recent manifest version
      if (existingTs < currentTs) {
        acc[existingIndex] = current;
      } else {
        // Merge relay sources if same timestamp
        const mergedRelays = new Set([...existing.foundOnRelays, ...current.foundOnRelays]);
        existing.foundOnRelays = Array.from(mergedRelays);
      }

      return acc;
    }
  }, [] as FileEntryWithSources[]);

  log.info(
    `Found ${uniqueFiles.length} unique remote files for user ${pubkey} from ${eventMap.size} manifest event(s)`,
  );

  // Extract servers from manifest events first (per NIP-XX spec)
  renderLoadingScreen("Extracting server list...", "Loading server preferences");
  let userServers: string[] = [];

  // Get all manifest events sorted by created_at (most recent first)
  const manifestEvents = Array.from(eventMap.values())
    .map((entry) => entry.event)
    .sort((a, b) => b.created_at - a.created_at);

  // Extract servers from manifest events (prioritized per NIP-XX)
  userServers = extractServersFromManifestEvents(manifestEvents);
  if (userServers.length > 0) {
    log.debug(`Found ${userServers.length} blossom servers in manifest event(s)`);
  }

  // Fall back to kind 10063 server list event if no servers found in manifests
  if (userServers.length === 0) {
    try {
      const serverListEvents = await fetchServerListEvents(mergedRelays, pubkey);
      if (serverListEvents.length > 0) {
        // Get the most recent server list event
        const latestEvent = serverListEvents[0];
        userServers = extractServersFromEvent(latestEvent);
        log.debug(`Found ${userServers.length} blossom servers in user's server list (kind 10063)`);
      }
    } catch (error) {
      log.debug(`Failed to fetch server list: ${error}`);
    }
  }

  // Check blossom server availability if requested
  if (checkBlossomServers && uniqueFiles.length > 0 && userServers.length > 0) {
    renderLoadingScreen("Checking blossom servers...", `0 / ${uniqueFiles.length} files`);

    let filesChecked = 0;
    const checkPromises = uniqueFiles.map(async (file) => {
      const availableServers = await checkBlossomServersForFile(file.sha256, userServers);
      file.availableOnServers = availableServers;

      filesChecked++;
      if (filesChecked % 10 === 0 || filesChecked === uniqueFiles.length) {
        renderLoadingScreen(
          "Checking blossom servers...",
          `${filesChecked} / ${uniqueFiles.length} files`,
        );
      }
    });

    // Process in smaller batches to avoid overwhelming servers
    const batchSize = 5; // Reduced from 20 to 5 for better server friendliness
    for (let i = 0; i < checkPromises.length; i += batchSize) {
      await Promise.all(checkPromises.slice(i, i + batchSize));

      // Add a small delay between batches to be extra server-friendly
      if (i + batchSize < checkPromises.length) {
        await new Promise((resolve) => setTimeout(resolve, 500));
      }
    }
  } else if (checkBlossomServers && userServers.length === 0) {
    log.info("No blossom servers found in user's server list");
  } else if (!checkBlossomServers) {
    log.debug("Blossom server checking disabled, will check in background");
  }

  return uniqueFiles.sort((a, b) => a.path.localeCompare(b.path));
}

/**
 * Check blossom server availability for all files (async)
 */
export async function checkBlossomServersForFiles(
  relays: string[],
  pubkey: string,
  files: FileEntryWithSources[],
  onProgress?: (checkedCount: number, totalCount: number) => void,
  userServers?: string[],
  manifestEvents?: NostrEvent[],
): Promise<void> {
  // Use provided server list or fetch it
  let servers: string[] = userServers || [];

  if (!userServers) {
    // First, try to extract servers from manifest events (prioritized per NIP-XX)
    if (manifestEvents && manifestEvents.length > 0) {
      const sortedManifestEvents = [...manifestEvents].sort((a, b) => b.created_at - a.created_at);
      servers = extractServersFromManifestEvents(sortedManifestEvents);
      if (servers.length > 0) {
        log.debug(`Found ${servers.length} blossom servers in manifest event(s)`);
      }
    }

    // Fall back to kind 10063 server list event if no servers found in manifests
    if (servers.length === 0) {
      try {
        const serverListEvents = await fetchServerListEvents(relays, pubkey);
        if (serverListEvents.length > 0) {
          // Get the most recent server list event
          const latestEvent = serverListEvents[0];
          servers = extractServersFromEvent(latestEvent);
          log.debug(`Found ${servers.length} blossom servers in user's server list (kind 10063)`);
        }
      } catch (error) {
        log.debug(`Failed to fetch server list: ${error}`);
      }
    }
  }

  if (servers.length === 0) {
    log.info("No blossom servers found in user's server list");
    return;
  }

  let filesChecked = 0;
  const checkPromises = files.map(async (file) => {
    const availableServers = await checkBlossomServersForFile(file.sha256, servers);
    file.availableOnServers = availableServers;

    filesChecked++;
    if (onProgress) {
      onProgress(filesChecked, files.length);
    }
  });

  // Process in smaller batches to avoid overwhelming servers
  const batchSize = 5; // Reduced from 20 to 5 for better server friendliness
  for (let i = 0; i < checkPromises.length; i += batchSize) {
    await Promise.all(checkPromises.slice(i, i + batchSize));

    // Add a small delay between batches to be extra server-friendly
    if (i + batchSize < checkPromises.length) {
      await new Promise((resolve) => setTimeout(resolve, 500));
    }
  }
}

/**
 * Check which blossom servers actually have a file with retry logic
 */
export async function checkBlossomServersForFile(
  sha256: string,
  servers: string[],
): Promise<string[]> {
  if (servers.length === 0) return [];

  const availableServers: string[] = [];

  // Process servers with limited concurrency to avoid overwhelming them
  const concurrencyLimit = 3; // Max 3 concurrent checks per file
  const checkPromises = servers.map(async (server) => {
    const result = await checkSingleServer(server, sha256);
    if (result) {
      availableServers.push(server);
    }
  });

  // Process in smaller batches to control concurrency
  for (let i = 0; i < checkPromises.length; i += concurrencyLimit) {
    await Promise.all(checkPromises.slice(i, i + concurrencyLimit));
  }

  return availableServers;
}

/**
 * Check a single server with retry logic and exponential backoff
 */
async function checkSingleServer(
  server: string,
  sha256: string,
  maxRetries: number = 2,
): Promise<boolean> {
  // Skip servers that have failed too many times
  if (shouldSkipServer(server)) {
    log.debug(`Skipping server ${server} due to too many previous failures`);
    return false;
  }

  for (let attempt = 0; attempt <= maxRetries; attempt++) {
    try {
      const timeoutMs = 5000 + (attempt * 2000); // 5s, 7s, 9s timeouts
      const response = await fetch(blossomUrl(server, sha256), {
        method: "HEAD",
        signal: AbortSignal.timeout(timeoutMs),
        headers: {
          "Cache-Control": "no-cache",
          "User-Agent": "nsyte-browser/1.0",
        },
      });

      if (response.status === 200) {
        recordServerSuccess(server);
        return true;
      } else if (response.status === 404) {
        // File definitely not found, but server is responding - this is success
        recordServerSuccess(server);
        return false;
      } else if (response.status >= 500 && attempt < maxRetries) {
        // Server error, might be temporary - retry with backoff
        const backoffMs = Math.pow(2, attempt) * 1000 + Math.random() * 1000;
        log.debug(
          `Server ${server} returned ${response.status}, retrying in ${backoffMs}ms (attempt ${
            attempt + 1
          }/${maxRetries + 1})`,
        );
        await new Promise((resolve) => setTimeout(resolve, backoffMs));
        continue;
      } else {
        // Other status codes (rate limiting, etc) - don't retry
        log.debug(`Server ${server} returned ${response.status}, giving up`);
        if (attempt === maxRetries) {
          recordServerFailure(server);
        }
        return false;
      }
    } catch (error) {
      if (attempt < maxRetries) {
        // Network error, timeout, etc - retry with exponential backoff
        const backoffMs = Math.pow(2, attempt) * 1000 + Math.random() * 1000;
        log.debug(
          `Failed to check ${sha256} on ${server} (attempt ${attempt + 1}/${
            maxRetries + 1
          }): ${error}. Retrying in ${backoffMs}ms`,
        );
        await new Promise((resolve) => setTimeout(resolve, backoffMs));
        continue;
      } else {
        // Final attempt failed
        log.debug(
          `Failed to check ${sha256} on ${server} after ${maxRetries + 1} attempts: ${error}`,
        );
        recordServerFailure(server);
        return false;
      }
    }
  }

  return false;
}
