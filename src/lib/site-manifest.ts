import { getSeenRelays, type NostrEvent, relaySet } from "applesauce-core/helpers";
import {
  getManifestRelays,
  NSITE_NAME_MANIFEST_KINDS,
  NSITE_ROOT_MANIFEST_KINDS,
} from "./manifest.ts";
import { fetchSiteManifestEventFromRelays, getUserOutboxes, syncEvents } from "./nostr.ts";
import type { FileEntry, FileEntryWithSources } from "./nostr.ts";
import { resolveManifestFiles, type ResolveManifestFilesOptions } from "./manifest-files.ts";

export interface TrustedManifestFetchResult {
  event: NostrEvent | null;
  relays: string[];
  outboxes: string[];
  manifestRelays: string[];
}

export interface TrustedManifestDependencies {
  getOutboxes: (pubkey: string) => Promise<string[] | undefined>;
  /** Query exactly these relays; relay discovery is owned by the caller. */
  fetchManifest: (
    relays: string[],
    pubkey: string,
    identifier?: string,
  ) => Promise<NostrEvent | null>;
}

export interface ManifestHistoryDependencies {
  getOutboxes: (pubkey: string) => Promise<string[] | undefined>;
  /** Query exactly these relays; relay discovery is owned by the caller. */
  fetchEvents: (relays: string[], pubkey: string, identifier?: string) => Promise<NostrEvent[]>;
}

const defaultDependencies: TrustedManifestDependencies = {
  getOutboxes: getUserOutboxes,
  fetchManifest: fetchSiteManifestEventFromRelays,
};

const defaultManifestHistoryDependencies: ManifestHistoryDependencies = {
  getOutboxes: getUserOutboxes,
  fetchEvents: fetchSiteManifestEvents,
};

function pickNewerManifest(a: NostrEvent | null, b: NostrEvent | null): NostrEvent | null {
  if (!a) return b;
  if (!b) return a;
  if (a.created_at !== b.created_at) {
    return a.created_at > b.created_at ? a : b;
  }

  return a.id <= b.id ? a : b;
}

export function sortManifestEvents(events: NostrEvent[]): NostrEvent[] {
  const uniqueEvents = new Map<string, NostrEvent>();
  for (const event of events) {
    uniqueEvents.set(event.id, event);
  }

  return Array.from(uniqueEvents.values()).sort((a, b) => {
    if (a.created_at !== b.created_at) {
      return b.created_at - a.created_at;
    }

    return b.id.localeCompare(a.id);
  });
}

async function fetchSiteManifestEvents(
  relays: string[],
  pubkey: string,
  identifier?: string,
): Promise<NostrEvent[]> {
  try {
    const events = await syncEvents(
      relays,
      identifier
        ? { kinds: NSITE_NAME_MANIFEST_KINDS, authors: [pubkey], "#d": [identifier] }
        : { kinds: NSITE_ROOT_MANIFEST_KINDS, authors: [pubkey] },
    );

    return sortManifestEvents(events);
  } catch {
    return [];
  }
}

export async function fetchTrustedSiteManifestEvent(
  initialRelays: string[],
  pubkey: string,
  identifier?: string,
  dependencies: TrustedManifestDependencies = defaultDependencies,
): Promise<TrustedManifestFetchResult> {
  const outboxes = await dependencies.getOutboxes(pubkey) ?? [];
  const firstPassRelays = relaySet(initialRelays, outboxes);
  const firstPassManifest = await dependencies.fetchManifest(firstPassRelays, pubkey, identifier);
  const manifestRelays = firstPassManifest ? getManifestRelays(firstPassManifest) : [];

  if (manifestRelays.length === 0) {
    return {
      event: firstPassManifest,
      relays: firstPassRelays,
      outboxes,
      manifestRelays: [],
    };
  }

  const trustedRelays = relaySet(firstPassRelays, manifestRelays);
  const additionalRelays = trustedRelays.filter((relay) => !firstPassRelays.includes(relay));
  const secondPassManifest = additionalRelays.length > 0
    ? await dependencies.fetchManifest(additionalRelays, pubkey, identifier)
    : null;

  return {
    event: pickNewerManifest(firstPassManifest, secondPassManifest),
    relays: trustedRelays,
    outboxes,
    manifestRelays,
  };
}

