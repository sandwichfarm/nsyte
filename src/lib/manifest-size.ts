import type { EventTemplate } from "applesauce-core/helpers";

/**
 * Relay limits that a flat (path-tag) site manifest is checked against.
 *
 * Most public relays run strfry, whose defaults (strfry.conf) are
 * `events.maxEventSize = 65536` (bytes of normalised event JSON) and
 * `events.maxNumTags = 2000`. strfry does not advertise these in NIP-11.
 * Relays that do advertise limits agree: a December 2026 NIP-11 survey of
 * popular relays found `max_event_tags` of 2000 (nostr.land, eden.nostr.land,
 * purplepag.es) or 4000 (nostr.wine), and the smallest `max_message_length`
 * was 65535 (nostr.land). A manifest above either limit may be rejected by
 * some of the relays it is published to.
 */
export const RELAY_COMMON_MAX_EVENT_BYTES = 65536;
export const RELAY_COMMON_MAX_EVENT_TAGS = 2000;

/** Result of checking a manifest template against common relay limits */
export interface ManifestSizeAssessment {
  /** Size in bytes of the signed event's JSON (id, pubkey and sig estimated) */
  eventBytes: number;
  /** Total number of tags on the event */
  tagCount: number;
  /** Number of `path` tags on the event */
  pathCount: number;
  /** True when the event is above at least one common relay limit */
  exceedsLimits: boolean;
  /** Human-readable reasons, one per exceeded limit */
  reasons: string[];
}

/**
 * Measures a manifest template as relays will see it once signed, and checks it
 * against the limits most relays enforce. id, pubkey and sig are filled with
 * placeholders of their exact signed lengths, so the byte count is exact.
 */
export function assessManifestSize(template: EventTemplate): ManifestSizeAssessment {
  const signedShape = {
    id: "0".repeat(64),
    pubkey: "0".repeat(64),
    created_at: template.created_at,
    kind: template.kind,
    tags: template.tags,
    content: template.content,
    sig: "0".repeat(128),
  };
  const eventBytes = new TextEncoder().encode(JSON.stringify(signedShape)).length;
  const tagCount = template.tags.length;
  const pathCount = template.tags.filter((tag) => tag[0] === "path").length;

  const reasons: string[] = [];
  if (eventBytes > RELAY_COMMON_MAX_EVENT_BYTES) {
    reasons.push(
      `the manifest event is ${formatKiB(eventBytes)}, above the ${
        formatKiB(RELAY_COMMON_MAX_EVENT_BYTES)
      } many relays accept`,
    );
  }
  if (tagCount > RELAY_COMMON_MAX_EVENT_TAGS) {
    reasons.push(
      `the manifest event has ${tagCount} tags, above the ${RELAY_COMMON_MAX_EVENT_TAGS} many relays accept`,
    );
  }

  return { eventBytes, tagCount, pathCount, exceedsLimits: reasons.length > 0, reasons };
}

function formatKiB(bytes: number): string {
  return `${(bytes / 1024).toFixed(bytes % 1024 === 0 ? 0 : 1)} KiB`;
}
