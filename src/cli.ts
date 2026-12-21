#!/usr/bin/env -S deno run --allow-read --allow-write --allow-net --allow-env

self.addEventListener("unhandledrejection", (event) => {
  if (
    event.reason &&
    event.reason.message &&
    (event.reason.message.includes("rate-limit") ||
      event.reason.message.includes("noting too much"))
  ) {
    console.warn(`Rate limiting detected: ${event.reason.message}`);

    event.preventDefault();
  }
});

import { existsSync } from "@std/fs/exists";
import { join } from "@std/path";
import { registerAnnounceCommand } from "./commands/announce.ts";
import { registerBrowseCommand } from "./commands/browse.ts";
import { registerCICommand } from "./commands/ci.ts";
import { registerConfigCommand } from "./commands/config.ts";
import { registerCreateCommand } from "./commands/create.ts";
import { registerDebugCommand } from "./commands/debug.ts";
import { registerDeployCommand } from "./commands/deploy.ts";
import { registerDownloadCommand } from "./commands/download.ts";
import { registerGetCommand } from "./commands/get.ts";
import { registerInitCommand } from "./commands/init.ts";
import { registerListCommand } from "./commands/list.ts";
import { registerStatusCommand } from "./commands/status.ts";
import { registerSnapshotCommand } from "./commands/snapshot.ts";
import { registerDeleteCommand } from "./commands/delete.ts";
import { registerPutCommand } from "./commands/put.ts";
import { registerUndeployCommand } from "./commands/undeploy.ts";
import { registerRunCommand } from "./commands/run.ts";
import { registerServeCommand } from "./commands/serve.ts";
import { registerSitesCommand } from "./commands/sites.ts";
import { registerValidateCommand } from "./commands/validate.ts";
import nsyte from "./commands/root.ts";
import { cleanupConfigFiles } from "./lib/config-cleanup.ts";
import { createLogger } from "./lib/logger.ts";
import { pool } from "./lib/nostr.ts";

import { registerBunkerCommand } from "./commands/bunker.ts";
import { registerScanCommand } from "./commands/scan.ts";

const log = createLogger("cli");

// Register all commands
registerInitCommand();
registerDeployCommand();
registerListCommand();
registerStatusCommand();
registerSnapshotCommand();
registerSitesCommand();
registerBrowseCommand();
registerDownloadCommand();
registerGetCommand();
registerCICommand();
registerCreateCommand();
registerPutCommand();
registerRunCommand();
registerServeCommand();
registerDeleteCommand();
registerUndeployCommand();
registerValidateCommand();
registerDebugCommand();
registerAnnounceCommand();
registerConfigCommand();
registerBunkerCommand();
registerScanCommand();

/**
 * Main function - the entry point for the command line
 */
async function main() {
  try {
    // Clean up any invalid config files on startup
    try {
      const currentDir = Deno.cwd();
      // Only run cleanup if we're in a project directory (has .nsite folder)
      if (existsSync(join(currentDir, ".nsite"))) {
        await cleanupConfigFiles(false); // Non-interactive cleanup
      }
    } catch (error) {
      log.debug(`Config cleanup check failed: ${error}`);
    }

    await nsyte.parse(Deno.args);

    // Close relays after command execution
    log.debug("Closing relays");
    pool.close();
    log.debug("Relays closed");

    // TODO: applesauce no longer holds the process open, but some commands still race promises
    // against uncleared setTimeout timers (e.g. bunker connect/getPublicKey timeouts), which would
    // delay exit by up to 30s. Remove once those timers are cleared.
    Deno.exit(0);
  } catch (error: unknown) {
    const errorMessage = error instanceof Error ? error.message : String(error);
    log.error(`CLI error: ${errorMessage}`);
    console.error(`Error: ${errorMessage}`);
    Deno.exit(1);
  }
}

main().catch((err) => {
  console.error("Unexpected error:", err);
  Deno.exit(1);
});