export async function fetchTrustedSiteManifestHistory(
  initialRelays: string[],
  pubkey: string,
  identifier?: string,
  dependencies: ManifestHistoryDependencies = defaultManifestHistoryDependencies,
): Promise<NostrEvent[]> {
  const outboxes = await dependencies.getOutboxes(pubkey) ?? [];
  const firstPassRelays = relaySet(initialRelays, outboxes);
  const firstPassEvents = await dependencies.fetchEvents(firstPassRelays, pubkey, identifier);
  const manifestRelays = relaySet(...firstPassEvents.map((event) => getManifestRelays(event)));

  if (manifestRelays.length === 0) {
    return sortManifestEvents(firstPassEvents);
  }

  const trustedRelays = relaySet(firstPassRelays, manifestRelays);
  const additionalRelays = trustedRelays.filter((relay) => !firstPassRelays.includes(relay));
  const secondPassEvents = additionalRelays.length > 0
    ? await dependencies.fetchEvents(additionalRelays, pubkey, identifier)
    : [];
  return sortManifestEvents([...firstPassEvents, ...secondPassEvents]);
}

export function getManifestFileEntries(manifestEvent: NostrEvent): FileEntry[] {
  const fileEntries: FileEntry[] = [];

  for (const tag of manifestEvent.tags) {
    if (tag[0] !== "path" || tag.length < 3) {
      continue;
    }

    const path = tag[1];
    const sha256 = tag[2];
    if (!path || !sha256) {
      continue;
    }

    fileEntries.push({
      path,
      sha256,
      event: manifestEvent,
      size: 0,
    });
  }

  return fileEntries.sort((a, b) => a.path.localeCompare(b.path));
}

export function getManifestFileEntriesWithSources(
  manifestEvent: NostrEvent,
): FileEntryWithSources[] {
  const foundOnRelays = Array.from(getSeenRelays(manifestEvent) ?? []);

  return getManifestFileEntries(manifestEvent).map((file) => ({
    path: file.path,
    sha256: file.sha256!,
    eventId: manifestEvent.id,
    event: manifestEvent,
    foundOnRelays,
    availableOnServers: [],
  }));
}

/**
 * Resolves a manifest's file entries, following a Hashtree directory root when
 * the manifest has no `path` tags. Throws if a Hashtree root cannot be resolved.
 */
export async function resolveManifestFileEntries(
  manifestEvent: NostrEvent,
  options: ResolveManifestFilesOptions = {},
): Promise<FileEntry[]> {
  const resolved = await resolveManifestFiles(manifestEvent, options);
  if (resolved.source !== "hashtree") {
    return getManifestFileEntries(manifestEvent);
  }
  return resolved.files.map((file) => ({
    path: file.path,
    sha256: file.sha256,
    ...(file.key ? { key: file.key } : {}),
    event: manifestEvent,
    size: file.size ?? 0,
  })).sort((a, b) => a.path.localeCompare(b.path));
}

/** Like {@link resolveManifestFileEntries}, with relay source information. */
export async function resolveManifestFileEntriesWithSources(
  manifestEvent: NostrEvent,
  options: ResolveManifestFilesOptions = {},
): Promise<FileEntryWithSources[]> {
  const foundOnRelays = Array.from(getSeenRelays(manifestEvent) ?? []);
  return (await resolveManifestFileEntries(manifestEvent, options)).map((file) => ({
    path: file.path,
    sha256: file.sha256!,
    eventId: manifestEvent.id,
    event: manifestEvent,
    foundOnRelays,
    availableOnServers: [],
  }));
}

export async function listTrustedRemoteFiles(
  relays: string[],
  pubkey: string,
  identifier?: string,
  dependencies: TrustedManifestDependencies = defaultDependencies,
  resolveOptions: ResolveManifestFilesOptions = {},
): Promise<FileEntry[]> {
  const trustedManifest = await fetchTrustedSiteManifestEvent(
    relays,
    pubkey,
    identifier,
    dependencies,
  );

  if (!trustedManifest.event) {
    return [];
  }

  return await resolveManifestFileEntries(trustedManifest.event, resolveOptions);
}

export async function listTrustedRemoteFilesWithSources(
  relays: string[],
  pubkey: string,
  identifier?: string,
  dependencies: TrustedManifestDependencies = defaultDependencies,
  resolveOptions: ResolveManifestFilesOptions = {},
): Promise<FileEntryWithSources[]> {
  const trustedManifest = await fetchTrustedSiteManifestEvent(
    relays,
    pubkey,
    identifier,
    dependencies,
  );

  if (!trustedManifest.event) {
    return [];
  }

  return await resolveManifestFileEntriesWithSources(trustedManifest.event, resolveOptions);
}
