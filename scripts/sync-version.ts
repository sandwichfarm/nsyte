/**
 * Syncs the deno.json version, the source of truth for the CLI and JSR.
 *
 * Usage:
 *   deno run --allow-read --allow-write --allow-env scripts/sync-version.ts 1.2.3
 *   VERSION=1.2.3 deno run --allow-read --allow-write --allow-env scripts/sync-version.ts
 *   deno run --allow-read --allow-write --allow-env scripts/sync-version.ts --from-package
 *
 * `--from-package` copies the version from package.json. `changeset version` bumps
 * package.json, and the `version-packages` npm script runs this afterwards.
 */

async function resolveVersion(): Promise<string | undefined> {
  if (Deno.args[0] === "--from-package") {
    const packageJson = JSON.parse(await Deno.readTextFile("package.json"));
    return packageJson.version;
  }
  return Deno.args[0] || Deno.env.get("VERSION");
}

const versionArg = await resolveVersion();

if (!versionArg) {
  console.error(
    "Version not provided. Pass it as an argument, set VERSION, or use --from-package.",
  );
  Deno.exit(1);
}

const version = versionArg.startsWith("v") ? versionArg.slice(1) : versionArg;

if (!/^\d+\.\d+\.\d+([-+].+)?$/.test(version)) {
  console.error(`"${version}" is not a valid semantic version.`);
  Deno.exit(1);
}

const denoJsonPath = "deno.json";
const denoJson = JSON.parse(await Deno.readTextFile(denoJsonPath));
denoJson.version = version;
await Deno.writeTextFile(denoJsonPath, JSON.stringify(denoJson, null, 2) + "\n");

console.log(`Version synced to ${version} in deno.json`);
