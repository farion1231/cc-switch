#!/usr/bin/env node

import { execFileSync, spawnSync } from "node:child_process";
import { appendFileSync, readFileSync, realpathSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const FORCE_ALL_EXACT_PATHS = new Set([
  "src-tauri/Cargo.toml",
  "src-tauri/Cargo.lock",
  "src-tauri/.config/nextest.toml",
  "rust-toolchain.toml",
  "clippy.toml",
  ".clippy.toml",
  "src-tauri/clippy.toml",
  "src-tauri/.clippy.toml",
  "rustfmt.toml",
  ".rustfmt.toml",
  "src-tauri/rustfmt.toml",
  "src-tauri/.rustfmt.toml",
  ".github/workflows/ci.yml",
  ".github/scripts/affected-crates.mjs",
]);

function normalizeSlashes(value) {
  const replaced = value.replaceAll("\\", "/").replace(/\/+$/, "");
  return replaced || "/";
}

function normalizeDriveLetter(value) {
  return /^[A-Z]:(?=\/|$)/.test(value)
    ? `${value[0].toLowerCase()}${value.slice(1)}`
    : value;
}

function isAbsolutePath(value) {
  return value.startsWith("/") || /^[A-Za-z]:(?:\/|$)/.test(value);
}

function toRepoRelative(targetPath, repoRoot) {
  const normRoot = normalizeDriveLetter(normalizeSlashes(repoRoot));
  const normTarget = normalizeDriveLetter(normalizeSlashes(targetPath));
  const rel = path.posix.relative(normRoot, normTarget);
  return rel === "." ? "" : rel;
}

function normalizeChangedFile(filePath) {
  const trimmed = String(filePath).trim();
  if (!trimmed) {
    return "";
  }
  return trimmed.replaceAll("\\", "/").replace(/^(?:\.\/)+/, "");
}

function isInsideDir(filePath, dirPath) {
  if (dirPath === "") {
    return true;
  }
  return filePath === dirPath || filePath.startsWith(`${dirPath}/`);
}

function isForceAllPath(filePath) {
  if (FORCE_ALL_EXACT_PATHS.has(filePath)) {
    return true;
  }
  if (/^tests\/config\/[^/]+\.json$/.test(filePath)) {
    return true;
  }
  if (
    filePath.startsWith(".cargo/") ||
    filePath.startsWith("src-tauri/.cargo/") ||
    filePath.startsWith("tests/fixtures/") ||
    filePath.startsWith("src-tauri/tests/")
  ) {
    return true;
  }
  return false;
}

function sanitizeGithubOutputValue(value) {
  return String(value).replace(/[\r\n]+/g, " ");
}

function tryRealpath(targetPath) {
  try {
    return realpathSync(targetPath);
  } catch {
    return path.resolve(targetPath);
  }
}

/**
 * Compute the Cargo workspace crates affected by a list of changed files.
 */
export function computeAffectedCrates({
  metadata,
  repoRoot,
  changedFiles = [],
  forceAll = false,
}) {
  if (!metadata || !Array.isArray(metadata.packages)) {
    throw new Error("Invalid cargo metadata: missing packages array");
  }
  if (
    !Array.isArray(metadata.workspace_members) ||
    metadata.workspace_members.length === 0
  ) {
    throw new Error("Invalid cargo metadata: missing workspace_members");
  }

  const effectiveRepoRoot =
    typeof repoRoot === "string" && repoRoot.length > 0
      ? repoRoot
      : typeof metadata.workspace_root === "string" &&
          metadata.workspace_root.length > 0
        ? path.posix.dirname(normalizeSlashes(metadata.workspace_root))
        : "";

  if (!effectiveRepoRoot) {
    throw new Error(
      "repoRoot is required when metadata.workspace_root is not set",
    );
  }

  const workspaceRelDir =
    typeof metadata.workspace_root === "string" &&
    metadata.workspace_root.length > 0
      ? toRepoRelative(metadata.workspace_root, effectiveRepoRoot)
      : "src-tauri";

  if (workspaceRelDir.startsWith("..")) {
    throw new Error(
      `workspace_root "${metadata.workspace_root}" is outside repoRoot "${effectiveRepoRoot}"`,
    );
  }

  const memberIds = new Set(metadata.workspace_members);
  const members = metadata.packages
    .filter((pkg) => memberIds.has(pkg.id))
    .map((pkg) => {
      if (typeof pkg.manifest_path !== "string" || !pkg.manifest_path) {
        throw new Error(
          `Workspace member "${pkg.name}" is missing manifest_path`,
        );
      }
      const manifestDir = path.posix.dirname(
        normalizeSlashes(pkg.manifest_path),
      );
      const relDir = toRepoRelative(manifestDir, effectiveRepoRoot);
      if (relDir.startsWith("..")) {
        throw new Error(
          `Workspace member "${pkg.name}" at "${manifestDir}" is outside repoRoot "${effectiveRepoRoot}"`,
        );
      }
      return {
        id: pkg.id,
        name: pkg.name,
        manifestDir,
        relDir,
        dependencies: Array.isArray(pkg.dependencies) ? pkg.dependencies : [],
      };
    });

  if (members.length === 0) {
    throw new Error(
      "No packages in cargo metadata matched workspace_members ids",
    );
  }

  const allSortedMembers = members.map((m) => m.name).sort();
  const memberByName = new Map(members.map((m) => [m.name, m]));
  const memberByDir = new Map(members.map((m) => [m.relDir, m]));

  const rootMember =
    members.find((m) => m.relDir === workspaceRelDir) ??
    memberByName.get("cc-switch") ??
    null;
  const rootPkgName = rootMember ? rootMember.name : null;

  const reverseDeps = new Map(members.map((m) => [m.name, new Set()]));
  for (const pkg of members) {
    for (const dep of pkg.dependencies) {
      let target = null;
      if (typeof dep.path === "string" && dep.path.length > 0) {
        const normDepPath = normalizeSlashes(dep.path);
        const resolvedDepDir = isAbsolutePath(normDepPath)
          ? normDepPath
          : path.posix.resolve(pkg.manifestDir, normDepPath);
        const depRelDir = toRepoRelative(resolvedDepDir, effectiveRepoRoot);
        target = memberByDir.get(depRelDir) ?? null;
      }
      if (!target && dep.source == null && typeof dep.name === "string") {
        target = memberByName.get(dep.name) ?? null;
      }
      if (target && target.name !== pkg.name) {
        reverseDeps.get(target.name).add(pkg.name);
      }
    }
  }

  if (forceAll) {
    return {
      mode: "workspace",
      packages: allSortedMembers,
      cargo_args: "--workspace",
      touches_tauri_shell: true,
      reason: "force-all requested",
    };
  }

  const normalizedFiles = Array.from(changedFiles, normalizeChangedFile).filter(
    Boolean,
  );

  for (const file of normalizedFiles) {
    if (isForceAllPath(file)) {
      return {
        mode: "workspace",
        packages: allSortedMembers,
        cargo_args: "--workspace",
        touches_tauri_shell: true,
        reason: `workspace-wide trigger: ${file}`,
      };
    }
  }

  const membersByPrefixDesc = [...members].sort(
    (a, b) => b.relDir.length - a.relDir.length || a.name.localeCompare(b.name),
  );
  const cratesPrefix = workspaceRelDir
    ? `${workspaceRelDir}/crates/`
    : "crates/";
  const subCratesByPrefixDesc = membersByPrefixDesc.filter((m) =>
    m.relDir.startsWith(cratesPrefix),
  );

  const directPackages = new Set();
  for (const file of normalizedFiles) {
    if (file.startsWith(cratesPrefix)) {
      const owner = subCratesByPrefixDesc.find((member) =>
        isInsideDir(file, member.relDir),
      );
      if (!owner) {
        return {
          mode: "workspace",
          packages: allSortedMembers,
          cargo_args: "--workspace",
          touches_tauri_shell: true,
          reason: `unknown crate path: ${file}`,
        };
      }
      directPackages.add(owner.name);
      continue;
    }

    const owner = membersByPrefixDesc.find((member) =>
      isInsideDir(file, member.relDir),
    );
    if (owner) {
      directPackages.add(owner.name);
    }
  }

  if (directPackages.size === 0) {
    return {
      mode: "none",
      packages: [],
      cargo_args: "",
      touches_tauri_shell: false,
      reason: "no backend files changed",
    };
  }

  const affected = new Set(directPackages);
  const queue = [...directPackages];
  while (queue.length > 0) {
    const current = queue.shift();
    for (const dependent of reverseDeps.get(current) ?? []) {
      if (!affected.has(dependent)) {
        affected.add(dependent);
        queue.push(dependent);
      }
    }
  }

  const sortedDirect = [...directPackages].sort();
  const sortedAffected = [...affected].sort();

  if (sortedAffected.length === allSortedMembers.length) {
    return {
      mode: "workspace",
      packages: allSortedMembers,
      cargo_args: "--workspace",
      touches_tauri_shell: true,
      reason: `all workspace crates affected via ${sortedDirect.join(", ")}`,
    };
  }

  return {
    mode: "packages",
    packages: sortedAffected,
    cargo_args: sortedAffected.map((pkg) => `-p ${pkg}`).join(" "),
    touches_tauri_shell: rootPkgName !== null && affected.has(rootPkgName),
    reason: `affected crates via ${sortedDirect.join(", ")}`,
  };
}

/**
 * Probe whether `cargo` is available and return an environment that prefers a
 * preinstalled `stable` rustup toolchain when `RUSTUP_TOOLCHAIN` is unset.
 * Probes run in `tmpdir()` so repo-root `rust-toolchain.toml` never triggers
 * a rustup download during frontend tests or lightweight CI metadata checks.
 */
export function resolveCargoEnv(baseEnv = process.env) {
  const probeOpts = { cwd: tmpdir(), env: baseEnv };
  const cargoProbe = spawnSync("cargo", ["--version"], {
    ...probeOpts,
    stdio: "ignore",
  });
  if (cargoProbe.status !== 0) {
    return null;
  }

  const env = { ...baseEnv };
  if (!env.RUSTUP_TOOLCHAIN) {
    const rustupProbe = spawnSync("rustup", ["toolchain", "list"], {
      ...probeOpts,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "ignore"],
    });
    if (
      rustupProbe.status === 0 &&
      /^stable(?:-|\s|$)/m.test(rustupProbe.stdout)
    ) {
      env.RUSTUP_TOOLCHAIN = "stable";
    }
  }
  return env;
}

