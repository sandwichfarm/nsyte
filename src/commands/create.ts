import { filter, firstValueFrom, timeout } from "rxjs";
import { colors } from "@cliffy/ansi/colors";
import { relaySet } from "applesauce-core/helpers";
import nsyte from "./root.ts";
import { readProjectFile } from "../lib/config.ts";
import { createSigner } from "../lib/auth/signer-factory.ts";
import { resolvePromptSec } from "../lib/auth/prompt-secret.ts";
import { handleDryRunOutput, parseDryRunShowKinds } from "../lib/dry-run/mod.ts";
import { getErrorMessage } from "../lib/error-utils.ts";
import { createLogger } from "../lib/logger.ts";
import {
  createSiteManifestTemplate,
  NSITE_NAME_SITE_KIND,
  NSITE_ROOT_SITE_KIND,
} from "../lib/manifest.ts";
import { NSYTE_BROADCAST_RELAYS, RELAY_DISCOVERY_RELAYS } from "../lib/constants.ts";
import { validateDTag } from "../lib/nip5a.ts";
import {
  getUserBlossomServers,
  getUserOutboxes,
  pool,
  publishEventsToRelaysDetailed,
} from "../lib/nostr.ts";
import { parseRelayInput } from "../lib/utils.ts";
import { parseCommaSeparated } from "../lib/resolver-utils.ts";
import { normalizeSiteIdentifier } from "../lib/site-identifier.ts";
import { buildSiteGatewayUrls } from "../lib/site-url.ts";

const log = createLogger("create");

interface CreateCommandOptions {
  name?: string;
  relays?: string;
  servers?: string;
  title?: string;
  description?: string;
  sec?: string;
  promptSec?: boolean;
  /** Stored bunker to sign with (hex pubkey, npub, or NIP-05) */
  bunker?: string;
  config?: string;
  /** Override created_at timestamp for nostr events (from --created-at global option) */
  createdAt?: number;
  dryRun?: boolean;
  dryRunOutput?: string;
  dryRunShowKinds?: string;
}

export interface CreateSuccessOutput {
  siteType: string;
  manifestId: string;
  servers: string[];
  successfulRelays: string[];
  urls: string[];
}

export function formatCreateSuccessOutput(result: CreateSuccessOutput): string[] {
  return [
    colors.green(`Created empty ${result.siteType}`),
    colors.cyan(`Manifest: ${result.manifestId}`),
    colors.gray(
      `Servers: ${
        result.servers.length > 0 ? result.servers.join(", ") : "none (uses your Blossom list)"
      }`,
    ),
    colors.gray(
      `Relays: ${result.successfulRelays.length > 0 ? result.successfulRelays.join(", ") : "none"}`,
    ),
    ...result.urls.map((url) => colors.blue(`URL: ${url}`)),
    colors.gray("The site has no files yet. Add one with 'nsyte put <local-file> <remote-path>'."),
  ];
}

/** Use the same destinations for the overwrite check and publication. */
export function createPublishRelays(configured: string[], outboxes: string[]): string[] {
  return configured.length
    ? relaySet(configured, outboxes)
    : relaySet(RELAY_DISCOVERY_RELAYS, NSYTE_BROADCAST_RELAYS, outboxes);
}

/** Only an explicit EOSE without a preceding event confirms that a relay has no manifest. */
export async function hasExistingManifest(
  relays: string[],
  pubkey: string,
  siteId?: string,
  timeoutMs = 12_000,
): Promise<boolean> {
  const query = {
    authors: [pubkey],
    kinds: [siteId ? NSITE_NAME_SITE_KIND : NSITE_ROOT_SITE_KIND],
    ...(siteId ? { "#d": [siteId] } : {}),
    limit: 1,
  };
  const found = await Promise.all(relays.map(async (relay) => {
    try {
      const response = await firstValueFrom(
        pool.relay(relay).req(query).pipe(
          filter((message) => message.type !== "OPEN"),
          timeout({ first: timeoutMs }),
        ),
      );
      if (response.type === "EVENT") return true;
      if (response.type === "EOSE") return false;
      throw new Error("Relay closed the lookup before sending results.");
    } catch (error) {
      throw new Error(
        `Could not check for an existing manifest on ${relay}: ${
          getErrorMessage(error)
        }. Retry or check your relay settings.`,
      );
    }
  }));
  return found.some(Boolean);
}

