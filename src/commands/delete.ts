import { colors } from "@cliffy/ansi/colors";
import { Confirm } from "@cliffy/prompt";
import { encodeBase64 } from "@std/encoding/base64";
import { blossomUrl } from "../lib/blossom.ts";
import { createSigner } from "../lib/auth/signer-factory.ts";
import { resolvePromptSec } from "../lib/auth/prompt-secret.ts";
import { type ProjectConfig, readProjectFile } from "../lib/config.ts";
import { handleDryRunOutput, parseDryRunShowKinds } from "../lib/dry-run/mod.ts";
import { createLogger } from "../lib/logger.ts";
import {
  createDeleteEvent,
  createDeleteEventTemplate,
  getUserDisplayName,
  publishEventsToRelays,
  publishEventsToRelaysDetailed,
} from "../lib/nostr.ts";
import {
  buildManifestWithoutPathsTemplate,
  getManifestServers,
  normalizeSitePath,
  selectUnreferencedBlobHashes,
} from "../lib/manifest.ts";
import { resolveRelays } from "../lib/resolver-utils.ts";
import { fetchTrustedSiteManifestEvent } from "../lib/site-manifest.ts";
import { resolveManifestPathTags, warnUnresolvedHashtree } from "../lib/manifest-files.ts";
import { formatSectionHeader } from "../ui/formatters.ts";
import { formatManifestIdWithAge } from "../ui/time-formatter.ts";
import nsyte from "./root.ts";

const log = createLogger("delete");

import type { NostrEvent } from "applesauce-core/helpers";
import type { ISigner } from "applesauce-signers";
import { getErrorMessage, handleError } from "../lib/error-utils.ts";

const DELETE_AUTH_BATCH_SIZE = 20;

interface DeleteDryRunOptions {
  createdAt?: number;
  dryRunOutput?: string;
  dryRunShowKinds?: string;
  includeBlobs?: boolean;
}

function collectBlobHashes(pathTags: string[][]): Set<string> {
  const blobHashes = new Set<string>();
  for (const pathTag of pathTags) {
    if (pathTag.length >= 3 && pathTag[2]) {
      blobHashes.add(pathTag[2]);
    }
  }
  return blobHashes;
}

async function handleDeleteDryRun(
  siteType: string,
  manifest: NostrEvent,
  pathTags: string[][],
  options: DeleteDryRunOptions,
  servers: string[],
  treeBlobHashes: string[] = [],
): Promise<void> {
  const deleteTemplate = await createDeleteEventTemplate([manifest], options.createdAt);

  await handleDryRunOutput(
    [{
      label: `Delete ${siteType} (kind ${deleteTemplate.kind})`,
      kind: deleteTemplate.kind,
      template: deleteTemplate,
      filename: `delete-${deleteTemplate.kind}.json`,
    }],
    {
      outputDir: options.dryRunOutput,
      showKinds: parseDryRunShowKinds(options.dryRunShowKinds),
      interactive: false,
    },
  );

  if (options.includeBlobs) {
    const blobHashes = collectBlobHashes(pathTags);
    for (const hash of treeBlobHashes) blobHashes.add(hash);
    console.log(
      colors.yellow(
        `Dry run only: ${blobHashes.size} blob(s) would be deleted from ${servers.length} server(s).`,
      ),
    );
  }

  console.log(colors.yellow("Dry run only: delete event was not signed or published."));
}

/**
 * Sign a batch delete authorization covering up to DELETE_AUTH_BATCH_SIZE hashes.
 * Returns the full Authorization header value: "Nostr <base64-encoded-event>".
 */
