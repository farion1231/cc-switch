import { execFileSync, spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { beforeAll, describe, expect, it } from "vitest";

interface PlatformEntry {
  signature: string;
  url: string;
}

interface UpdaterManifest {
  version: string;
  pub_date?: string;
  platforms: Record<string, PlatformEntry>;
}

const scriptPath = path.resolve(
  __dirname,
  "../../scripts/rewrite-updater-manifest.mjs",
);
let rewriteUpdaterManifest: (
  manifest: UpdaterManifest,
  tag: string,
  baseUrl: string,
) => UpdaterManifest;

beforeAll(async () => {
  const module = (await import(
    /* @vite-ignore */ pathToFileURL(scriptPath).href
  )) as { rewriteUpdaterManifest: typeof rewriteUpdaterManifest };
  rewriteUpdaterManifest = module.rewriteUpdaterManifest;
});

function sampleManifest(): UpdaterManifest {
  return {
    version: "4.0.59",
    pub_date: "2026-12-19T14:18:53Z",
    platforms: {
      "linux-x86_64": {
        signature: "linux-signature",
        url: "https://github.com/farion1231/cc-switch/releases/download/v4.0.59/CC-Switch-v4.0.59-Linux-x86_64.AppImage",
      },
      "windows-x86_64": {
        signature: "windows-signature",
        url: "https://github.com/farion1231/cc-switch/releases/download/v4.0.59/CC-Switch-v4.0.59-Windows.msi",
      },
    },
  };
}

function withTempDir(run: (dir: string) => void) {
  const dir = mkdtempSync(path.join(tmpdir(), "cc-switch-updater-manifest-"));
  try {
    run(dir);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

describe("rewrite-updater-manifest", () => {
  it("rewrites GitHub URLs to the mirror and preserves signatures and metadata", () => {
    const input = sampleManifest();
    const output = rewriteUpdaterManifest(
      input,
      "v4.0.59",
      "https://dl.example.test///",
    );

    expect(output.version).toBe("4.0.59");
    expect(output.pub_date).toBe("2026-12-19T14:18:53Z");
    expect(output.platforms["linux-x86_64"]).toEqual({
      signature: "linux-signature",
      url: "https://dl.example.test/v4.0.59/CC-Switch-v4.0.59-Linux-x86_64.AppImage",
    });
    expect(output.platforms["windows-x86_64"].url).toBe(
      "https://dl.example.test/v4.0.59/CC-Switch-v4.0.59-Windows.msi",
    );
    expect(output.platforms["windows-x86_64"].signature).toBe(
      "windows-signature",
    );
    expect(input.platforms["linux-x86_64"].url).toContain("github.com");
  });

  it.each([
    ["missing platforms", { version: "4.0.59" }, /No platforms found/],
    [
      "missing url",
      { version: "4.0.59", platforms: { p: { signature: "sig" } } },
      /missing url or signature/,
    ],
    [
      "missing signature",
      {
        version: "4.0.59",
        platforms: {
          p: {
            url: "https://github.com/farion1231/cc-switch/releases/download/v4.0.59/a",
          },
        },
      },
      /missing url or signature/,
    ],
    [
      "non-GitHub url",
      {
        version: "4.0.59",
        platforms: { p: { signature: "sig", url: "https://example.test/a" } },
      },
      /unexpected url/,
    ],
    [
      "wrong release tag",
      {
        version: "4.0.59",
        platforms: {
          p: {
            signature: "sig",
            url: "https://github.com/farion1231/cc-switch/releases/download/v4.0.58/a",
          },
        },
      },
      /unexpected url/,
    ],
  ] as const)("rejects %s", (_name, manifest, error) => {
    expect(() =>
      rewriteUpdaterManifest(
        manifest as unknown as UpdaterManifest,
        "v4.0.59",
        "https://dl.example.test",
      ),
    ).toThrow(error);
  });

  it("runs the CLI end to end with the existing arguments", () => {
    withTempDir((dir) => {
      const input = path.join(dir, "latest.json");
      const output = path.join(dir, "latest-r2.json");
      writeFileSync(input, JSON.stringify(sampleManifest()));
      const stdout = execFileSync(
        process.execPath,
        [scriptPath, input, "v4.0.59", "https://dl.example.test/", output],
        { encoding: "utf8" },
      );
      expect(stdout).toContain("Wrote");
      expect(stdout).toContain("https://dl.example.test/v4.0.59/");
      const parsed = JSON.parse(
        readFileSync(output, "utf8"),
      ) as UpdaterManifest;
      expect(parsed.platforms["linux-x86_64"].url).toBe(
        "https://dl.example.test/v4.0.59/CC-Switch-v4.0.59-Linux-x86_64.AppImage",
      );
      expect(parsed.platforms["windows-x86_64"].signature).toBe(
        "windows-signature",
      );
    });
  });

  it("exits non-zero with a clear error for an unexpected URL", () => {
    withTempDir((dir) => {
      const input = path.join(dir, "latest.json");
      const output = path.join(dir, "latest-r2.json");
      writeFileSync(
        input,
        JSON.stringify({
          version: "4.0.59",
          platforms: { p: { signature: "sig", url: "https://example.test/a" } },
        }),
      );
      const result = spawnSync(
        process.execPath,
        [scriptPath, input, "v4.0.59", "https://dl.example.test", output],
        { encoding: "utf8" },
      );
      expect(result.status).toBe(1);
      expect(result.stderr).toContain("unexpected url");
    });
  });
});
