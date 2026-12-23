import { colors } from "@cliffy/ansi/colors";
import nsyte from "./root.ts";
import { createSigner } from "../lib/auth/signer-factory.ts";
import { resolvePromptSec } from "../lib/auth/prompt-secret.ts";
import { readProjectFile } from "../lib/config.ts";
import { RELAY_DISCOVERY_RELAYS } from "../lib/constants.ts";
import {
  collectAnnounceEvents,
  handleDryRunOutput,
  parseDryRunShowKinds,
} from "../lib/dry-run/mod.ts";
import { getErrorMessage } from "../lib/error-utils.ts";
import { createLogger } from "../lib/logger.ts";
import { publishAppHandler, publishAppRecommendation } from "../lib/metadata/publisher.ts";
import { getUserDisplayName, getUserOutboxes } from "../lib/nostr.ts";
import { StatusDisplay } from "../ui/status.ts";

const logger = createLogger("announce");

export function registerAnnounceCommand(): void {
  nsyte
    .command("announce")
    .alias("annc")
    .description("Publish app handlers to Nostr")
    .option("--publish-app-handler", "Publish app handler information (Kind 31990)")
    .option("--publish-app-recommendation", "Publish app recommendation (Kind 31989)")
    .option("--all", "Publish all available data")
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
    .option("--dry-run", "Preview what would be announced without publishing.", {
      default: false,
    })
    .option("--dry-run-output <dir:string>", "Directory to write dry-run event JSON files.")
    .option(
      "--dry-run-show-kinds <kinds:string>",
      "Also print events of these kinds to stdout (comma-separated kind numbers).",
    )
    .action(async (options) => {
      const status = new StatusDisplay();

      try {
        // Read project config
        const config = readProjectFile(options.config);
        if (!config) {
          console.error(colors.red("No nsyte project found in this directory."));
          console.error(colors.yellow("Run 'nsyte init' to create a new project."));
          Deno.exit(1);
        }

        // Determine what to publish
        const publishAll = options.all === true;
        const shouldPublishAppHandler = publishAll || options.publishAppHandler === true;
        const shouldPublishAppRecommendation = publishAll ||
          options.publishAppRecommendation === true;

        // Check if anything needs to be published
        if (!shouldPublishAppHandler && !shouldPublishAppRecommendation) {
          console.error(colors.red("No publish options specified."));
          console.error(
            colors.yellow(
              "Use --publish-app-handler, --publish-app-recommendation, or --all",
            ),
          );
          Deno.exit(1);
        }

        // Dry-run: preview what would be announced without signing or publishing
        if (options.dryRun) {
          const events = collectAnnounceEvents(config);

          if (events.length === 0) {
            console.error(
              colors.yellow("No events to preview. Check your app handler configuration."),
            );
            Deno.exit(1);
          }

          await handleDryRunOutput(events, {
            outputDir: options.dryRunOutput,
            showKinds: parseDryRunShowKinds(options.dryRunShowKinds),
            interactive: false, // Announce dry-run is simpler, no TUI needed
          });

          Deno.exit(0);
        }

        // Prompt for the secret at runtime if requested
        await resolvePromptSec(options, config.bunkerPubkey);

        // Initialize signer
        status.update("Initializing signer...");
        logger.debug("Creating signer...");
        const signerResult = await createSigner({
          sec: options.sec,
          bunker: options.bunker,
          bunkerPubkey: config.bunkerPubkey,
        });

        logger.debug("Signer creation completed");

        if ("error" in signerResult) {
          console.error(colors.red(`Failed to create signer: ${signerResult.error}`));
          Deno.exit(1);
        }

        const { signer, pubkey } = signerResult;
        logger.debug(`Signer initialized with pubkey: ${pubkey}`);

        // Clear the signer initialization message
        status.update("Preparing to publish metadata...");

        const results = {
          appHandler: false,
          appRecommendation: false,
        };

        // Discover user's existing relay list and display name in parallel
        let discoveredOutboxes: string[] = [];
        let displayName: string = pubkey;
        try {
          status.update("Discovering user metadata...");
          const [outboxes, name] = await Promise.all([
            getUserOutboxes(pubkey),
            getUserDisplayName(pubkey),
          ]);

          if (name) displayName = name;
          status.update(`Discovering outboxes for ${displayName}...`);

          if (outboxes) {
            discoveredOutboxes = outboxes;
            logger.debug(`Discovered ${outboxes.length} relays from user's relay list`);
          }
        } catch (e) {
          logger.debug(`Failed to fetch relay list for discovery: ${getErrorMessage(e)}`);
        }

        // Combine all relays for publishing: config relays + discovery relays + user's relay list
        const configRelays = config.relays || [];
        const publishToRelays = Array.from(
          new Set([...configRelays, ...RELAY_DISCOVERY_RELAYS, ...discoveredOutboxes]),
        );

        // Publish app handler
        if (shouldPublishAppHandler) {
          status.update("Publishing app handler...");
          try {
            await publishAppHandler(config, signer, publishToRelays, status, {
              createdAt: options.createdAt,
            });
            results.appHandler = true;
            status.addMessage(
              colors.green(`✓ App handler published to ${publishToRelays.length} relays`),
            );
          } catch (error) {
            const errorMsg = getErrorMessage(error);
            status.addMessage(colors.red(`✗ Failed to publish app handler: ${errorMsg}`));
            logger.error(`Failed to publish app handler: ${errorMsg}`);
          }
        }

        // Publish app recommendation
        if (shouldPublishAppRecommendation) {
          status.update("Publishing app recommendation...");
          try {
            await publishAppRecommendation(config, signer, publishToRelays, status, {
              createdAt: options.createdAt,
            });
            results.appRecommendation = true;
            status.addMessage(
              colors.green(
                `✓ App recommendation published to ${publishToRelays.length} relays`,
              ),
            );
          } catch (error) {
            const errorMsg = getErrorMessage(error);
            status.addMessage(
              colors.red(`✗ Failed to publish app recommendation: ${errorMsg}`),
            );
            logger.error(`Failed to publish app recommendation: ${errorMsg}`);
          }
        }

        // Clear the status display before showing summary
        status.complete();

        // Summary
        const successCount = Object.values(results).filter((v) => v).length;
        const totalCount = Number(shouldPublishAppHandler) +
          Number(shouldPublishAppRecommendation);

        console.log("\n" + colors.bold("Announcement Summary:"));
        console.log(colors.green(`Successfully published ${successCount}/${totalCount} items`));
      } catch (error) {
        const errorMsg = getErrorMessage(error);
        status.error(`Failed to announce: ${errorMsg}`);
        logger.error(`Announce command failed: ${errorMsg}`);
        Deno.exit(1);
      }
    });
}
