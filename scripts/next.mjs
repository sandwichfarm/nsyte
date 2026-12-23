// The site, release checksums and workflow all share this asset list.
import { pathToFileURL } from "node:url";
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";

const platforms = [
  {
    name: "macos-arm",
    runner: "macos-26",
    target: "aarch64-apple-darwin",
    asset: "nsyte-macos-arm64",
    extension: "",
    os: "macOS",
    arch: "Apple Silicon",
  },
  {
    name: "macos-intel",
    runner: "macos-26-intel",
    target: "x86_64-apple-darwin",
    asset: "nsyte-macos-x64",
    extension: "",
    os: "macOS",
    arch: "Intel",
  },
  {
    name: "linux",
    runner: "ubuntu-24.04",
    target: "x86_64-unknown-linux-gnu",
    asset: "nsyte-linux",
    extension: "",
    os: "Linux",
    arch: "x86-64",
  },
  {
    name: "windows",
    runner: "windows-latest",
    target: "x86_64-pc-windows-msvc",
    asset: "nsyte-windows",
    extension: ".exe",
    os: "Windows",
    arch: "x64",
  },
];

/** Only the canonical rust push can request an owner-approved Mac build. */
export function buildPlan(env) {
  const localMac = env.NEXT_LOCAL_MAC === "true" &&
    env.GITHUB_REPOSITORY === "sandwichfarm/nsyte" && env.GITHUB_REPOSITORY_ID === "956644924" &&
    env.GITHUB_EVENT_NAME === "push" && env.GITHUB_REF === "refs/heads/rust";
  const include = platforms
    .filter(({ name }) => !localMac || name !== "macos-arm")
    .map(({ name, runner, target, asset, extension }) => ({
      name,
      runner,
      target,
      asset,
      extension,
    }));
  return { localMac, matrix: { include } };
}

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
  const downloads = platforms.map(({ asset, extension, os, arch }) => {
    const file = `${asset}-${version}${extension}`;
    const compressed = `${asset}-compressed-${version}${extension}`;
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
    case "plan": {
      const { localMac, matrix } = buildPlan(process.env);
      console.log("local_mac=" + localMac);
      console.log("matrix=" + JSON.stringify(matrix));
      break;
    }
    case "version":
      console.log(release.version);
      break;
    case "files":
      console.log(release.files.join("\n"));
      break;
    case "site":
      writeFileSync(
        "dist/next/index.html",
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
        "Usage: node scripts/next.mjs plan|version|files|site|checksums",
      );
  }
}
