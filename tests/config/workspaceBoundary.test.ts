import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { parse as parseToml } from "smol-toml";
import { beforeAll, describe, expect, it } from "vitest";
import {
  resolveCargoEnv as rawResolveCargoEnv,
  // @ts-expect-error -- pure Node ESM CI script has no sibling .d.ts
} from "../../.github/scripts/affected-crates.mjs";

const resolveCargoEnv = rawResolveCargoEnv as (
  baseEnv?: NodeJS.ProcessEnv,
) => NodeJS.ProcessEnv | null;

const REPO_ROOT = path.resolve(__dirname, "../..");
const WORKSPACE_MANIFEST = path.join(REPO_ROOT, "src-tauri/Cargo.toml");
const CRATES_DIR = path.join(REPO_ROOT, "src-tauri/crates");

const FORBIDDEN_MEMBER_DEPS = new Set([
  "tauri",
  "tauri-build",
  "tao",
  "wry",
  "muda",
  "objc2",
  "objc2-foundation",
  "objc2-app-kit",
  "block2",
  "webkit2gtk",
  "gtk",
  "webview2-com",
  "auto-launch",
]);

const FORBIDDEN_CORE_DEPS = new Set([
  "axum",
  "http",
  "http-body-util",
  "hyper",
  "hyper-util",
  "hyper-rustls",
  "reqwest",
]);

const FORBIDDEN_SQLITE_CRATES = new Set(["rusqlite", "libsqlite3-sys"]);

const PROXY_CODEC_FORBIDDEN_MACOS_PATTERNS: Array<{
  label: string;
  regex: RegExp;
}> = [
  { label: 'target_os = "macos"', regex: /target_os\s*=\s*"macos"/ },
  { label: "objc2", regex: /\bobjc2\b/ },
];

interface DependencyEntry {
  section: string;
  key: string;
  packageName: string;
  spec: unknown;
  features: string[];
}