async function createBatchDeleteAuth(blobSha256s: string[], signer: ISigner): Promise<string> {
  const currentTime = Math.floor(Date.now() / 1000);

  const tags: string[][] = [
    ["t", "delete"],
    ["expiration", (currentTime + 3600).toString()],
    ...blobSha256s.map((hash) => ["x", hash]),
  ];

  const authTemplate = {
    kind: 24242,
    created_at: currentTime,
    tags,
    content: "Delete blobs via nsyte",
  };

  const authEvent = await signer.signEvent(authTemplate);
  const encodedEvent = encodeBase64(JSON.stringify(authEvent));
  return `Nostr ${encodedEvent}`;
}

/**
 * Build a map of sha256 → Authorization header by signing batch delete tokens
 * (up to DELETE_AUTH_BATCH_SIZE hashes per token).
 */
async function buildDeleteAuthMap(
  hashes: string[],
  signer: ISigner,
): Promise<Map<string, string>> {
  const authMap = new Map<string, string>();

  for (let i = 0; i < hashes.length; i += DELETE_AUTH_BATCH_SIZE) {
    const batch = hashes.slice(i, i + DELETE_AUTH_BATCH_SIZE);
    log.debug(
      `Signing batch delete auth token ${Math.floor(i / DELETE_AUTH_BATCH_SIZE) + 1}/${
        Math.ceil(hashes.length / DELETE_AUTH_BATCH_SIZE)
      } for ${batch.length} blobs`,
    );
    const authHeader = await createBatchDeleteAuth(batch, signer);
    for (const hash of batch) {
      authMap.set(hash, authHeader);
    }
  }

  log.info(
    `Signed ${
      Math.ceil(hashes.length / DELETE_AUTH_BATCH_SIZE)
    } batch delete auth token(s) for ${hashes.length} blobs`,
  );

  return authMap;
}

/**
 * Delete blobs from each Blossom server with batch-signed BUD-04 auth, printing progress and a
 * summary. Best effort: failures are reported, not thrown.
 */
export async function deleteBlobsFromServers(
  hashes: string[],
  servers: string[],
  signer: ISigner,
): Promise<{ deletedCount: number; failedCount: number }> {
  let deletedCount = 0;
  let failedCount = 0;

  // Pre-sign batch delete auth tokens before the server loop so we
  // only need ceil(n / DELETE_AUTH_BATCH_SIZE) signer calls total.
  const deleteAuthMap = await buildDeleteAuthMap(hashes, signer);

  for (const server of servers) {
    console.log(colors.cyan(`\nDeleting from ${server}...`));

    for (const hash of hashes) {
      try {
        const authHeader = deleteAuthMap.get(hash)!;

        const response = await fetch(blossomUrl(server, hash), {
          method: "DELETE",
          headers: {
            "Authorization": authHeader,
          },
        });

        if (response.ok) {
          deletedCount++;
          console.log(colors.green(`  ✓ Deleted ${hash.substring(0, 8)}...`));
        } else if (response.status === 404) {
          console.log(colors.dim(`  - Not found ${hash.substring(0, 8)}...`));
        } else {
          failedCount++;
          const errorText = await response.text().catch(() => "");
          console.log(
            colors.red(
              `  ✗ Failed to delete ${hash.substring(0, 8)}... (${response.status}${
                errorText ? `: ${errorText}` : ""
              })`,
            ),
          );
        }
      } catch (error) {
        failedCount++;
        console.log(
          colors.red(`  ✗ Error deleting ${hash.substring(0, 8)}...: ${getErrorMessage(error)}`),
        );
      }
    }
  }

  console.log(colors.cyan(`\nBlob deletion summary:`));
  if (deletedCount > 0) {
    console.log(colors.green(`  ✓ ${deletedCount} blobs deleted`));
  }
  if (failedCount > 0) {
    console.log(colors.red(`  ✗ ${failedCount} deletions failed`));
  }

  return { deletedCount, failedCount };
}

interface DeletePathsOptions extends DeleteDryRunOptions {
  name?: string;
  relays?: string;
  servers?: string;
  sec?: string;
  /** Stored bunker to sign with (hex pubkey, npub, or NIP-05) */
  bunker?: string;
  dryRun?: boolean;
  yes?: boolean;
}

