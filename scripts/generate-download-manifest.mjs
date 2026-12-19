#!/usr/bin/env node
// Generates the website download manifest (manifest.json) from a directory of
// downloaded release assets. Consumed by ccswitch.io/download. The manifest
// schema is mirrored in cc-switch-website/src/lib/downloads.ts — keep both in
// sync when changing fields or classification rules.
//
// Usage: node scripts/generate-download-manifest.mjs <assets-dir> <tag> <base-url> [output] [pub-date]

import { createHash } from "node:crypto";
import {
  readdirSync,
  readFileSync,
  realpathSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

// Longer suffixes must come before their shorter counterparts
// (e.g. -Windows-arm64.msi before -Windows.msi).
export const DOWNLOAD_MANIFEST_RULES = [
  { suffix: "-macOS.dmg", platform: "macos", kind: "dmg", arch: "universal" },
  { suffix: "-macOS.zip", platform: "macos", kind: "zip", arch: "universal" },
  {
    suffix: "-Windows-arm64-Portable.zip",
    platform: "windows",
    kind: "portable",
    arch: "arm64",
  },
  {
    suffix: "-Windows-Portable.zip",
    platform: "windows",
    kind: "portable",
    arch: "x64",
  },
  {
    suffix: "-Windows-arm64.msi",
    platform: "windows",
    kind: "msi",
    arch: "arm64",
  },
  { suffix: "-Windows.msi", platform: "windows", kind: "msi", arch: "x64" },
  {
    suffix: "-Linux-arm64.AppImage",
    platform: "linux",
    kind: "appimage",
    arch: "arm64",
  },
  {
    suffix: "-Linux-x86_64.AppImage",
    platform: "linux",
    kind: "appimage",
    arch: "x64",
  },
  { suffix: "-Linux-arm64.deb", platform: "linux", kind: "deb", arch: "arm64" },
  { suffix: "-Linux-x86_64.deb", platform: "linux", kind: "deb", arch: "x64" },
  { suffix: "-Linux-arm64.rpm", platform: "linux", kind: "rpm", arch: "arm64" },
  { suffix: "-Linux-x86_64.rpm", platform: "linux", kind: "rpm", arch: "x64" },
];

export function buildDownloadManifest({
  assetsDir,
  tag,
  baseUrl,
  pubDate = new Date(),
}) {
  if (!assetsDir || !tag || !baseUrl) {
    throw new Error("assetsDir, tag and baseUrl are required");
  }
  if (!(pubDate instanceof Date) || Number.isNaN(pubDate.getTime())) {
    throw new Error("Invalid pub-date");
  }

  const normalizedBase = baseUrl.replace(/\/+$/, "");
  const files = [];

  for (const name of readdirSync(assetsDir).sort()) {
    // Unmatched files (.sig, .tar.gz updater artifacts, latest.json) are
    // deliberately skipped — they are not user-facing downloads.
    const rule = DOWNLOAD_MANIFEST_RULES.find((entry) =>
      name.endsWith(entry.suffix),
    );
    if (!rule) continue;
    const filePath = join(assetsDir, name);
    files.push({
      platform: rule.platform,
      kind: rule.kind,
      arch: rule.arch,
      name,
      size: statSync(filePath).size,
      sha256: createHash("sha256").update(readFileSync(filePath)).digest("hex"),
      url: `${normalizedBase}/${tag}/${encodeURIComponent(name)}`,
    });
  }

  if (files.length === 0) {
    throw new Error(`No release assets matched in ${assetsDir}`);
  }

  return {
    version: tag.replace(/^v/, ""),
    tag,
    pubDate: pubDate.toISOString(),
    files,
  };
}

function main(argv) {
  const [assetsDir, tag, baseUrl, output = "manifest.json", pubDateArg] = argv;

  if (!assetsDir || !tag || !baseUrl) {
    console.error(
      "Usage: node scripts/generate-download-manifest.mjs <assets-dir> <tag> <base-url> [output] [pub-date]",
    );
    process.exitCode = 1;
    return;
  }

  // Prefer the release's real publishedAt (passed by CI) over generation time.
  const pubDate = pubDateArg ? new Date(pubDateArg) : new Date();
  if (Number.isNaN(pubDate.getTime())) {
    console.error(`Invalid pub-date: ${pubDateArg}`);
    process.exitCode = 1;
    return;
  }

  try {
    const manifest = buildDownloadManifest({
      assetsDir,
      tag,
      baseUrl,
      pubDate,
    });
    writeFileSync(output, `${JSON.stringify(manifest, null, 2)}\n`);
    console.log(
      `Wrote ${output} with ${manifest.files.length} files for ${tag}`,
    );
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}

let isDirectRun = false;
if (process.argv[1]) {
  try {
    isDirectRun =
      import.meta.url === pathToFileURL(realpathSync(process.argv[1])).href;
  } catch {
    isDirectRun = false;
  }
}
if (isDirectRun) main(process.argv.slice(2));
