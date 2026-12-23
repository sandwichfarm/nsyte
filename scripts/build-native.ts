/**
 * Preserve the existing dist/ names for deno task compile and its target aliases.
 * Cargo reports the executable path, including any custom target directory.
 */
const GLIBC_VERSION = "2.28";
const targets = {
  host: { triple: "", name: "nsyte" },
  linux: { triple: "x86_64-unknown-linux-gnu", name: "nsyte-linux" },
  "linux-portable": { triple: `x86_64-unknown-linux-gnu.${GLIBC_VERSION}`, name: "nsyte-linux" },
  macos: { triple: "x86_64-apple-darwin", name: "nsyte-macos" },
  "macos-arm64": { triple: "aarch64-apple-darwin", name: "nsyte-macos-arm64" },
  windows: { triple: "x86_64-pc-windows-msvc", name: "nsyte-windows" },
};

/** Reject binaries that silently picked up the build host's newer glibc symbols. */
async function checkGlibc(executable: string): Promise<void> {
  const result = await new Deno.Command("readelf", {
    args: ["--version-info", "--wide", executable],
    env: { LC_ALL: "C" },
    stderr: "inherit",
  }).output();
  if (!result.success) Deno.exit(result.code);

  const info = new TextDecoder().decode(result.stdout);
  const versions = Array.from(info.matchAll(/\bName:\s+GLIBC_(\S+)/g), (match) => match[1]);
  if (!versions.length) throw new Error("readelf found no glibc version requirements.");
  const incompatible = versions.filter((version) =>
    !/^\d+\.\d+(?:\.\d+)?$/.test(version) ||
    version.localeCompare(GLIBC_VERSION, "en", { numeric: true }) > 0
  );
  if (incompatible.length) {
    throw new Error(
      `Incompatible with glibc ${GLIBC_VERSION}. Found GLIBC_${incompatible.join(", GLIBC_")}.`,
    );
  }
  console.log(
    `Required glibc symbol versions meet the ${GLIBC_VERSION} limit (${versions.join(", ")}).`,
  );
}

const compress = Deno.args[0] === "--compress";
const platform = Deno.args[compress ? 1 : 0] ?? "host";
if (!Object.hasOwn(targets, platform)) {
  throw new Error(`Unknown platform "${platform}". Expected ${Object.keys(targets).join(", ")}.`);
}
const { triple, name } = targets[platform as keyof typeof targets];
if (compress) {
  const windows = triple ? triple.includes("-windows-") : Deno.build.os === "windows";
  const macos = triple ? triple.endsWith("-apple-darwin") : Deno.build.os === "darwin";
  const ext = windows ? ".exe" : "";
  const output = `dist/${name}-compressed${ext}`;
  await Deno.copyFile(`dist/${name}${ext}`, output);
  if (macos) {
    // Keep the historical filename without forcing unsupported Mach-O packing.
    console.log(`Using the native macOS executable for ${output}`);
    Deno.exit(0);
  }
  const result = await new Deno.Command("upx", {
    args: ["--best", "--lzma", output],
    stdout: "inherit",
    stderr: "inherit",
  }).output();
  Deno.exit(result.code);
}

const build = await new Deno.Command("cargo", {
  args: [
    platform === "linux-portable" ? "zigbuild" : "build",
    "--locked",
    "--release",
    "--bin",
    "nsyte",
    "--message-format=json-render-diagnostics",
    ...(triple ? ["--target", triple] : []),
  ],
  stderr: "inherit",
}).output();

if (!build.success) Deno.exit(build.code);

const messages = new TextDecoder().decode(build.stdout).trim().split("\n");
const artifact = messages.map((line) => JSON.parse(line)).find((message) =>
  message.reason === "compiler-artifact" && message.target.name === "nsyte" && message.executable
);
if (!artifact) throw new Error("Cargo did not report an nsyte executable.");

if (platform === "linux-portable") await checkGlibc(artifact.executable);

const extension = artifact.executable.endsWith(".exe") ? ".exe" : "";
const output = `dist/${name}${extension}`;
await Deno.mkdir("dist", { recursive: true });
await Deno.copyFile(artifact.executable, output);
console.log(`Built ${output}`);