/**
 * Blossom servers for blob deletion: --servers, then config servers, then the
 * manifest's own server tags (so deletion works without a project config).
 */
export function resolveBlobDeleteServers(
  cliServers: string | undefined,
  configServers: string[] | undefined,
  manifest: NostrEvent,
): string[] {
  const fromCli = parseServerList(cliServers);
  if (fromCli.length > 0) return fromCli;
  if (configServers && configServers.length > 0) return configServers;
  return getManifestServers(manifest).map((url) => url.toString());
}

function parseServerList(value: string | undefined): string[] {
  return value ? value.split(",").map((s) => s.trim()).filter((s) => s) : [];
}

/**
 * Path mode: remove specific paths from an existing root or named site by publishing a
 * replacement manifest without those path tags. Never publishes a NIP-09 deletion of the
 * manifest. With --include-blobs, deletes only blobs no remaining path still references.
 * Returns the process exit code.
 */
async function deleteSitePaths(
  paths: string[],
  options: DeletePathsOptions,
  config: ProjectConfig | null,
): Promise<number> {
  const relays = resolveRelays(options, config, false);
  if (relays.length === 0) {
    console.log(
      colors.red(
        "No relays configured. Please specify with --relays.",
      ),
    );
    return 1;
  }

  const signerResult = await createSigner({
    sec: options.sec,
    bunker: options.bunker,
    bunkerPubkey: config?.bunkerPubkey,
  });
  if ("error" in signerResult) {
    console.log(colors.red(`Failed to create signer: ${signerResult.error}`));
    return 1;
  }

  const { signer, pubkey } = signerResult;
  const closeSigner = async () => {
    if ("close" in signer && typeof signer.close === "function") {
      await signer.close();
    }
  };

  try {
    const siteType = options.name ? `named site "${options.name}"` : "root site";
    const displayName = await getUserDisplayName(pubkey);

    console.log(formatSectionHeader("Configuration"));
    console.log(`User: ${colors.cyan(displayName)}`);
    console.log(`Relays: ${colors.cyan(relays.join(", "))}`);
    console.log(`Site: ${colors.cyan(siteType)}`);

    console.log(colors.cyan(`\nFetching site manifest for ${siteType}...`));
    const trustedManifest = await fetchTrustedSiteManifestEvent(relays, pubkey, options.name);
    if (!trustedManifest.event) {
      console.log(colors.red(`No manifest event found for ${siteType}`));
      return 1;
    }

    const manifest = trustedManifest.event;
    console.log(
      colors.gray(
        `Found manifest event: ${formatManifestIdWithAge(manifest.id, manifest.created_at)}`,
      ),
    );

    let built: Awaited<ReturnType<typeof buildManifestWithoutPathsTemplate>>;
    try {
      built = await buildManifestWithoutPathsTemplate(manifest, paths, options.createdAt);
    } catch (error) {
      console.log(colors.red(getErrorMessage(error)));
      console.log(colors.dim("Nothing was published."));
      return 1;
    }

    const { template, plan } = built;
    const removedCount = plan.removedPathTags.length;
    console.log(
      colors.yellow(`\n⚠️  This will remove ${removedCount} file(s) from ${siteType}:`),
    );
    for (const tag of plan.removedPathTags) {
      console.log(`  - ${normalizeSitePath(tag[1])}`);
    }
    if (plan.remainingPathTags.length === 0) {
      console.log(
        colors.yellow(
          "\n⚠️  These are the last files: the site will have no files after this change.",
        ),
      );
    } else {
      console.log(colors.gray(`${plan.remainingPathTags.length} file(s) will remain.`));
    }

    const blobHashes = options.includeBlobs
      ? selectUnreferencedBlobHashes(plan.removedPathTags, plan.remainingPathTags)
      : [];
    const servers = options.includeBlobs
      ? resolveBlobDeleteServers(options.servers, config?.servers, manifest)
      : [];

    if (options.includeBlobs) {
      const keptShared = new Set(
        plan.removedPathTags.map((tag) => tag[2]).filter((hash) => hash),
      ).size - blobHashes.length;
      console.log(
        `Blobs to delete: ${colors.bold(blobHashes.length.toString())}` +
          (keptShared > 0 ? colors.gray(` (${keptShared} kept: still used by other paths)`) : ""),
      );
      if (servers.length > 0) {
        console.log(`Blossom Servers: ${colors.cyan(servers.join(", "))}`);
      }
    }

    if (options.dryRun) {
      await handleDryRunOutput(
        [{
          label: `Updated Site Manifest (kind ${template.kind})`,
          kind: template.kind,
          template,
          filename: `delete-path-manifest-${template.kind}.json`,
        }],
        {
          outputDir: options.dryRunOutput,
          showKinds: parseDryRunShowKinds(options.dryRunShowKinds),
          interactive: false,
        },
      );
      if (options.includeBlobs) {
        console.log(
          colors.yellow(
            `Dry run only: ${blobHashes.length} blob(s) would be deleted from ${servers.length} server(s).`,
          ),
        );
      }
      console.log(
        colors.yellow("Dry run only: updated manifest was not signed or published."),
      );
      return 0;
    }

    if (!options.yes) {
      const confirm = await Confirm.prompt({
        message: `Remove ${removedCount} file(s) from the ${siteType}?`,
        default: false,
      });
      if (!confirm) {
        console.log(colors.yellow("Delete cancelled."));
        return 0;
      }
    }

    console.log(colors.cyan("\nSigning updated manifest..."));
    const updatedManifest = await signer.signEvent(template);

    console.log(colors.cyan("Publishing updated manifest to relays..."));
    const publishResult = await publishEventsToRelaysDetailed(trustedManifest.relays, [
      updatedManifest,
    ]);
    const eventResult = publishResult.eventResults[0];
    if (!eventResult || eventResult.successCount === 0) {
      console.log(colors.red("\n✗ Failed to publish the updated manifest to any relay"));
      return 1;
    }

    const successfulRelays = eventResult.relayResults
      .filter((result) => result.ok)
      .map((result) => result.relay);
    console.log(
      colors.green(`\n✓ Removed ${removedCount} file(s) from ${siteType}`),
    );
    console.log(colors.cyan(`Manifest: ${updatedManifest.id}`));
    console.log(colors.gray(`Relays: ${successfulRelays.join(", ")}`));

    if (options.includeBlobs) {
      if (blobHashes.length === 0) {
        console.log(colors.yellow("No unreferenced blobs to delete."));
      } else if (servers.length === 0) {
        console.log(colors.yellow(
          "No blossom servers found for blob deletion: pass --servers to delete blobs.",
        ));
      } else {
        console.log(colors.cyan("\n🌸 Deleting blobs from blossom servers..."));
        await deleteBlobsFromServers(blobHashes, servers, signer);
      }
    }

    return 0;
  } finally {
    await closeSigner();
  }
}

