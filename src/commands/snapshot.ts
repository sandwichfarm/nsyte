import { colors } from "@cliffy/ansi/colors";
import { createSigner } from "../lib/auth/signer-factory.ts";
import { resolvePromptSec } from "../lib/auth/prompt-secret.ts";
import { readProjectFile } from "../lib/config.ts";
import { NSYTE_BROADCAST_RELAYS } from "../lib/constants.ts";
import { handleDryRunOutput, parseDryRunShowKinds } from "../lib/dry-run/mod.ts";
import { getErrorMessage, handleError } from "../lib/error-utils.ts";
import {
  createSnapshotTemplate,
  getOrComputeManifestAggregateTag,
  NSITE_SNAPSHOT_KIND,
} from "../lib/manifest.ts";
import { createLogger } from "../lib/logger.ts";
import { publishEventsToRelaysDetailed } from "../lib/nostr.ts";
import { resolveRelays } from "../lib/resolver-utils.ts";
import { resolveSiteIdentifier } from "../lib/site-identifier.ts";
import { fetchTrustedSiteManifestEvent } from "../lib/site-manifest.ts";
import { formatSectionHeader } from "../ui/formatters.ts";
import { formatManifestIdWithAge, formatTimestamp } from "../ui/time-formatter.ts";
import nsyte from "./root.ts";

const log = createLogger("snapshot");

interface SnapshotCommandOptions {
  config?: string | false;
  relays?: string;
  sec?: string;
  promptSec?: boolean;
  /** Stored bunker to sign with (hex pubkey, npub, or NIP-05) */
  bunker?: string;
  name?: string;
  /** String sets the tag, `false` (via `--no-title`) omits it, undefined inherits. */
  title?: string | false;
  /** String sets the tag, `false` (via `--no-description`) omits it, undefined inherits. */
  description?: string | false;
  dryRun?: boolean;
  dryRunOutput?: string;
  dryRunShowKinds?: string;
  createdAt?: number;
  useFallbackRelays?: boolean;
  useFallbacks?: boolean;
}

export function formatSnapshotCreatedAt(createdAt: number): string {
  return `${createdAt} (${formatTimestamp(createdAt)})`;
}

function findTagValue(template: { tags: string[][] }, name: string): string | undefined {
  return template.tags.find((tag) => tag[0] === name)?.[1];
}

/**
 * Maps a CLI descriptive-tag flag onto a snapshot override: `false` (from
 * `--no-title`/`--no-description`) becomes the empty string, which drops the tag.
 */
export function resolveTagOverride(value: string | false | undefined): string | undefined {
  if (value === undefined) return undefined;
  return value === false ? "" : value;
}

export function registerSnapshotCommand(): void {
  nsyte
    .command("snapshot")
    .description("Create an immutable snapshot event for the current root or named site.")
    .option("-r, --relays <relays:string>", "The nostr relays to use (comma separated).")
    .option(
      "--sec <secret:string>",
      "Secret for signing (auto-detects format: nsec, nbunksec, bunker:// URL, or 64-char hex).",
    )
    .option(
      "--prompt-sec",
      "Prompt for the signing secret (nsec/nbunksec) at runtime instead of passing it via --sec (keeps it out of shell history).",
    )
    .option(
      "--bunker <pubkey:string>",
      "Sign with a stored bunker (hex pubkey, npub, or NIP-05; see 'nsyte bunker list') instead of the bunker in .nsite/config.json. Cannot be combined with --sec or --prompt-sec.",
    )
    .option(
      "-d, --name <name:string>",
      "The site identifier for named sites (kind 35128). If not provided, snapshots the root site (kind 15128).",
    )
    .option(
      "--title <title:string>",
      "Title for this snapshot. Defaults to the source manifest's title.",
    )
    .option("--no-title", "Omit the title inherited from the source manifest.", {
      default: undefined,
    })
    .option(
      "--description <description:string>",
      "Description for this snapshot. Defaults to the source manifest's description.",
    )
    .option("--no-description", "Omit the description inherited from the source manifest.", {
      default: undefined,
    })
    .option("--dry-run", "Preview the snapshot event without signing or publishing it.")
    .option("--dry-run-output <dir:string>", "Directory to write dry-run event JSON files.")
    .option(
      "--dry-run-show-kinds <kinds:string>",
      "Also print events of these kinds to stdout (comma-separated kind numbers).",
    )
    .option("--no-config", "Ignore config file and use only CLI arguments.", { default: false })
    .option(
      "--use-fallback-relays",
      "Include default nsyte relays in addition to configured relays.",
    )
    .option("--use-fallbacks", "Enable all fallbacks (currently only relays for this command).")
    .action(async (options: SnapshotCommandOptions) => {
      try {
        await snapshotCommand(options);
      } catch (error) {
        const message = getErrorMessage(error);
        log.error(message);
        console.error(colors.red(`Error: ${message}`));
        Deno.exit(1);
      }
    })
    .error((error) => {
      handleError("Error creating snapshot", error, {
        showConsole: true,
        exit: true,
        exitCode: 1,
      });
    });
}

