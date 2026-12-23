/**
 * Update the Nix source hash for the Git revision pinned in Cargo.lock.
 * The lockfile already supplies the checksums for registry crates.
 * Run with `deno task nix:update` after updating rustic-applesauce.
 */
const cargoLock = await Deno.readTextFile("Cargo.lock");
const dependency = cargoLock.split("[[package]]").find((entry) =>
  entry.includes('name = "rustic-applesauce"')
);
const version = dependency?.match(/^version = "([^"]+)"$/m)?.[1];
const revision = dependency?.match(
  /^source = "git\+https:\/\/github\.com\/hzrd149\/rustic-applesauce[^#]*#([0-9a-f]{40})"$/m,
)?.[1];
if (!version || !revision) {
  throw new Error("Cannot find the rustic-applesauce Git revision in Cargo.lock.");
}

const result = await new Deno.Command("nix", {
  args: ["flake", "prefetch", "--json", `github:hzrd149/rustic-applesauce/${revision}`],
  stderr: "inherit",
}).output();
if (!result.success) Deno.exit(result.code);

const { hash } = JSON.parse(new TextDecoder().decode(result.stdout));
if (!/^sha256-[A-Za-z0-9+/]{43}=$/.test(hash)) {
  throw new Error("Nix did not return a SHA-256 source hash.");
}

const path = "nix/package.nix";
const source = await Deno.readTextFile(path);
const entry = /"rustic-applesauce-[^"]+" = "sha256-[^"]+";/g;
if (source.match(entry)?.length !== 1) {
  throw new Error(`Expected one rustic-applesauce output hash in ${path}.`);
}
const updated = source.replace(entry, `"rustic-applesauce-${version}" = "${hash}";`);
if (updated !== source) await Deno.writeTextFile(path, updated);
console.log(`rustic-applesauce ${version} (${revision}) ${hash}`);