interface RustSourceFile {
  path: string;
  content: string;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function isForbiddenMemberDep(name: string): boolean {
  return FORBIDDEN_MEMBER_DEPS.has(name) || name.startsWith("tauri-plugin-");
}

function readWorkspaceDependencies(
  manifestTomlSource: string,
): Record<string, unknown> {
  const parsed = parseToml(manifestTomlSource) as Record<string, unknown>;
  if (!isRecord(parsed.workspace) || !isRecord(parsed.workspace.dependencies)) {
    return {};
  }
  return parsed.workspace.dependencies;
}

function stringList(value: unknown): string[] {
  return Array.isArray(value)
    ? value.filter((item): item is string => typeof item === "string")
    : [];
}

function collectDependencies(
  parsed: Record<string, unknown>,
  workspaceDeps: Record<string, unknown> = {},
): DependencyEntry[] {
  const entries: DependencyEntry[] = [];
  const tableNames = ["dependencies", "dev-dependencies", "build-dependencies"];

  const pushTable = (section: string, table: unknown) => {
    if (!isRecord(table)) {
      return;
    }
    for (const [key, spec] of Object.entries(table)) {
      const inheritedSpec =
        isRecord(spec) && spec.workspace === true
          ? workspaceDeps[key]
          : undefined;
      const packageName =
        isRecord(spec) && typeof spec.package === "string"
          ? spec.package
          : isRecord(inheritedSpec) && typeof inheritedSpec.package === "string"
            ? inheritedSpec.package
            : key;
      const features = [
        ...(isRecord(inheritedSpec) ? stringList(inheritedSpec.features) : []),
        ...(isRecord(spec) ? stringList(spec.features) : []),
      ];
      entries.push({ section, key, packageName, spec, features });
    }
  };

  for (const tableName of tableNames) {
    pushTable(tableName, parsed[tableName]);
  }

  if (isRecord(parsed.target)) {
    for (const [cfg, targetTable] of Object.entries(parsed.target)) {
      if (!isRecord(targetTable)) {
        continue;
      }
      for (const tableName of tableNames) {
        pushTable(`target.${cfg}.${tableName}`, targetTable[tableName]);
      }
    }
  }

  return entries;
}

function defaultFeatureEnablesDep(features: unknown, depKey: string): boolean {
  if (!isRecord(features)) {
    return false;
  }
  const defaultList = features.default;
  if (!Array.isArray(defaultList)) {
    return false;
  }

  const visited = new Set<string>(["default"]);
  const queue = defaultList.filter(
    (item): item is string => typeof item === "string",
  );

  while (queue.length > 0) {
    const item = queue.shift()!;
    if (
      item === depKey ||
      item === `dep:${depKey}` ||
      item.startsWith(`${depKey}/`)
    ) {
      return true;
    }
    if (!visited.has(item)) {
      visited.add(item);
      const nested = features[item];
      if (Array.isArray(nested)) {
        for (const next of nested) {
          if (typeof next === "string") {
            queue.push(next);
          }
        }
      }
    }
  }

  return false;
}

function validateMemberCrate(
  dirName: string,
  tomlSource: string,
  rustSources: RustSourceFile[] = [],
  workspaceDeps: Record<string, unknown> = {},
): string[] {
  const parsed = parseToml(tomlSource) as Record<string, unknown>;
  const pkg = isRecord(parsed.package) ? parsed.package : {};
  const crateName = typeof pkg.name === "string" ? pkg.name : dirName;
  const violations: string[] = [];

  if ("profile" in parsed && parsed.profile !== undefined) {
    violations.push(
      `${crateName}: [profile] sections must live in the workspace root src-tauri/Cargo.toml`,
    );
  }

  const deps = collectDependencies(parsed, workspaceDeps);
  for (const dep of deps) {
    const namesToCheck =
      dep.packageName === dep.key ? [dep.key] : [dep.key, dep.packageName];

    for (const name of namesToCheck) {
      if (isForbiddenMemberDep(name)) {
        violations.push(
          `${crateName}: forbidden GUI/platform-shell dependency "${name}" in [${dep.section}]`,
        );
        break;
      }
    }

    if (crateName === "cc-switch-core") {
      if (
        FORBIDDEN_CORE_DEPS.has(dep.packageName) ||
        FORBIDDEN_CORE_DEPS.has(dep.key)
      ) {
        violations.push(
          `${crateName}: forbidden HTTP/server dependency "${dep.packageName}" in [${dep.section}]`,
        );
      }

      if (
        FORBIDDEN_SQLITE_CRATES.has(dep.packageName) ||
        FORBIDDEN_SQLITE_CRATES.has(dep.key)
      ) {
        const isOptional = isRecord(dep.spec) && dep.spec.optional === true;
        if (!isOptional) {
          violations.push(
            `${crateName}: ${dep.packageName} in [${dep.section}] must be declared with optional = true`,
          );
        } else if (defaultFeatureEnablesDep(parsed.features, dep.key)) {
          violations.push(
            `${crateName}: optional ${dep.packageName} ("${dep.key}") must not be enabled by [features].default`,
          );
        }
      }
    }

    if (crateName === "cc-switch-proxy-codec") {
      if (
        FORBIDDEN_SQLITE_CRATES.has(dep.packageName) ||
        FORBIDDEN_SQLITE_CRATES.has(dep.key)
      ) {
        violations.push(
          `${crateName}: forbidden dependency "${dep.packageName}" in [${dep.section}]`,
        );
      }

      if (
        dep.packageName === "cc-switch-core" &&
        dep.features.some(
          (feature) => feature === "rusqlite" || feature === "dep:rusqlite",
        )
      ) {
        violations.push(
          `${crateName}: dependency "cc-switch-core" in [${dep.section}] must not enable feature "rusqlite"`,
        );
      }
    }
  }

  if (crateName === "cc-switch-proxy-codec") {
    for (const file of rustSources) {
      for (const { label, regex } of PROXY_CODEC_FORBIDDEN_MACOS_PATTERNS) {
        if (regex.test(file.content)) {
          violations.push(
            `${crateName}: ${file.path} must not contain platform-specific "${label}"`,
          );
        }
      }
    }
  }

  return violations;
}

function validateResolvedDependencies(
  crateName: string,
  resolvedPackages: Iterable<string>,
): string[] {
  const violations: string[] = [];
  const seen = new Set<string>();

  for (const pkgName of resolvedPackages) {
    if (!pkgName || pkgName === crateName || seen.has(pkgName)) {
      continue;
    }
    seen.add(pkgName);

    if (isForbiddenMemberDep(pkgName)) {
      violations.push(
        `${crateName}: transitive GUI/platform-shell dependency "${pkgName}"`,
      );
    }
    if (crateName === "cc-switch-core") {
      if (FORBIDDEN_CORE_DEPS.has(pkgName)) {
        violations.push(
          `${crateName}: transitive HTTP/server dependency "${pkgName}"`,
        );
      }
      if (FORBIDDEN_SQLITE_CRATES.has(pkgName)) {
        violations.push(
          `${crateName}: transitive SQLite dependency "${pkgName}" with default features`,
        );
      }
    }
    if (crateName === "cc-switch-proxy-codec") {
      if (FORBIDDEN_SQLITE_CRATES.has(pkgName)) {
        violations.push(
          `${crateName}: transitive SQLite dependency "${pkgName}"`,
        );
      }
    }
  }

  return violations;
}

function loadResolvedPackageNames(
  crateName: string,
  env: NodeJS.ProcessEnv,
): string[] {
  const stdout = execFileSync(
    "cargo",
    [
      "tree",
      "--manifest-path",
      "src-tauri/Cargo.toml",
      "-p",
      crateName,
      "--edges",
      "normal,build,dev",
      "--prefix",
      "none",
      "--format",
      "{p}",
    ],
    {
      cwd: REPO_ROOT,
      env,
      encoding: "utf8",
      maxBuffer: 32 * 1024 * 1024,
      stdio: ["ignore", "pipe", "pipe"],
    },
  );
  return stdout
    .split(/\r?\n/)
    .map((line) => line.trim().split(/\s+/)[0] ?? "")
    .filter(Boolean);
}

function collectRustFiles(
  dirPath: string,
  relativePrefix = "",
): RustSourceFile[] {
  if (!existsSync(dirPath)) {
    return [];
  }
  const results: RustSourceFile[] = [];
  for (const entry of readdirSync(dirPath, { withFileTypes: true })) {
    if (entry.name === "target") {
      continue;
    }
    const fullPath = path.join(dirPath, entry.name);
    const relPath = relativePrefix
      ? `${relativePrefix}/${entry.name}`
      : entry.name;
    if (entry.isDirectory()) {
      results.push(...collectRustFiles(fullPath, relPath));
    } else if (entry.isFile() && entry.name.endsWith(".rs")) {
      results.push({
        path: relPath,
        content: readFileSync(fullPath, "utf8"),
      });
    }
  }
  return results;
}

function discoverWorkspaceMemberCrates(): Array<{
  dirName: string;
  manifestPath: string;
  crateDir: string;
}> {
  if (!existsSync(CRATES_DIR)) {
    return [];
  }
  return readdirSync(CRATES_DIR, { withFileTypes: true })
    .filter((entry) => entry.isDirectory())
    .sort((a, b) => a.name.localeCompare(b.name))
    .map((entry) => {
      const crateDir = path.join(CRATES_DIR, entry.name);
      return {
        dirName: entry.name,
        crateDir,
        manifestPath: path.join(crateDir, "Cargo.toml"),
      };
    })
    .filter((entry) => existsSync(entry.manifestPath));
}

describe("workspace crate architecture boundaries", () => {
  it("enforces layering rules on every real crate under src-tauri/crates/*", () => {
    const crates = discoverWorkspaceMemberCrates();
    const workspaceDeps = existsSync(WORKSPACE_MANIFEST)
      ? readWorkspaceDependencies(readFileSync(WORKSPACE_MANIFEST, "utf8"))
      : {};
    const allViolations: string[] = [];

    for (const crate of crates) {
      const tomlSource = readFileSync(crate.manifestPath, "utf8");
      const rustSources =
        crate.dirName === "cc-switch-proxy-codec"
          ? collectRustFiles(crate.crateDir)
          : [];
      allViolations.push(
        ...validateMemberCrate(
          crate.dirName,
          tomlSource,
          rustSources,
          workspaceDeps,
        ),
      );
    }

    expect(allViolations).toEqual([]);
  });

  const liveCargoEnv = resolveCargoEnv();

  describe.skipIf(!liveCargoEnv)(
    "resolved Cargo dependency graph guard",
    () => {
      const resolvedByCrate = new Map<string, string[]>();

      beforeAll(() => {
        for (const crate of discoverWorkspaceMemberCrates()) {
          const parsed = parseToml(
            readFileSync(crate.manifestPath, "utf8"),
          ) as Record<string, unknown>;
          const pkg = isRecord(parsed.package) ? parsed.package : {};
          const crateName =
            typeof pkg.name === "string" ? pkg.name : crate.dirName;
          resolvedByCrate.set(
            crateName,
            loadResolvedPackageNames(crateName, liveCargoEnv ?? process.env),
          );
        }
      });

      it("enforces zero transitive GUI/SQLite/HTTP violations on every real member crate", () => {
        const allViolations: string[] = [];
        for (const [crateName, packages] of resolvedByCrate.entries()) {
          allViolations.push(
            ...validateResolvedDependencies(crateName, packages),
          );
        }
        expect(allViolations).toEqual([]);
      });
    },
  );

  describe("boundary validator unit checks", () => {
    it("allows a clean portable workspace member crate", () => {
      const manifest = `
[package]
name = "cc-switch-core"
version = "0.1.0"
edition = "2021"

[features]
default = []
sqlite = ["dep:rusqlite"]

[dependencies]
serde = { version = "1.0", features = ["derive"] }
thiserror = "2.0"
rusqlite = { version = "0.31", optional = true }
`;
      expect(validateMemberCrate("cc-switch-core", manifest)).toEqual([]);
    });

    it.each([
      ["dependencies", 'tauri = "2"'],
      ["build-dependencies", 'tauri-build = "2"'],
      ["dependencies", 'tauri-plugin-opener = "2"'],
      ["dependencies", 'tao = "0.30"'],
      ["dependencies", 'wry = "0.47"'],
      ["dependencies", 'muda = "0.15"'],
      ["dependencies", 'auto-launch = "0.5"'],
      ["dev-dependencies", 'tauri = { version = "2", features = ["test"] }'],
      [
        "target.'cfg(target_os = \"macos\")'.dependencies",
        'objc2 = "0.6"\nobjc2-foundation = "0.3"\nobjc2-app-kit = "0.3"\nblock2 = "0.6"',
      ],
      [
        "target.'cfg(target_os = \"linux\")'.dependencies",
        'webkit2gtk = "2"\ngtk = "0.18"',
      ],
      [
        "target.'cfg(target_os = \"windows\")'.dependencies",
        'webview2-com = "0.38"',
      ],
      ["dependencies", 'shell = { package = "tauri", version = "2" }'],
    ])(
      "rejects forbidden GUI/platform-shell dependencies in [%s]",
      (section, depLines) => {
        const manifest = `
[package]
name = "cc-switch-example"
version = "0.1.0"

[${section}]
${depLines}
`;
        const violations = validateMemberCrate("cc-switch-example", manifest);
        expect(violations.length).toBeGreaterThan(0);
        expect(violations[0]).toContain("forbidden GUI/platform-shell");
      },
    );

    it("rejects [profile] sections inside member Cargo.toml manifests", () => {
      const manifest = `
[package]
name = "cc-switch-example"
version = "0.1.0"

[profile.release]
lto = "thin"
`;
      const violations = validateMemberCrate("cc-switch-example", manifest);
      expect(violations).toEqual([
        "cc-switch-example: [profile] sections must live in the workspace root src-tauri/Cargo.toml",
      ]);
    });

    it.each([
      "axum",
      "http",
      "http-body-util",
      "hyper",
      "hyper-util",
      "hyper-rustls",
      "reqwest",
    ])("rejects HTTP/server dependency %s in cc-switch-core", (depName) => {
      const manifest = `
[package]
name = "cc-switch-core"
version = "0.1.0"

[dependencies]
${depName} = "1"
`;
      const violations = validateMemberCrate("cc-switch-core", manifest);
      expect(violations).toEqual([
        `cc-switch-core: forbidden HTTP/server dependency "${depName}" in [dependencies]`,
      ]);
    });

    it("rejects non-optional rusqlite and default-enabled rusqlite in cc-switch-core", () => {
      const requiredRusqlite = `
[package]
name = "cc-switch-core"
version = "0.1.0"

[dependencies]
rusqlite = "0.31"
`;
      expect(validateMemberCrate("cc-switch-core", requiredRusqlite)).toEqual([
        "cc-switch-core: rusqlite in [dependencies] must be declared with optional = true",
      ]);

      const directDefault = `
[package]
name = "cc-switch-core"
version = "0.1.0"

[features]
default = ["rusqlite"]

[dependencies]
rusqlite = { version = "0.31", optional = true }
`;
      expect(validateMemberCrate("cc-switch-core", directDefault)).toEqual([
        'cc-switch-core: optional rusqlite ("rusqlite") must not be enabled by [features].default',
      ]);

      const transitiveDefault = `
[package]
name = "cc-switch-core"
version = "0.1.0"

[features]
default = ["sqlite"]
sqlite = ["dep:rusqlite"]

[dependencies]
rusqlite = { version = "0.31", optional = true }
`;
      expect(validateMemberCrate("cc-switch-core", transitiveDefault)).toEqual([
        'cc-switch-core: optional rusqlite ("rusqlite") must not be enabled by [features].default',
      ]);
    });

    it("rejects rusqlite and macOS/objc2 code in cc-switch-proxy-codec", () => {
      const manifestWithSqlite = `
[package]
name = "cc-switch-proxy-codec"
version = "0.1.0"

[dependencies]
rusqlite = { version = "0.31", optional = true }
`;
      expect(
        validateMemberCrate("cc-switch-proxy-codec", manifestWithSqlite),
      ).toEqual([
        'cc-switch-proxy-codec: forbidden dependency "rusqlite" in [dependencies]',
      ]);

      const cleanManifest = `
[package]
name = "cc-switch-proxy-codec"
version = "0.1.0"

[dependencies]
serde_json = "1.0"
`;
      const badSources: RustSourceFile[] = [
        {
          path: "src/sse.rs",
          content: '#[cfg(target_os = "macos")]\nfn mac_only() {}',
        },
        {
          path: "src/codec.rs",
          content: "use objc2::rc::Retained;\n",
        },
      ];
      expect(
        validateMemberCrate("cc-switch-proxy-codec", cleanManifest, badSources),
      ).toEqual([
        'cc-switch-proxy-codec: src/sse.rs must not contain platform-specific "target_os = "macos""',
        'cc-switch-proxy-codec: src/codec.rs must not contain platform-specific "objc2"',
      ]);
    });

    it("resolves workspace-inherited package aliases and features", () => {
      const workspaceDeps = readWorkspaceDependencies(`
[workspace.dependencies]
shell = { package = "tauri", version = "2" }
cc-switch-core = { path = "crates/cc-switch-core" }
`);

      const aliasedMember = `
[package]
name = "cc-switch-example"
version = "0.1.0"

[dependencies]
shell = { workspace = true }
`;
      expect(
        validateMemberCrate(
          "cc-switch-example",
          aliasedMember,
          [],
          workspaceDeps,
        ),
      ).toEqual([
        'cc-switch-example: forbidden GUI/platform-shell dependency "tauri" in [dependencies]',
      ]);

      const codecEnablingSqliteViaCore = `
[package]
name = "cc-switch-proxy-codec"
version = "0.1.0"

[dependencies]
cc-switch-core = { workspace = true, features = ["rusqlite"] }
`;
      expect(
        validateMemberCrate(
          "cc-switch-proxy-codec",
          codecEnablingSqliteViaCore,
          [],
          workspaceDeps,
        ),
      ).toEqual([
        'cc-switch-proxy-codec: dependency "cc-switch-core" in [dependencies] must not enable feature "rusqlite"',
      ]);
    });

    it("rejects transitive GUI, HTTP, and SQLite crates in resolved dependency graphs", () => {
      expect(
        validateResolvedDependencies("cc-switch-core", [
          "cc-switch-core",
          "serde",
          "http",
          "libsqlite3-sys",
          "wry",
        ]),
      ).toEqual([
        'cc-switch-core: transitive HTTP/server dependency "http"',
        'cc-switch-core: transitive SQLite dependency "libsqlite3-sys" with default features',
        'cc-switch-core: transitive GUI/platform-shell dependency "wry"',
      ]);

      expect(
        validateResolvedDependencies("cc-switch-proxy-codec", [
          "cc-switch-proxy-codec",
          "cc-switch-core",
          "rusqlite",
          "tao",
        ]),
      ).toEqual([
        'cc-switch-proxy-codec: transitive SQLite dependency "rusqlite"',
        'cc-switch-proxy-codec: transitive GUI/platform-shell dependency "tao"',
      ]);
    });
  });
});
