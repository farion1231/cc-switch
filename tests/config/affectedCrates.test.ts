import { execFileSync } from "node:child_process";
import {
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { beforeAll, describe, expect, it } from "vitest";
import {
  computeAffectedCrates as rawComputeAffectedCrates,
  formatGithubOutput as rawFormatGithubOutput,
  loadCargoMetadata as rawLoadCargoMetadata,
  main as rawMain,
  resolveCargoEnv as rawResolveCargoEnv,
  // @ts-expect-error -- pure Node ESM CI script has no sibling .d.ts
} from "../../.github/scripts/affected-crates.mjs";

interface CargoMetadataDependency {
  name: string;
  source?: string | null;
  kind?: "dev" | "build" | null;
  path?: string | null;
  optional?: boolean;
  target?: string | null;
  rename?: string | null;
}

interface CargoMetadataPackage {
  id: string;
  name: string;
  manifest_path: string;
  dependencies?: CargoMetadataDependency[];
}

interface CargoMetadata {
  workspace_root?: string;
  workspace_members: string[];
  packages: CargoMetadataPackage[];
}

interface AffectedCratesInput {
  metadata: CargoMetadata;
  repoRoot?: string;
  changedFiles?: Iterable<string>;
  forceAll?: boolean;
}

interface AffectedCratesResult {
  mode: "none" | "packages" | "workspace";
  packages: string[];
  cargo_args: string;
  touches_tauri_shell: boolean;
  reason: string;
}

const computeAffectedCrates = rawComputeAffectedCrates as (
  input: AffectedCratesInput,
) => AffectedCratesResult;
const formatGithubOutput = rawFormatGithubOutput as (
  result: AffectedCratesResult,
) => string;
const loadCargoMetadata = rawLoadCargoMetadata as (
  manifestPath?: string,
  options?: { cwd?: string; env?: NodeJS.ProcessEnv },
) => CargoMetadata;
const resolveCargoEnv = rawResolveCargoEnv as (
  baseEnv?: NodeJS.ProcessEnv,
) => NodeJS.ProcessEnv | null;
const main = rawMain as (
  argv?: string[],
  options?: {
    metadata?: CargoMetadata;
    stdinText?: string;
    stdout?: (text: string) => void;
  },
) => AffectedCratesResult | null;

const REPO_ROOT = realpathSync(path.resolve(__dirname, "../.."));
const SCRIPT_PATH = path.join(REPO_ROOT, ".github/scripts/affected-crates.mjs");
const SYNTHETIC_ROOT = "/repo";

function makePkg(
  name: string,
  relDir: string,
  dependencies: CargoMetadataDependency[] = [],
) {
  return {
    id: `path+file://${SYNTHETIC_ROOT}/${relDir}#${name}@0.1.0`,
    name,
    manifest_path: `${SYNTHETIC_ROOT}/${relDir}/Cargo.toml`,
    dependencies,
  };
}

function makeWorkspaceMetadata(
  overrides: {
    extraDeps?: Record<string, CargoMetadataDependency[]>;
    extraPackages?: ReturnType<typeof makePkg>[];
  } = {},
): CargoMetadata {
  const extraDeps = overrides.extraDeps ?? {};
  const packages = [
    makePkg("cc-switch-core", "src-tauri/crates/cc-switch-core", [
      {
        name: "serde",
        source: "registry+https://github.com/rust-lang/crates.io-index",
      },
      ...(extraDeps["cc-switch-core"] ?? []),
    ]),
    makePkg("cc-switch-proxy-codec", "src-tauri/crates/cc-switch-proxy-codec", [
      {
        name: "cc-switch-core",
        source: null,
        path: `${SYNTHETIC_ROOT}/src-tauri/crates/cc-switch-core`,
      },
      ...(extraDeps["cc-switch-proxy-codec"] ?? []),
    ]),
    makePkg("cc-switch-proxy", "src-tauri/crates/cc-switch-proxy", [
      {
        name: "cc-switch-core",
        source: null,
        path: `${SYNTHETIC_ROOT}/src-tauri/crates/cc-switch-core`,
      },
      {
        name: "cc-switch-proxy-codec",
        source: null,
        path: `${SYNTHETIC_ROOT}/src-tauri/crates/cc-switch-proxy-codec`,
      },
      ...(extraDeps["cc-switch-proxy"] ?? []),
    ]),
    makePkg("cc-switch-sessions", "src-tauri/crates/cc-switch-sessions", [
      {
        name: "cc-switch-core",
        source: null,
        path: `${SYNTHETIC_ROOT}/src-tauri/crates/cc-switch-core`,
      },
      ...(extraDeps["cc-switch-sessions"] ?? []),
    ]),
    makePkg("cc-switch", "src-tauri", [
      {
        name: "cc-switch-core",
        source: null,
        path: `${SYNTHETIC_ROOT}/src-tauri/crates/cc-switch-core`,
      },
      {
        name: "cc-switch-proxy",
        source: null,
        path: `${SYNTHETIC_ROOT}/src-tauri/crates/cc-switch-proxy`,
      },
      ...(extraDeps["cc-switch"] ?? []),
    ]),
    ...(overrides.extraPackages ?? []),
  ];

  return {
    workspace_root: `${SYNTHETIC_ROOT}/src-tauri`,
    workspace_members: packages.map((pkg) => pkg.id),
    packages,
  };
}

const FIVE_CRATE_METADATA = makeWorkspaceMetadata();
const ALL_FIVE_PACKAGES = [
  "cc-switch",
  "cc-switch-core",
  "cc-switch-proxy",
  "cc-switch-proxy-codec",
  "cc-switch-sessions",
];

describe("computeAffectedCrates", () => {
  describe("longest-prefix ownership and transitive reverse-dep BFS", () => {
    it("matches a leaf sub-crate without falsely matching root cc-switch at src-tauri/", () => {
      const result = computeAffectedCrates({
        metadata: FIVE_CRATE_METADATA,
        repoRoot: SYNTHETIC_ROOT,
        changedFiles: ["src-tauri/crates/cc-switch-sessions/src/scanner.rs"],
      });

      expect(result).toMatchObject({
        mode: "packages",
        packages: ["cc-switch-sessions"],
        cargo_args: "-p cc-switch-sessions",
        touches_tauri_shell: false,
      });
    });

    it("computes transitive reverse dependents for cc-switch-proxy-codec while skipping unrelated crates", () => {
      const result = computeAffectedCrates({
        metadata: FIVE_CRATE_METADATA,
        repoRoot: SYNTHETIC_ROOT,
        changedFiles: ["src-tauri/crates/cc-switch-proxy-codec/src/sse.rs"],
      });

      expect(result).toMatchObject({
        mode: "packages",
        packages: ["cc-switch", "cc-switch-proxy", "cc-switch-proxy-codec"],
        cargo_args: "-p cc-switch -p cc-switch-proxy -p cc-switch-proxy-codec",
        touches_tauri_shell: true,
      });
    });

    it("upgrades to --workspace when editing foundation crate cc-switch-core affects all members", () => {
      const result = computeAffectedCrates({
        metadata: FIVE_CRATE_METADATA,
        repoRoot: SYNTHETIC_ROOT,
        changedFiles: ["src-tauri/crates/cc-switch-core/src/error.rs"],
      });

      expect(result).toMatchObject({
        mode: "workspace",
        packages: ALL_FIVE_PACKAGES,
        cargo_args: "--workspace",
        touches_tauri_shell: true,
      });
    });

    it.each([
      "src-tauri/src/tray.rs",
      "src-tauri/build.rs",
      "src-tauri/tauri.conf.json",
      "src-tauri/icons/icon.png",
    ])("selects only cc-switch when editing root shell file %s", (file) => {
      const result = computeAffectedCrates({
        metadata: FIVE_CRATE_METADATA,
        repoRoot: SYNTHETIC_ROOT,
        changedFiles: [file],
      });

      expect(result).toMatchObject({
        mode: "packages",
        packages: ["cc-switch"],
        cargo_args: "-p cc-switch",
        touches_tauri_shell: true,
      });
    });

    it("unions transitive closures across multiple changed branches", () => {
      const result = computeAffectedCrates({
        metadata: FIVE_CRATE_METADATA,
        repoRoot: SYNTHETIC_ROOT,
        changedFiles: [
          "src-tauri/crates/cc-switch-sessions/src/lib.rs",
          "src-tauri/crates/cc-switch-proxy/src/server.rs",
        ],
      });

      expect(result).toMatchObject({
        mode: "packages",
        packages: ["cc-switch", "cc-switch-proxy", "cc-switch-sessions"],
        cargo_args: "-p cc-switch -p cc-switch-proxy -p cc-switch-sessions",
        touches_tauri_shell: true,
      });
    });

    it("distinguishes sibling crates that share a directory name prefix", () => {
      const metadata = makeWorkspaceMetadata({
        extraPackages: [
          makePkg(
            "cc-switch-core-tools",
            "src-tauri/crates/cc-switch-core-tools",
            [],
          ),
        ],
      });

      const result = computeAffectedCrates({
        metadata,
        repoRoot: SYNTHETIC_ROOT,
        changedFiles: ["src-tauri/crates/cc-switch-core-tools/src/main.rs"],
      });

      expect(result).toMatchObject({
        mode: "packages",
        packages: ["cc-switch-core-tools"],
        cargo_args: "-p cc-switch-core-tools",
        touches_tauri_shell: false,
      });
    });

    it("propagates dev-dependencies and build-dependencies in reverse dependency traversal", () => {
      const metadataWithDev = makeWorkspaceMetadata({
        extraDeps: {
          "cc-switch-sessions": [
            {
              name: "cc-switch-proxy-codec",
              kind: "dev",
              source: null,
            },
          ],
        },
      });

      const devResult = computeAffectedCrates({
        metadata: metadataWithDev,
        repoRoot: SYNTHETIC_ROOT,
        changedFiles: ["src-tauri/crates/cc-switch-proxy-codec/src/sse.rs"],
      });
      expect(devResult.packages).toEqual([
        "cc-switch",
        "cc-switch-proxy",
        "cc-switch-proxy-codec",
        "cc-switch-sessions",
      ]);

      const metadataWithBuild = makeWorkspaceMetadata({
        extraDeps: {
          "cc-switch-sessions": [
            {
              name: "renamed-proxy",
              kind: "build",
              source: null,
              path: "../cc-switch-proxy",
            },
          ],
        },
      });

      const buildResult = computeAffectedCrates({
        metadata: metadataWithBuild,
        repoRoot: SYNTHETIC_ROOT,
        changedFiles: ["src-tauri/crates/cc-switch-proxy/src/lib.rs"],
      });
      expect(buildResult.packages).toEqual([
        "cc-switch",
        "cc-switch-proxy",
        "cc-switch-sessions",
      ]);
    });

    it("ignores external registry dependencies and handles Windows path separators", () => {
      const winMetadata: CargoMetadata = {
        workspace_root: "D:\\a\\cc-switch\\src-tauri",
        workspace_members: ["id-core", "id-sessions", "id-app"],
        packages: [
          {
            id: "id-core",
            name: "cc-switch-core",
            manifest_path:
              "D:\\a\\cc-switch\\src-tauri\\crates\\cc-switch-core\\Cargo.toml",
            dependencies: [],
          },
          {
            id: "id-sessions",
            name: "cc-switch-sessions",
            manifest_path:
              "D:\\a\\cc-switch\\src-tauri\\crates\\cc-switch-sessions\\Cargo.toml",
            dependencies: [
              {
                name: "cc-switch-core",
                source: "registry+https://github.com/rust-lang/crates.io-index",
              },
            ],
          },
          {
            id: "id-app",
            name: "cc-switch",
            manifest_path: "D:\\a\\cc-switch\\src-tauri\\Cargo.toml",
            dependencies: [
              {
                name: "cc-switch-core",
                source: null,
                path: "D:\\a\\cc-switch\\src-tauri\\crates\\cc-switch-core",
              },
            ],
          },
        ],
      };

      const result = computeAffectedCrates({
        metadata: winMetadata,
        repoRoot: "d:\\a\\cc-switch",
        changedFiles: [".\\src-tauri\\crates\\cc-switch-core\\src\\lib.rs"],
      });

      expect(result).toMatchObject({
        mode: "packages",
        packages: ["cc-switch", "cc-switch-core"],
        cargo_args: "-p cc-switch -p cc-switch-core",
        touches_tauri_shell: true,
      });
    });
  });

  describe("force-all triggers and non-backend files", () => {
    it.each([
      "src-tauri/Cargo.toml",
      "src-tauri/Cargo.lock",
      "src-tauri/.config/nextest.toml",
      ".cargo/config.toml",
      "src-tauri/.cargo/config.toml",
      "clippy.toml",
      ".clippy.toml",
      "src-tauri/clippy.toml",
      "src-tauri/.clippy.toml",
      "rustfmt.toml",
      ".rustfmt.toml",
      "src-tauri/rustfmt.toml",
      "src-tauri/.rustfmt.toml",
      "rust-toolchain.toml",
      ".github/workflows/ci.yml",
      ".github/scripts/affected-crates.mjs",
      "tests/config/appSpecs.json",
      "tests/fixtures/sessions/sample.jsonl",
      "src-tauri/tests/integration/profile_roundtrip.rs",
      "src-tauri/crates/old/src/lib.rs",
      "src-tauri/crates/removed-crate/Cargo.toml",
    ])("forces full workspace mode when %s changes", (file) => {
      const result = computeAffectedCrates({
        metadata: FIVE_CRATE_METADATA,
        repoRoot: SYNTHETIC_ROOT,
        changedFiles: ["src-tauri/src/tray.rs", file],
      });

      expect(result).toMatchObject({
        mode: "workspace",
        packages: ALL_FIVE_PACKAGES,
        cargo_args: "--workspace",
        touches_tauri_shell: true,
      });
    });

    it("always returns --workspace when forceAll is true", () => {
      const result = computeAffectedCrates({
        metadata: FIVE_CRATE_METADATA,
        repoRoot: SYNTHETIC_ROOT,
        changedFiles: ["src/App.tsx"],
        forceAll: true,
      });

      expect(result).toMatchObject({
        mode: "workspace",
        packages: ALL_FIVE_PACKAGES,
        cargo_args: "--workspace",
        touches_tauri_shell: true,
      });
    });

    it("returns mode=none for frontend-only, docs-only, or TS config test changes", () => {
      const result = computeAffectedCrates({
        metadata: FIVE_CRATE_METADATA,
        repoRoot: SYNTHETIC_ROOT,
        changedFiles: [
          "src/App.tsx",
          "README.md",
          "package.json",
          "tests/config/affectedCrates.test.ts",
        ],
      });

      expect(result).toEqual({
        mode: "none",
        packages: [],
        cargo_args: "",
        touches_tauri_shell: false,
        reason: "no backend files changed",
      });
    });
  });

  describe("CLI and GITHUB_OUTPUT helpers", () => {
    it("formats GitHub outputs cleanly and sanitizes newlines", () => {
      const output = formatGithubOutput({
        mode: "packages",
        packages: ["cc-switch", "cc-switch-proxy"],
        cargo_args: "-p cc-switch -p cc-switch-proxy",
        touches_tauri_shell: true,
        reason: "affected crates\nvia cc-switch-proxy",
      });

      expect(output).toBe(
        [
          "mode=packages",
          'packages=["cc-switch","cc-switch-proxy"]',
          "cargo_args=-p cc-switch -p cc-switch-proxy",
          "touches_tauri_shell=true",
          "reason=affected crates via cc-switch-proxy",
          "",
        ].join("\n"),
      );
    });

    it("supports --files-json, --files-file, stdin, --force-all, and --github-output", () => {
      const tempDir = mkdtempSync(path.join(tmpdir(), "cc-switch-affected-"));
      try {
        const filesListPath = path.join(tempDir, "changed.txt");
        const ghOutputPath = path.join(tempDir, "github-output");
        writeFileSync(
          filesListPath,
          "src-tauri/crates/cc-switch-proxy-codec/src/sse.rs\n\n",
          "utf8",
        );

        let captured = "";
        const result = main(
          [
            "--repo-root",
            SYNTHETIC_ROOT,
            "--files-file",
            filesListPath,
            "--github-output",
            ghOutputPath,
          ],
          {
            metadata: FIVE_CRATE_METADATA,
            stdout: (text) => {
              captured = text;
            },
          },
        );

        expect(result?.mode).toBe("packages");
        expect(JSON.parse(captured)).toEqual(result);

        const ghOutput = readFileSync(ghOutputPath, "utf8");
        expect(ghOutput).toContain("mode=packages\n");
        expect(ghOutput).toContain(
          'packages=["cc-switch","cc-switch-proxy","cc-switch-proxy-codec"]\n',
        );
        expect(ghOutput).toContain(
          "cargo_args=-p cc-switch -p cc-switch-proxy -p cc-switch-proxy-codec\n",
        );
        expect(ghOutput).toContain("touches_tauri_shell=true\n");

        const stdinResult = main(["--repo-root", SYNTHETIC_ROOT], {
          metadata: FIVE_CRATE_METADATA,
          stdinText: "src-tauri/crates/cc-switch-sessions/src/lib.rs\n",
          stdout: () => {},
        });
        expect(stdinResult).toMatchObject({
          mode: "packages",
          packages: ["cc-switch-sessions"],
          touches_tauri_shell: false,
        });

        const forceResult = main(
          ["--repo-root", SYNTHETIC_ROOT, "--force-all"],
          {
            metadata: FIVE_CRATE_METADATA,
            stdout: () => {},
          },
        );
        expect(forceResult?.mode).toBe("workspace");
        expect(forceResult?.cargo_args).toBe("--workspace");
      } finally {
        rmSync(tempDir, { recursive: true, force: true });
      }
    });
  });

  const liveCargoEnv = resolveCargoEnv();

  describe.skipIf(!liveCargoEnv)(
    "live repository cargo metadata integration",
    () => {
      let liveMetadata: CargoMetadata;

      beforeAll(() => {
        liveMetadata = loadCargoMetadata("src-tauri/Cargo.toml", {
          cwd: REPO_ROOT,
          env: liveCargoEnv ?? process.env,
        });
      });

      it("resolves changed files against the live src-tauri workspace", () => {
        const frontendOnly = computeAffectedCrates({
          metadata: liveMetadata,
          repoRoot: REPO_ROOT,
          changedFiles: ["src/App.tsx", "README.md"],
        });
        expect(frontendOnly).toMatchObject({
          mode: "none",
          packages: [],
          cargo_args: "",
          touches_tauri_shell: false,
        });

        const workspaceTrigger = computeAffectedCrates({
          metadata: liveMetadata,
          repoRoot: REPO_ROOT,
          changedFiles: ["src-tauri/Cargo.toml"],
        });
        expect(workspaceTrigger).toMatchObject({
          mode: "workspace",
          cargo_args: "--workspace",
          touches_tauri_shell: true,
        });
        expect(workspaceTrigger.packages).toContain("cc-switch");

        const trayEdit = computeAffectedCrates({
          metadata: liveMetadata,
          repoRoot: REPO_ROOT,
          changedFiles: ["src-tauri/src/tray.rs"],
        });
        expect(trayEdit.packages).toContain("cc-switch");
        expect(trayEdit.touches_tauri_shell).toBe(true);
        if (liveMetadata.workspace_members.length === 1) {
          expect(trayEdit.mode).toBe("workspace");
          expect(trayEdit.cargo_args).toBe("--workspace");
        } else {
          expect(trayEdit.mode).toBe("packages");
          expect(trayEdit.packages).toEqual(["cc-switch"]);
          expect(trayEdit.cargo_args).toBe("-p cc-switch");
        }
      });

      it("executes cleanly as a standalone Node CLI with stdin and --github-output", () => {
        const tempDir = mkdtempSync(
          path.join(tmpdir(), "cc-switch-affected-cli-"),
        );
        try {
          const ghOutputPath = path.join(tempDir, "outputs");
          const stdout = execFileSync(
            process.execPath,
            [
              SCRIPT_PATH,
              "--manifest-path",
              "src-tauri/Cargo.toml",
              "--github-output",
              ghOutputPath,
            ],
            {
              cwd: REPO_ROOT,
              env: liveCargoEnv ?? process.env,
              encoding: "utf8",
              input: "src-tauri/src/tray.rs\n",
            },
          );

          const parsed = JSON.parse(stdout);
          expect(parsed.packages).toContain("cc-switch");
          expect(parsed.touches_tauri_shell).toBe(true);

          const ghOutput = readFileSync(ghOutputPath, "utf8");
          expect(ghOutput).toContain(`mode=${parsed.mode}\n`);
          expect(ghOutput).toContain(
            `packages=${JSON.stringify(parsed.packages)}\n`,
          );
          expect(ghOutput).toContain(`cargo_args=${parsed.cargo_args}\n`);
          expect(ghOutput).toContain("touches_tauri_shell=true\n");
        } finally {
          rmSync(tempDir, { recursive: true, force: true });
        }
      });
    },
  );
});
