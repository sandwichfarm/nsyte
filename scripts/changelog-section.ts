/**
 * Prints the CHANGELOG.md section for one version, without its heading.
 * The release workflow uses it as the body of the GitHub release.
 *
 * Usage:
 *   deno run --allow-read scripts/changelog-section.ts 0.29.1 [CHANGELOG.md]
 *
 * Exits 1 when the version has no section.
 */

/** Returns the body of the `## <version>` section of a changelog, or undefined. */
export function extractChangelogSection(changelog: string, version: string): string | undefined {
  const lines = changelog.split(/\r?\n/);
  const wanted = version.replace(/^v/, "");
  const heading = /^##\s+v?(\S+)/;

  const start = lines.findIndex((line) => heading.exec(line)?.[1] === wanted);
  if (start === -1) return undefined;

  let end = lines.length;
  for (let i = start + 1; i < lines.length; i++) {
    if (heading.test(lines[i])) {
      end = i;
      break;
    }
  }

  const body = lines.slice(start + 1, end).join("\n").trim();
  return body.length > 0 ? body : undefined;
}

if (import.meta.main) {
  const [version, path = "CHANGELOG.md"] = Deno.args;
  if (!version) {
    console.error("Usage: changelog-section.ts <version> [CHANGELOG.md]");
    Deno.exit(2);
  }

  const section = extractChangelogSection(await Deno.readTextFile(path), version);
  if (!section) {
    console.error(`No section for ${version} in ${path}`);
    Deno.exit(1);
  }
  console.log(section);
}