export function registerCreateCommand(): void {
  nsyte
    .command("create")
    .description("Create an empty site manifest so files can be added with put")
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
      "The site identifier for a named site (kind 35128). If not provided, creates the root site (kind 15128).",
    )
    .option(
      "-r, --relays <relays:string>",
      "Relays to publish the manifest to and record in it (comma separated).",
    )
    .option(
      "-s, --servers <servers:string>",
      "Blossom servers to record in the manifest for later uploads (comma separated). Defaults to your Blossom server list.",
    )
    .option("--title <title:string>", "Site title to record in the manifest.")
    .option("--description <description:string>", "Site description to record in the manifest.")
    .option(
      "--dry-run",
      "Preview the manifest without publishing.",
      { default: false },
    )
    .option("--dry-run-output <dir:string>", "Directory to write dry-run event JSON files.")
    .option(
      "--dry-run-show-kinds <kinds:string>",
      "Also print events of these kinds to stdout (comma-separated kind numbers).",
    )
    .action(async (options: CreateCommandOptions) => {
      try {
        const siteId = normalizeSiteIdentifier(options.name);
        if (siteId) {
          const validation = validateDTag(siteId);
          if (!validation.valid) {
            throw new Error(
              validation.suggestion
                ? `${validation.error}\n\n  Suggestion: use "--name ${validation.suggestion}"`
                : validation.error || "Invalid site identifier",
            );
          }
        }
        const siteType = siteId ? `named site "${siteId}"` : "root site";

        // The project config is optional; values from it are only used as defaults.
        const config = readProjectFile(options.config);

        await resolvePromptSec(options, config?.bunkerPubkey);

        const signerResult = await createSigner({
          sec: options.sec,
          bunker: options.bunker,
          bunkerPubkey: config?.bunkerPubkey,
        });
        if ("error" in signerResult) {
          throw new Error(signerResult.error);
        }
        const pubkey = signerResult.pubkey;

        const manifestRelays = options.relays !== undefined
          ? parseRelayInput(options.relays)
          : config?.relays ?? [];
        const publishRelays = createPublishRelays(
          manifestRelays,
          await getUserOutboxes(pubkey) ?? [],
        );
        if (await hasExistingManifest(publishRelays, pubkey, siteId)) {
          const putHint = siteId ? ` -d ${siteId}` : "";
          throw new Error(
            `A manifest already exists for ${siteType}. Add files with 'nsyte put <local-file> <remote-path>${putHint}'.`,
          );
        }

        const manifestServers = options.servers !== undefined
          ? parseCommaSeparated(options.servers)
          : config?.servers ?? [];

        if (manifestServers.length === 0) {
          const userServers = await getUserBlossomServers(pubkey) ?? [];
          if (userServers.length === 0) {
            throw new Error(
              "No Blossom servers: pass --servers, or publish a Blossom server list (kind 10063) for this key.",
            );
          }
          // Leave server tags out; put falls back to the user's Blossom list.
          log.debug(
            `No --servers given; put will use the ${userServers.length} servers in the user's Blossom list`,
          );
        }

        const template = createSiteManifestTemplate(
          [],
          siteId,
          {
            title: options.title,
            description: options.description,
            servers: manifestServers,
            relays: manifestRelays,
          },
          options.createdAt,
        );

        if (options.dryRun) {
          await handleDryRunOutput(
            [{
              label: `New Site Manifest (kind ${template.kind})`,
              kind: template.kind,
              template,
              filename: `create-manifest-${template.kind}.json`,
            }],
            {
              outputDir: options.dryRunOutput,
              showKinds: parseDryRunShowKinds(options.dryRunShowKinds),
              interactive: false,
            },
            { totalFiles: 0 },
          );
          console.log(colors.yellow("Dry run only: manifest was not published."));
          return;
        }

        const manifest = await signerResult.signer.signEvent(template);
        const publishResult = await publishEventsToRelaysDetailed(publishRelays, [manifest]);
        const eventResult = publishResult.eventResults[0];
        if (!eventResult || eventResult.successCount === 0) {
          throw new Error("Failed to publish the site manifest to any relay.");
        }

        const successfulRelays = eventResult.relayResults
          .filter((result) => result.ok)
          .map((result) => result.relay);

        for (
          const line of formatCreateSuccessOutput({
            siteType,
            manifestId: manifest.id,
            servers: manifestServers,
            successfulRelays,
            urls: buildSiteGatewayUrls(pubkey, siteId, config?.gatewayHostnames),
          })
        ) {
          console.log(line);
        }
      } catch (error) {
        const message = getErrorMessage(error);
        log.error(message);
        console.error(colors.red(`Error: ${message}`));
        Deno.exit(1);
      }
    });
}
