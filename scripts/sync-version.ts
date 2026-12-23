/**
 * Keep deno.json, Cargo.toml and the root Cargo.lock package in sync.
 *
 * Run `deno task version 1.2.3` for recovery or `deno task version --check` in CI.
 * Changesets bumps package.json, then runs this script with --from-package.
 * Versioning does not resolve or upgrade dependencies.
 */
const denoJson = JSON.parse(await Deno.readTextFile("deno.json"));
const cargoToml = await Deno.readTextFile("Cargo.toml");
const cargoLock = await Deno.readTextFile("Cargo.lock");

// Match the package's own version only, leaving dependency versions as-is.
const manifestEntry = /^(\[package\]\r?\n(?:(?!\[)[^\n]*\n)*?version\s*=\s*")([^"]+)"/m;
const lockEntry = /^(\[\[package\]\]\r?\nname = "nsyte"\r?\nversion = ")([^"]+)"/m;
const manifestVersion = manifestEntry.exec(cargoToml)?.[2];
const lockedVersion = lockEntry.exec(cargoLock)?.[2];
if (!manifestVersion || !lockedVersion) {
  throw new Error("Cannot find nsyte's package version in Cargo.toml or Cargo.lock.");
}

const mode = Deno.args[0];
if (mode === "--check") {
  const versions = {
    "deno.json": denoJson.version,
    "package.json": JSON.parse(await Deno.readTextFile("package.json")).version,
    "Cargo.toml": manifestVersion,
    "Cargo.lock": lockedVersion,
  };
  if (new Set(Object.values(versions)).size !== 1) {
    console.error("Version mismatch. Run deno task version --from-package.", versions);
    Deno.exit(1);
  }
  console.log(`Versions match ${denoJson.version}`);
  Deno.exit(0);
}

const rawVersion = mode === "--from-package"
  ? JSON.parse(await Deno.readTextFile("package.json")).version
  : mode || Deno.env.get("VERSION");
if (!rawVersion) {
  console.error(
    "Version not provided. Pass it as an argument, set VERSION, or use --from-package.",
  );
  Deno.exit(1);
}

const version = rawVersion.replace(/^v/, "");
const semver =
  /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$/;
const parsed = semver.exec(version);
if (!parsed || parsed[4]?.split(".").some((id) => /^0\d+$/.test(id))) {
  console.error(`"${version}" is not a valid semantic version.`);
  Deno.exit(1);
}

denoJson.version = version;
await Deno.writeTextFile("deno.json", JSON.stringify(denoJson, null, 2) + "\n");
await Deno.writeTextFile(
  "Cargo.toml",
  cargoToml.replace(manifestEntry, (_, prefix) => `${prefix}${version}"`),
);
await Deno.writeTextFile(
  "Cargo.lock",
  cargoLock.replace(lockEntry, (_, prefix) => `${prefix}${version}"`),
);
console.log(`Version synced to ${version} in deno.json, Cargo.toml and Cargo.lock`);
