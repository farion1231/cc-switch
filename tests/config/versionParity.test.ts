import { readFileSync } from "node:fs";
import path from "node:path";
import { parse as parseToml } from "smol-toml";
import { describe, expect, it } from "vitest";

const root = path.resolve(__dirname, "../..");
const readJson = (file: string) =>
  JSON.parse(readFileSync(path.join(root, file), "utf8")) as {
    version?: string;
  };

const packageVersion = readJson("package.json").version;
const tauriVersion = readJson("src-tauri/tauri.conf.json").version;
const cargo = parseToml(
  readFileSync(path.join(root, "src-tauri/Cargo.toml"), "utf8"),
) as { package?: { version?: string } };
const lock = parseToml(
  readFileSync(path.join(root, "src-tauri/Cargo.lock"), "utf8"),
) as { package?: Array<{ name?: string; version?: string }> };
const lockedVersions = (lock.package ?? [])
  .filter((entry) => entry.name === "cc-switch")
  .map((entry) => entry.version);

describe("release version parity", () => {
  it("has a valid semantic version in package.json", () => {
    expect(packageVersion).toMatch(
      /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/,
    );
  });

  it("keeps package, Cargo, Tauri and Cargo.lock versions aligned", () => {
    expect(packageVersion).toBeDefined();
    expect(cargo.package?.version).toBe(packageVersion);
    expect(tauriVersion).toBe(packageVersion);
    expect(lockedVersions).toEqual([packageVersion]);
  });
});