/**
 * Load parsed `cargo metadata --no-deps --format-version 1` output.
 */
export function loadCargoMetadata(
  manifestPath = "src-tauri/Cargo.toml",
  options = {},
) {
  const { cwd = process.cwd(), env = process.env } = options;
  const stdout = execFileSync(
    "cargo",
    [
      "metadata",
      "--no-deps",
      "--format-version",
      "1",
      "--manifest-path",
      manifestPath,
    ],
    {
      cwd,
      env,
      encoding: "utf8",
      maxBuffer: 64 * 1024 * 1024,
      stdio: ["ignore", "pipe", "pipe"],
    },
  );
  return JSON.parse(stdout);
}

/**
 * Format an affected-crates result for GitHub Actions `GITHUB_OUTPUT`.
 */
export function formatGithubOutput(result) {
  const lines = [
    `mode=${sanitizeGithubOutputValue(result.mode)}`,
    `packages=${JSON.stringify(result.packages)}`,
    `cargo_args=${sanitizeGithubOutputValue(result.cargo_args)}`,
    `touches_tauri_shell=${Boolean(result.touches_tauri_shell)}`,
    `reason=${sanitizeGithubOutputValue(result.reason)}`,
  ];
  return `${lines.join("\n")}\n`;
}

function parseCliArgs(argv) {
  const parsed = {
    manifestPath: "src-tauri/Cargo.toml",
    repoRoot: process.cwd(),
    filesJson: null,
    filesFile: null,
    forceAll: false,
    githubOutput: null,
    help: false,
  };

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--help" || arg === "-h") {
      parsed.help = true;
      continue;
    }
    if (arg === "--force-all") {
      parsed.forceAll = true;
      continue;
    }
    if (arg.startsWith("--force-all=")) {
      const value = arg.slice("--force-all=".length).toLowerCase();
      if (value === "true" || value === "1") {
        parsed.forceAll = true;
      } else if (value === "false" || value === "0") {
        parsed.forceAll = false;
      } else {
        throw new Error(`Invalid boolean value for --force-all: ${value}`);
      }
      continue;
    }

    const splitIndex = arg.indexOf("=");
    const flag = splitIndex === -1 ? arg : arg.slice(0, splitIndex);
    const takeValue = () => {
      if (splitIndex !== -1) {
        return arg.slice(splitIndex + 1);
      }
      if (i + 1 >= argv.length) {
        throw new Error(`Missing value for ${flag}`);
      }
      i += 1;
      return argv[i];
    };

    switch (flag) {
      case "--manifest-path":
        parsed.manifestPath = takeValue();
        break;
      case "--repo-root":
        parsed.repoRoot = takeValue();
        break;
      case "--files-json":
        parsed.filesJson = takeValue();
        break;
      case "--files-file":
        parsed.filesFile = takeValue();
        break;
      case "--github-output":
        parsed.githubOutput = takeValue();
        break;
      default:
        throw new Error(`Unknown argument: ${arg}`);
    }
  }

  if (parsed.filesJson !== null && parsed.filesFile !== null) {
    throw new Error("--files-json and --files-file are mutually exclusive");
  }

  return parsed;
}

