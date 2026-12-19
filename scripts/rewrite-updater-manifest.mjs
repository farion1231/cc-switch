#!/usr/bin/env node
// Rewrites the Tauri updater manifest (latest.json) so its download URLs point
// at the R2 mirror instead of GitHub Releases. Minisign signatures cover file
// contents, not URLs, so they stay valid unchanged — the updater still verifies
// every downloaded artifact against the pubkey baked into the app.
//
// Usage: node scripts/rewrite-updater-manifest.mjs <latest-json> <tag> <base-url> [output]

import { readFileSync, realpathSync, writeFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

const GITHUB_PREFIX = "https://github.com/";

export function rewriteUpdaterManifest(manifest, tag, baseUrl) {
  if (!manifest || typeof manifest !== "object" || Array.isArray(manifest)) {
    throw new Error("Invalid updater manifest");
  }

  const rewritten = structuredClone(manifest);
  const platforms = Object.entries(rewritten.platforms ?? {});
  if (platforms.length === 0) {
    throw new Error("No platforms found in updater manifest");
  }

  const normalizedBase = baseUrl.replace(/\/+$/, "");
  // Mirrored artifacts live at <base>/<tag>/<file>; on GitHub they live at
  // .../releases/download/<tag>/<file>. Rebuild from the filename rather than
  // prefix-replacing so a layout change on either side fails loudly here.
  for (const [key, entry] of platforms) {
    if (
      typeof entry?.url !== "string" ||
      typeof entry?.signature !== "string"
    ) {
      throw new Error(`Platform ${key} is missing url or signature`);
    }
    if (
      !entry.url.startsWith(GITHUB_PREFIX) ||
      !entry.url.includes(`/releases/download/${tag}/`)
    ) {
      throw new Error(
        `Platform ${key} has unexpected url for ${tag}: ${entry.url}`,
      );
    }
    const name = entry.url.split("/").pop();
    if (!name) {
      throw new Error(
        `Platform ${key} has unexpected url for ${tag}: ${entry.url}`,
      );
    }
    entry.url = `${normalizedBase}/${tag}/${name}`;
  }

  return rewritten;
}

function main(argv) {
  const [input, tag, baseUrl, output = "latest-r2.json"] = argv;

  if (!input || !tag || !baseUrl) {
    console.error(
      "Usage: node scripts/rewrite-updater-manifest.mjs <latest-json> <tag> <base-url> [output]",
    );
    process.exitCode = 1;
    return;
  }

  try {
    const manifest = JSON.parse(readFileSync(input, "utf8"));
    const rewritten = rewriteUpdaterManifest(manifest, tag, baseUrl);
    writeFileSync(output, `${JSON.stringify(rewritten, null, 2)}\n`);
    console.log(
      `Wrote ${output} with ${Object.keys(rewritten.platforms).length} platforms pointing at ${baseUrl.replace(/\/+$/, "")}/${tag}/`,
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