export async function snapshotCommand(options: SnapshotCommandOptions): Promise<void> {
  const configPath = typeof options.config === "string" ? options.config : undefined;
  const config = options.config === false ? null : readProjectFile(configPath);

  await resolvePromptSec(options, config?.bunkerPubkey);

  const signerResult = await createSigner({
    sec: options.sec,
    bunker: options.bunker,
    bunkerPubkey: config?.bunkerPubkey,
  });

  if ("error" in signerResult) {
    throw new Error(signerResult.error);
  }

  const siteName = resolveSiteIdentifier(options.name, config);
  const allowFallbackRelays = options.useFallbacks || options.useFallbackRelays || false;
  const configuredRelays = options.relays !== undefined
    ? resolveRelays(options, config, false)
    : (config?.relays || []);
  let relays = [...configuredRelays];

  if (allowFallbackRelays) {
    relays = [...new Set([...relays, ...NSYTE_BROADCAST_RELAYS])];
  }

  if (relays.length === 0) {
    if (!allowFallbackRelays) {
      throw new Error("No relays configured and fallbacks disabled.");
    }

    relays = NSYTE_BROADCAST_RELAYS;
    console.log(colors.yellow("Using default relays because none were configured."));
  }

  const siteType = siteName ? `named site \"${siteName}\"` : "root site";
  console.log(formatSectionHeader("Snapshot Source"));
  console.log(colors.cyan(`Fetching ${siteType} manifest from relays: ${relays.join(", ")}`));

  const trustedManifest = await fetchTrustedSiteManifestEvent(
    relays,
    signerResult.pubkey,
    siteName,
  );
  if (!trustedManifest.event) {
    throw new Error(`No manifest found for ${siteType}.`);
  }

  const sourceManifest = trustedManifest.event;
  const aggregateTag = await getOrComputeManifestAggregateTag(sourceManifest);
  const snapshotTemplate = await createSnapshotTemplate(sourceManifest, options.createdAt, {
    title: resolveTagOverride(options.title),
    description: resolveTagOverride(options.description),
  });

  console.log(
    colors.gray(
      `Source manifest: ${formatManifestIdWithAge(sourceManifest.id, sourceManifest.created_at)}`,
    ),
  );
  console.log(colors.cyan(`Aggregate hash: ${aggregateTag[1]}`));
  console.log(colors.cyan(`Snapshot kind: ${NSITE_SNAPSHOT_KIND}`));
  console.log(
    colors.cyan(`Snapshot created_at: ${formatSnapshotCreatedAt(snapshotTemplate.created_at)}`),
  );

  const snapshotTitle = findTagValue(snapshotTemplate, "title");
  if (snapshotTitle) {
    console.log(colors.cyan(`Snapshot title: ${snapshotTitle}`));
  }

  const snapshotDescription = findTagValue(snapshotTemplate, "description");
  if (snapshotDescription) {
    console.log(colors.cyan(`Snapshot description: ${snapshotDescription}`));
  }

  console.log("");

  if (options.dryRun) {
    await handleDryRunOutput(
      [{
        label: `Snapshot (kind ${NSITE_SNAPSHOT_KIND})`,
        kind: NSITE_SNAPSHOT_KIND,
        template: snapshotTemplate,
        filename: `snapshot-${NSITE_SNAPSHOT_KIND}.json`,
      }],
      {
        outputDir: options.dryRunOutput,
        showKinds: parseDryRunShowKinds(options.dryRunShowKinds),
        interactive: false,
      },
    );

    console.log(colors.yellow("Dry run only: snapshot was not signed or published."));
    return;
  }

  console.log(formatSectionHeader("Publishing Snapshot"));
  const snapshotEvent = await signerResult.signer.signEvent(snapshotTemplate);
  const publishResult = await publishEventsToRelaysDetailed(trustedManifest.relays, [
    snapshotEvent,
  ]);
  const eventResult = publishResult.eventResults[0];
  const successCount = eventResult?.successCount ?? 0;
  const successfulRelays =
    eventResult?.relayResults.filter((result) => result.ok).map((result) => result.relay) ?? [];

  if (successCount === 0) {
    throw new Error("Failed to publish snapshot event to any relay.");
  }

  console.log(colors.green(`Created snapshot for ${siteType}`));
  console.log(colors.cyan(`Snapshot event: ${snapshotEvent.id}`));
  console.log(colors.gray(`Published to ${successCount} relay(s): ${successfulRelays.join(", ")}`));
}
