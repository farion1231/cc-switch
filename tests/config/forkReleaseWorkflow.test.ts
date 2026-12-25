import { execFileSync } from "node:child_process";
import {
  mkdtempSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { describe, expect, it } from "vitest";
import { parse } from "yaml";

const workflow = parse(readFileSync(".github/workflows/release.yml", "utf8"));
const build = workflow.jobs["fork-build"];
const publish = workflow.jobs["fork-publish"];
const step = (name: string) =>
  build.steps.find((entry: { name: string }) => entry.name === name);

describe("fork release workflow", () => {
  it("builds v tags on every supported platform without release credentials", () => {
    expect(workflow.on.push.tags).toContain("v*");
    expect(build.if).toBe("github.repository != 'farion1231/cc-switch'");
    expect(workflow.jobs.release.if).toBe(
      "github.repository == 'farion1231/cc-switch'",
    );
    expect(workflow.jobs["macos-binary"].if).toBe(
      "github.repository == 'farion1231/cc-switch'",
    );
    expect(build.needs).toBe("whats-new-check");
    expect(build.strategy.matrix.include).toHaveLength(6);
    expect(publish.needs).toBe("fork-build");
    expect(publish.if).toContain("github.event_name == 'push'");
    expect(JSON.stringify(build)).not.toContain("secrets.");
    expect(JSON.stringify(publish)).not.toMatch(/secrets\.(?!GITHUB_TOKEN)/);
    expect(step("Build fork packages").run).toContain(
      "--bundles ${{ matrix.bundles }}",
    );
  });

  it.each(["win32", "darwin"])(
    "configures %s packages while preserving the app version and updater verification key",
    (platform) => {
      const root = mkdtempSync(path.join(tmpdir(), "cc-switch-fork-config-"));
      try {
        mkdirSync(path.join(root, "src-tauri"));
        const configPath = path.join(root, "src-tauri/tauri.conf.json");
        writeFileSync(
          configPath,
          JSON.stringify({
            version: "4.0.61+fork.1",
            bundle: { createUpdaterArtifacts: true, macOS: {} },
            plugins: { updater: { pubkey: "existing-key" } },
          }),
        );
        const script = step("Configure fork packages").run.match(
          /<<'NODE'\n([\s\S]*?)\nNODE/,
        )[1];
        execFileSync(
          process.execPath,
          [
            "--input-type=commonjs",
            "-e",
            `Object.defineProperty(process, 'platform', { value: '${platform}' });\n${script}`,
          ],
          { cwd: root, windowsHide: true },
        );
        const config = JSON.parse(readFileSync(configPath, "utf8"));
        expect(config.version).toBe("4.0.61+fork.1");
        expect(config.bundle.createUpdaterArtifacts).toBe(false);
        expect(config.plugins.updater.pubkey).toBe("existing-key");
        expect(config.bundle.macOS.signingIdentity).toBe(
          platform === "darwin" ? "-" : undefined,
        );
      } finally {
        rmSync(root, { recursive: true, force: true });
      }
    },
  );

  it.each([
    ["Windows", "x86_64", [".msi"]],
    ["Linux", "arm64", [".deb", ".rpm", ".AppImage"]],
    ["macOS", "arm64", [".dmg"]],
  ] as const)(
    "prepares %s packages with the public tag and architecture",
    (platform, arch, extensions) => {
      const root = mkdtempSync(path.join(tmpdir(), "cc-switch-fork-assets-"));
      try {
        const target = "fixture-target";
        const releaseRoot = path.join(
          root,
          "src-tauri/target",
          target,
          "release",
        );
        const bundle = path.join(releaseRoot, "bundle");
        mkdirSync(bundle, { recursive: true });
        for (const extension of extensions)
          writeFileSync(path.join(bundle, `original${extension}`), "package");
        writeFileSync(path.join(bundle, "ignored.sig"), "signature");
        writeFileSync(
          path.join(releaseRoot, "cc-switch.exe"),
          "portable-fixture",
        );
        const options = {
          cwd: root,
          windowsHide: true,
          env: {
            ...process.env,
            FORK_TARGET: target,
            FORK_PLATFORM: platform,
            FORK_ARCH: arch,
            GITHUB_REF_NAME: "v4.0.61.1",
            RUNNER_TEMP: root,
          },
        };
        const script = step("Prepare fork assets").run.match(
          /<<'NODE'\n([\s\S]*?)\nNODE/,
        )[1];
        execFileSync(
          process.execPath,
          ["--input-type=commonjs", "-e", script],
          options,
        );
        const expected = extensions.map(
          (extension) => `CC-Switch-v4.0.61.1-${platform}-${arch}${extension}`,
        );
        if (platform === "Windows" && process.platform === "win32") {
          execFileSync(
            "pwsh",
            [
              "-NoProfile",
              "-NonInteractive",
              "-Command",
              step("Prepare fork portable archive").run,
            ],
            options,
          );
          expected.push("CC-Switch-v4.0.61.1-Windows-Portable.zip");
        }
        expect(readdirSync(path.join(root, "release-assets")).sort()).toEqual(
          expected.sort(),
        );
      } finally {
        rmSync(root, { recursive: true, force: true });
      }
    },
  );
});
