import { createHash } from "node:crypto";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { beforeAll, describe, expect, it } from "vitest";

interface DownloadManifestRule {
  suffix: string;
  platform: string;
  kind: string;
  arch: string;
}

interface DownloadManifestFile extends DownloadManifestRule {
  name: string;
  size: number;
  sha256: string;
  url: string;
}

interface DownloadManifest {
  version: string;
  tag: string;
  pubDate: string;
  files: DownloadManifestFile[];
}

const scriptPath = path.resolve(
  __dirname,
  "../../scripts/generate-download-manifest.mjs",
);
const fixedDate = new Date("2026-01-02T03:04:05Z");
let DOWNLOAD_MANIFEST_RULES: readonly DownloadManifestRule[];
let buildDownloadManifest: (input: {
  assetsDir: string;
  tag: string;
  baseUrl: string;
  pubDate?: Date;
}) => DownloadManifest;

beforeAll(async () => {
  const module = (await import(
    /* @vite-ignore */ pathToFileURL(scriptPath).href
  )) as {
    DOWNLOAD_MANIFEST_RULES: readonly DownloadManifestRule[];
    buildDownloadManifest: typeof buildDownloadManifest;
  };
  DOWNLOAD_MANIFEST_RULES = module.DOWNLOAD_MANIFEST_RULES;
  buildDownloadManifest = module.buildDownloadManifest;
});

function withAssets(files: Record<string, string>, run: (dir: string) => void) {
  const dir = mkdtempSync(path.join(tmpdir(), "cc-switch-download-manifest-"));
  try {
    for (const [name, content] of Object.entries(files)) {
      writeFileSync(path.join(dir, name), content);
    }
    run(dir);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

describe("generate-download-manifest", () => {
  it("classifies every supported release asset and hashes its contents", () => {
    const files: Record<string, string> = {};
    const expected = new Map<string, DownloadManifestRule>();
    for (const [index, rule] of DOWNLOAD_MANIFEST_RULES.entries()) {
      const name = `CC-Switch-v1.2.3${rule.suffix}`;
      files[name] = `asset-${index}`;
      expected.set(name, rule);
    }
    files["CC-Switch-v1.2.3-Windows.msi.sig"] = "signature";
    files["latest.json"] = "{}";
    files["checksums.txt"] = "ignored";

    withAssets(files, (dir) => {
      const manifest = buildDownloadManifest({
        assetsDir: dir,
        tag: "v1.2.3",
        baseUrl: "https://dl.example.test///",
        pubDate: fixedDate,
      });

      expect(manifest.version).toBe("1.2.3");
      expect(manifest.tag).toBe("v1.2.3");
      expect(manifest.pubDate).toBe("2026-01-02T03:04:05.000Z");
      expect(manifest.files).toHaveLength(expected.size);
      expect(new Set(manifest.files.map((file) => file.name))).toEqual(
        new Set(expected.keys()),
      );

      for (const file of manifest.files) {
        const rule = expected.get(file.name)!;
        expect(file.platform).toBe(rule.platform);
        expect(file.kind).toBe(rule.kind);
        expect(file.arch).toBe(rule.arch);
        expect(file.size).toBe(Buffer.byteLength(files[file.name]));
        expect(file.sha256).toBe(
          createHash("sha256").update(files[file.name]).digest("hex"),
        );
        expect(file.url).toBe(
          `https://dl.example.test/v1.2.3/${encodeURIComponent(file.name)}`,
        );
      }
    });
  });

  it("rejects an output with no matched release assets", () => {
    withAssets({ "latest.json": "{}", "notes.txt": "ignored" }, (dir) => {
      expect(() =>
        buildDownloadManifest({
          assetsDir: dir,
          tag: "v1.2.3",
          baseUrl: "https://dl.example.test",
          pubDate: fixedDate,
        }),
      ).toThrow(/No release assets matched/);
    });
  });

  it("rejects an invalid publication date", () => {
    withAssets({ "CC-Switch-v1.2.3-Windows.msi": "msi" }, (dir) => {
      expect(() =>
        buildDownloadManifest({
          assetsDir: dir,
          tag: "v1.2.3",
          baseUrl: "https://dl.example.test",
          pubDate: new Date("not-a-date"),
        }),
      ).toThrow(/Invalid pub-date/);
    });
  });

  it("keeps the CLI usage working end to end", () => {
    withAssets({ "CC-Switch-v2.0.0-Windows.msi": "msi" }, (dir) => {
      const output = path.join(dir, "manifest.json");
      const stdout = execFileSync(
        process.execPath,
        [
          scriptPath,
          dir,
          "v2.0.0",
          "https://dl.example.test",
          output,
          "2026-01-02T03:04:05Z",
        ],
        { encoding: "utf8" },
      );
      expect(stdout).toContain("Wrote");
      expect(stdout).toContain("with 1 files for v2.0.0");
      const manifest = JSON.parse(
        readFileSync(output, "utf8"),
      ) as DownloadManifest;
      expect(manifest.version).toBe("2.0.0");
      expect(manifest.pubDate).toBe("2026-01-02T03:04:05.000Z");
      expect(manifest.files).toHaveLength(1);
      expect(manifest.files[0].name).toBe("CC-Switch-v2.0.0-Windows.msi");
    });
  });

  it("fails the CLI with a clear error for an invalid pub-date", () => {
    withAssets({ "CC-Switch-v2.0.0-Windows.msi": "msi" }, (dir) => {
      const result = spawnSync(
        process.execPath,
        [
          scriptPath,
          dir,
          "v2.0.0",
          "https://dl.example.test",
          path.join(dir, "out.json"),
          "bad-date",
        ],
        { encoding: "utf8" },
      );
      expect(result.status).toBe(1);
      expect(result.stderr).toContain("Invalid pub-date: bad-date");
    });
  });
});