/**
 * Register the delete command
 */
export function registerDeleteCommand() {
  return nsyte
    .command("delete")
    .alias("purge")
    .alias("prg")
    .description(
      "Delete a site, or remove specific paths from it, and optionally its blobs from servers",
    )
    .arguments("[paths...:string]")
    .option("-r, --relays <relays:string>", "The nostr relays to use (comma separated)")
    .option(
      "-s, --servers <servers:string>",
      "The blossom servers to delete blobs from (comma separated)",
    )
    .option("--include-blobs", "Also delete blobs from blossom servers", { default: false })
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
      "The site identifier for named sites (kind 35128). If not provided, deletes root site (kind 15128).",
    )
    .option("--dry-run", "Preview delete events without publishing or deleting blobs.", {
      default: false,
    })
    .option("--dry-run-output <dir:string>", "Directory to write dry-run event JSON files.")
    .option(
      "--dry-run-show-kinds <kinds:string>",
      "Also print events of these kinds to stdout (comma-separated kind numbers).",
    )
    .option("-y, --yes", "Skip confirmation prompts", { default: false })
    .action(async (options, ...sitePaths: string[]) => {
      // Show deprecation notice if using purge alias
      const cmdName = Deno.args[0];
      if (cmdName === "purge") {
        console.log(
          colors.yellow("⚠️  The 'purge' command is deprecated. Please use 'delete' instead.\n"),
        );
      }

      log.debug(`Starting deleteCommand with options: ${JSON.stringify(options)}`);
      console.log(colors.bold.magenta("\nnsyte delete\n"));

      // The project config is optional: without one, sign with --sec / --prompt-sec and
      // take relays and servers from flags, the manifest, and the user's outbox relays.
      log.debug("Reading project file...");
      const config = readProjectFile(options.config);

      // Prompt for the secret at runtime if requested
      await resolvePromptSec(options, config?.bunkerPubkey);

      // Paths given: remove just those paths by publishing an updated manifest
      if (sitePaths.length > 0) {
        return Deno.exit(await deleteSitePaths(sitePaths, options, config));
      }

      // If --name is provided, use simplified flow to delete specific named site
      if (options.name) {
        const relays = resolveRelays(options, config, false);

        if (relays.length === 0) {
          console.log(
            colors.red(
              "No relays configured. Please specify with --relays.",
            ),
          );
          return Deno.exit(1);
        }

        // Initialize signer
        const signerResult = await createSigner({
          sec: options.sec,
          bunker: options.bunker,
          bunkerPubkey: config?.bunkerPubkey,
        });

        if ("error" in signerResult) {
          console.log(colors.red(`Failed to create signer: ${signerResult.error}`));
          return Deno.exit(1);
        }

        // The signer's pubkey is the site owner: only its own manifests can be deleted.
        const { signer, pubkey } = signerResult;

        const displayName = await getUserDisplayName(pubkey);

        console.log(formatSectionHeader("Configuration"));
        console.log(`User: ${colors.cyan(displayName)}`);
        console.log(`Relays: ${colors.cyan(relays.join(", "))}`);
        console.log(`Site: ${colors.cyan(options.name)}`);

        // Fetch the specific site manifest
        console.log(colors.cyan(`\nFetching site manifest for named site "${options.name}"...`));
        const trustedManifest = await fetchTrustedSiteManifestEvent(relays, pubkey, options.name);

        if (!trustedManifest.event) {
          const siteType = `named site "${options.name}"`;
          console.log(colors.red(`No manifest event found for ${siteType}`));
          return Deno.exit(1);
        }

        const manifest = trustedManifest.event;

        console.log(
          colors.gray(
            `Found manifest event: ${formatManifestIdWithAge(manifest.id, manifest.created_at)}`,
          ),
        );

        // Show what will be deleted
        const blobServers = options.servers
          ? options.servers.split(",").map((s: string) => s.trim()).filter((s: string) => s)
          : (config.servers || []);
        const { pathTags, treeBlobHashes, error: treeError } = await resolveManifestPathTags(
          manifest,
          { servers: blobServers },
        );
        warnUnresolvedHashtree(treeError);
        const fileCount = pathTags.length;

        console.log(
          colors.yellow(
            `\n⚠️  This will delete named site "${options.name}" (${fileCount} files):`,
          ),
        );

        // Show first few paths
        const paths = pathTags.slice(0, 5).map((tag) => tag[1]);
        paths.forEach((path) => console.log(`  - ${path}`));
        if (fileCount > 5) {
          console.log(`  ... and ${fileCount - 5} more files`);
        }

        if (options.dryRun) {
          const servers = options.includeBlobs
            ? resolveBlobDeleteServers(options.servers, config?.servers, manifest)
            : [];
          await handleDeleteDryRun(
            `named site "${options.name}"`,
            manifest,
            pathTags,
            options,
            servers,
            treeBlobHashes,
          );
          if ("close" in signer && typeof signer.close === "function") {
            await signer.close();
          }
          return Deno.exit(0);
        }

        // Confirm deletion
        if (!options.yes) {
          const confirm = await Confirm.prompt({
            message: "Are you sure you want to delete this site? This cannot be undone.",
            default: false,
          });

          if (!confirm) {
            console.log(colors.yellow("Delete cancelled."));
            return Deno.exit(0);
          }
        }

        // Create and publish delete event
        console.log(colors.cyan("\nCreating delete event..."));
        const deleteEvent = await createDeleteEvent(signer, [manifest]);

        console.log(colors.cyan("Publishing delete event to relays..."));
        const success = await publishEventsToRelays(trustedManifest.relays, [deleteEvent]);

        if (success) {
          console.log(
            colors.green(
              `\n✓ Successfully deleted named site "${options.name}" from relays`,
            ),
          );
          console.log(
            colors.dim(
              "Note: Relays may take time to process deletions, and some relays may not honor delete requests.",
            ),
          );
        } else {
          console.log(colors.red("\n✗ Failed to publish delete event to some or all relays"));
        }

        // Delete blobs from blossom servers if requested
        if (options.includeBlobs) {
          const servers = resolveBlobDeleteServers(options.servers, config?.servers, manifest);

          if (servers.length > 0) {
            console.log(colors.cyan("\n🌸 Deleting blobs from blossom servers..."));

            // Extract blob hashes from manifest path tags
            const blobHashes = new Set<string>(treeBlobHashes);
            for (const pathTag of pathTags) {
              // Path tag format: ["path", "/path", "sha256hash"]
              if (pathTag.length >= 3) {
                const sha256 = pathTag[2];
                if (sha256) {
                  blobHashes.add(sha256);
                }
              }
            }

            if (blobHashes.size === 0) {
              console.log(colors.yellow("No blob hashes found in manifest."));
            } else {
              console.log(
                `Found ${colors.bold(blobHashes.size.toString())} unique blobs to delete`,
              );

              await deleteBlobsFromServers(Array.from(blobHashes), servers, signer);
            }
          } else {
            console.log(colors.yellow(
              "No blossom servers found for blob deletion: pass --servers to delete blobs.",
            ));
          }
        }

        // Close signer if it's a bunker
        if ("close" in signer && typeof signer.close === "function") {
          await signer.close();
        }

        return Deno.exit(success ? 0 : 1);
      }

      // When --name is not provided, delete root site (kind 15128)
      const relays = resolveRelays(options, config, false);

      if (relays.length === 0) {
        console.log(
          colors.red(
            "No relays configured. Please specify with --relays.",
          ),
        );
        return Deno.exit(1);
      }

      // Initialize signer
      const signerResult = await createSigner({
        sec: options.sec,
        bunker: options.bunker,
        bunkerPubkey: config?.bunkerPubkey,
      });

      if ("error" in signerResult) {
        console.log(colors.red(`Failed to create signer: ${signerResult.error}`));
        return Deno.exit(1);
      }

      const { signer, pubkey } = signerResult;
      // Use signer's pubkey (it's the source of truth for signing)
      const displayName = await getUserDisplayName(pubkey);

      console.log(formatSectionHeader("Configuration"));
      console.log(`User: ${colors.cyan(displayName)}`);
      console.log(`Relays: ${colors.cyan(relays.join(", "))}`);

      // Fetch root site manifest (kind 15128, no d tag)
      console.log(colors.cyan("\nFetching root site manifest..."));
      const trustedManifest = await fetchTrustedSiteManifestEvent(relays, pubkey);

      if (!trustedManifest.event) {
        console.log(colors.red("No root site manifest event found."));
        return Deno.exit(1);
      }

      const manifest = trustedManifest.event;

      console.log(
        colors.gray(
          `Found manifest event: ${formatManifestIdWithAge(manifest.id, manifest.created_at)}`,
        ),
      );

      // Resolve servers if blob deletion is requested
      const servers = options.includeBlobs
        ? resolveBlobDeleteServers(options.servers, config?.servers, manifest)
        : [];
      if (options.includeBlobs && servers.length > 0) {
        console.log(`Blossom Servers: ${colors.cyan(servers.join(", "))}`);
      }

      // Show what will be deleted
      const { pathTags, treeBlobHashes, error: treeError } = await resolveManifestPathTags(
        manifest,
        { servers },
      );
      warnUnresolvedHashtree(treeError);
      const fileCount = pathTags.length;

      console.log(
        colors.yellow(`\n⚠️  This will delete root site (${fileCount} files):`),
      );

      // Show first few paths
      const paths = pathTags.slice(0, 5).map((tag) => tag[1]);
      paths.forEach((path) => console.log(`  - ${path}`));
      if (fileCount > 5) {
        console.log(`  ... and ${fileCount - 5} more files`);
      }

      if (options.dryRun) {
        await handleDeleteDryRun(
          "root site",
          manifest,
          pathTags,
          options,
          servers,
          treeBlobHashes,
        );
        if ("close" in signer && typeof signer.close === "function") {
          await signer.close();
        }
        return Deno.exit(0);
      }

      // Confirm deletion
      if (!options.yes) {
        const confirm = await Confirm.prompt({
          message: "Are you sure you want to delete the root site? This cannot be undone.",
          default: false,
        });

        if (!confirm) {
          console.log(colors.yellow("Delete cancelled."));
          return Deno.exit(0);
        }
      }

      // Create and publish delete event
      console.log(colors.cyan("\nCreating delete event..."));
      const deleteEvent = await createDeleteEvent(signer, [manifest]);

      console.log(colors.cyan("Publishing delete event to relays..."));
      const success = await publishEventsToRelays(trustedManifest.relays, [deleteEvent]);

      if (success) {
        console.log(
          colors.green("\n✓ Successfully deleted root site from relays"),
        );
        console.log(
          colors.dim(
            "Note: Relays may take time to process deletions, and some relays may not honor delete requests.",
          ),
        );
      } else {
        console.log(colors.red("\n✗ Failed to publish delete event to some or all relays"));
      }

      // Delete blobs from blossom servers if requested
      if (options.includeBlobs && servers.length > 0) {
        console.log(colors.cyan("\n🌸 Deleting blobs from blossom servers..."));

        // Extract blob hashes from manifest path tags
        const blobHashes = new Set<string>(treeBlobHashes);
        for (const pathTag of pathTags) {
          // Path tag format: ["path", "/path", "sha256hash"]
          if (pathTag.length >= 3) {
            const sha256 = pathTag[2];
            if (sha256) {
              blobHashes.add(sha256);
            }
          }
        }

        if (blobHashes.size === 0) {
          console.log(colors.yellow("No blob hashes found in events."));
        } else {
          console.log(`Found ${colors.bold(blobHashes.size.toString())} unique blobs to delete`);

          await deleteBlobsFromServers(Array.from(blobHashes), servers, signer);
        }
      } else if (options.includeBlobs) {
        console.log(
          colors.yellow(
            "No blossom servers found for blob deletion: pass --servers to delete blobs.",
          ),
        );
      }

      // Close signer if it's a bunker
      if ("close" in signer && typeof signer.close === "function") {
        await signer.close();
      }

      Deno.exit(success ? 0 : 1);
    }).error((error) => {
      handleError("Error deleting", error, {
        showConsole: true,
        exit: true,
        exitCode: 1,
        logger: log,
      });
    });
}