function readChangedFilesFromCli(args, stdinText) {
  if (args.filesJson !== null) {
    const parsed = JSON.parse(args.filesJson);
    if (
      !Array.isArray(parsed) ||
      parsed.some((entry) => typeof entry !== "string")
    ) {
      throw new Error("--files-json must be a JSON array of strings");
    }
    return parsed;
  }

  if (args.filesFile !== null) {
    return readFileSync(args.filesFile, "utf8").split(/\r?\n/);
  }

  if (args.forceAll) {
    return [];
  }

  if (typeof stdinText === "string") {
    return stdinText.split(/\r?\n/);
  }

  if (process.stdin.isTTY) {
    return [];
  }

  return readFileSync(0, "utf8").split(/\r?\n/);
}

/**
 * CLI entrypoint. Parses arguments, computes affected crates, writes optional
 * GitHub Actions outputs, and prints a JSON summary to stdout.
 */
export function main(argv = process.argv.slice(2), options = {}) {
  const args = parseCliArgs(argv);
  if (args.help) {
    const usage = [
      "Usage: node .github/scripts/affected-crates.mjs [options]",
      "",
      "Options:",
      "  --manifest-path <path>  Cargo manifest path (default: src-tauri/Cargo.toml)",
      "  --repo-root <path>      Repository root directory (default: cwd)",
      "  --files-json <json>     JSON array of repo-relative changed file paths",
      "  --files-file <path>     Newline-delimited file list",
      "  --force-all[=bool]      Force full workspace selection",
      "  --github-output <path>  Append key=value outputs for GitHub Actions",
      "  -h, --help              Show this help message",
    ].join("\n");
    const writeOut =
      options.stdout ?? ((text) => process.stdout.write(`${text}\n`));
    writeOut(usage);
    return null;
  }

  const resolvedRepoRoot = tryRealpath(args.repoRoot);
  const resolvedManifestPath = path.isAbsolute(args.manifestPath)
    ? args.manifestPath
    : path.resolve(resolvedRepoRoot, args.manifestPath);

  const metadata =
    options.metadata ??
    loadCargoMetadata(resolvedManifestPath, { cwd: resolvedRepoRoot });
  const changedFiles = readChangedFilesFromCli(args, options.stdinText);
  const result = computeAffectedCrates({
    metadata,
    repoRoot: resolvedRepoRoot,
    changedFiles,
    forceAll: args.forceAll,
  });

  if (args.githubOutput) {
    appendFileSync(args.githubOutput, formatGithubOutput(result), "utf8");
  }

  const writeOut =
    options.stdout ?? ((text) => process.stdout.write(`${text}\n`));
  writeOut(JSON.stringify(result, null, 2));
  return result;
}

function isExecutedDirectly() {
  if (!process.argv[1]) {
    return false;
  }
  return (
    tryRealpath(process.argv[1]) === tryRealpath(fileURLToPath(import.meta.url))
  );
}

if (isExecutedDirectly()) {
  try {
    main();
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    process.stderr.write(`affected-crates error: ${message}\n`);
    process.exit(1);
  }
}
