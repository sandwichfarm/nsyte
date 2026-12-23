// The site, release checksums and workflow all share this asset list.
import { pathToFileURL } from "node:url";
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";

const platforms = [
  ["macos-arm64", "macOS", "Apple Silicon"],
  ["macos-x64", "macOS", "Intel"],
  ["linux", "Linux", "x86-64"],
  ["windows", "Windows", "x64"],
];

/** Derive one Next prerelease from an ordinary Stable version. */
export function nextRelease(base) {
  if (
    typeof base !== "string" ||
    !/^(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)$/.test(base)
  ) {
    throw new Error(`Expected a Stable version in deno.json, got ${base}`);
  }
  const version = `${base}-rust`;
  const tag = `v${version}`;
  const url = `https://github.com/sandwichfarm/nsyte/releases/download/${tag}`;
  const downloads = platforms.map(([target, os, arch]) => {
    const ext = target === "windows" ? ".exe" : "";
    const file = `nsyte-${target}-${version}${ext}`;
    const compressed = `nsyte-${target}-compressed-${version}${ext}`;
    return { os, arch, file, compressed };
  });
  const files = downloads.flatMap(({ file, compressed }) => [file, compressed]);
  return { version, tag, url, downloads, files };
}

/** Render ordinary links. Visitors need neither JavaScript nor GitHub API access. */
export function renderPage(template, { downloads, url, tag }) {
  const links = downloads.map(({ os, arch, file }) =>
    `<a class="download" href="${url}/${file}">
      <span>${os} <small>${arch}</small></span><span aria-hidden="true">↓</span>
    </a>`
  );
  return template.replaceAll(/\{\{\s*tag\s*\}\}/g, tag).replaceAll(/\{\{\s*url\s*\}\}/g, url)
    .replace("<!-- downloads -->", links.join("\n"));
}

/** Reject missing and empty matrix artifacts before GitHub creates a tag. */
export function checksums({ files }, read) {
  return files.map((name) => {
    const contents = read(name);
    if (!contents.length) throw new Error(`Empty release file: ${name}`);
    return `${createHash("sha256").update(contents).digest("hex")}  ${name}\n`;
  }).join("");
}

if (
  process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href
) {
  const release = nextRelease(
    JSON.parse(readFileSync("deno.json", "utf8")).version,
  );
  switch (process.argv[2]) {
    case "version":
      console.log(release.version);
      break;
    case "files":
      console.log(release.files.join("\n"));
      break;
    case "site":
      writeFileSync(
        "dist/rust/index.html",
        renderPage(readFileSync("website/src/next.html", "utf8"), release),
      );
      break;
    case "checksums":
      writeFileSync(
        "artifacts/SHA256SUMS",
        checksums(release, (name) => readFileSync(`artifacts/${name}`)),
      );
      break;
    default:
      throw new Error(
        "Usage: node scripts/next.mjs version|files|site|checksums",
      );
  }
}
