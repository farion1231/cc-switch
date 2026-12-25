import { describe, it, expect } from "vitest";
import {
  compareVersions,
  isUpdateAvailable,
  isPrereleaseVersion,
  formatAppVersion,
  releaseNotesUrl,
} from "./version";

describe("compareVersions", () => {
  it("compares fork revisions numerically within the upstream base", () => {
    expect(compareVersions("4.0.61.1", "4.0.61")).toBeGreaterThan(0);
    expect(compareVersions("4.0.61.10", "4.0.61.2")).toBeGreaterThan(0);
    expect(compareVersions("4.0.62", "4.0.61.99")).toBeGreaterThan(0);
    expect(compareVersions("4.0.62.1", "4.0.61.99")).toBeGreaterThan(0);
    expect(compareVersions("4.0.61+fork.1", "4.0.61.1")).toBe(0);
    expect(compareVersions("4.0.61+fork.2", "4.0.61.1")).toBeGreaterThan(0);
    expect(isPrereleaseVersion("4.0.61+fork.1")).toBe(false);
  });

  it("按主版本三段比较大小", () => {
    expect(compareVersions("2.1.156", "2.1.154")).toBeGreaterThan(0);
    expect(compareVersions("2.1.154", "2.1.156")).toBeLessThan(0);
    expect(compareVersions("2.2.0", "2.1.999")).toBeGreaterThan(0);
    expect(compareVersions("3.0.0", "2.9.9")).toBeGreaterThan(0);
    expect(compareVersions("2.1.156", "2.1.156")).toBe(0);
  });

  it("预发布版低于同核心的正式版", () => {
    expect(compareVersions("2.1.156-beta.1", "2.1.156")).toBeLessThan(0);
    expect(compareVersions("2.1.156", "2.1.156-rc.1")).toBeGreaterThan(0);
  });

  it("预发布段之间:数字按数值、数字<非数字、段多者更大", () => {
    expect(compareVersions("1.0.0-beta.2", "1.0.0-beta.11")).toBeLessThan(0);
    expect(compareVersions("1.0.0-alpha", "1.0.0-beta")).toBeLessThan(0);
    expect(compareVersions("1.0.0-beta", "1.0.0-beta.1")).toBeLessThan(0);
  });

  it("无法解析时保守返回 0", () => {
    expect(compareVersions("", "2.1.154")).toBe(0);
    expect(compareVersions("unknown", "2.1.154")).toBe(0);
  });

  it("开发构建(git describe / 开发通道 local version)不可比:保守返回 0", () => {
    // Hermes main/canary 通道自报 0.22.1+238.g<sha>:与 release 版本不可比
    expect(compareVersions("0.22.2", "0.22.1+238.g8211bb9")).toBe(0);
    expect(compareVersions("0.22.1+238.g8211bb9", "0.22.1")).toBe(0);
    expect(
      compareVersions("0.22.1+238.g8211bb9", "0.22.1+167.g0eeba2d7a2"),
    ).toBe(0);
    expect(compareVersions("1.0.1", "1.0.0+canary.20261015T070051Z")).toBe(0);
  });

  it("普通 semver build metadata 按规范忽略后照常比较", () => {
    // 1.0.0+linux.1 与 1.0.0 等价:1.0.1 更新,应提示
    expect(compareVersions("1.0.1", "1.0.0+linux.1")).toBeGreaterThan(0);
    expect(compareVersions("1.0.0+linux.1", "1.0.0")).toBe(0);
    expect(compareVersions("1.0.0+linux.1", "1.0.0+build.9")).toBe(0);
  });
});

describe("formatAppVersion", () => {
  it.each([
    ["4.0.61+fork.1", "4.0.61.1"],
    ["4.0.62+fork.12", "4.0.62.12"],
    ["4.0.61", "4.0.61"],
    ["4.0.61-beta.1", "4.0.61-beta.1"],
    ["4.0.61+linux.1", "4.0.61+linux.1"],
  ])("formats %s as %s", (version, expected) => {
    expect(formatAppVersion(version)).toBe(expected);
  });
});

describe("releaseNotesUrl", () => {
  it.each([
    ["4.0.61+fork.1", "DXShelley/cc-switch/releases/tag/v4.0.61.1"],
    ["4.0.61.2", "DXShelley/cc-switch/releases/tag/v4.0.61.2"],
    ["v4.0.61.1", "DXShelley/cc-switch/releases/tag/v4.0.61.1"],
    ["4.0.61", "farion1231/cc-switch/releases/tag/v4.0.61"],
    ["", "farion1231/cc-switch/releases"],
  ])("links %s to the matching release", (version, path) => {
    expect(releaseNotesUrl(version)).toBe(`https://github.com/${path}`);
  });
});

describe("isUpdateAvailable", () => {
  it("仅当 latest 严格高于 current 才提示更新", () => {
    expect(isUpdateAvailable("2.1.154", "2.1.156")).toBe(true);
  });

  it("抢先版反超 latest 时不提示更新(本地 156 > latest 154)", () => {
    // 本场景的核心:Claude Code next 通道 156 高于 npm latest 154
    expect(isUpdateAvailable("2.1.156", "2.1.154")).toBe(false);
  });

  it("版本相等不提示更新", () => {
    expect(isUpdateAvailable("2.1.156", "2.1.156")).toBe(false);
  });

  it("缺少当前版本或最新版本时不提示更新", () => {
    expect(isUpdateAvailable(undefined, "2.1.156")).toBe(false);
    expect(isUpdateAvailable("2.1.156", null)).toBe(false);
    expect(isUpdateAvailable("", "")).toBe(false);
  });

  it("开发构建不提示更新(版本号更低但内容更新,与 release 不可比)", () => {
    // Hermes main/canary 通道:本地 0.22.1+238.g<sha> vs GitHub latest release 0.22.2
    expect(isUpdateAvailable("0.22.1+238.g8211bb9", "0.22.2")).toBe(false);
  });

  it("带 semver build metadata 的正式版仍按规范提示更新", () => {
    // 1.0.0+linux.1 与 1.0.0 等价,latest 1.0.1 更新,应提示
    expect(isUpdateAvailable("1.0.0+linux.1", "1.0.1")).toBe(true);
    expect(isUpdateAvailable("1.0.0+linux.1", "1.0.0")).toBe(false);
  });
});

describe("isPrereleaseVersion", () => {
  it.each([
    ["2.3.2+linux-x64", false],
    ["2.3.2+glibc.2.31.0-x64", false],
    ["2.3.2-next.1+nightly", true],
    ["2.3.2--preview.1+local", true],
    ["2.3.2", false],
    [null, false],
  ])(
    "classifies %s without treating build metadata as the channel",
    (version, expected) => {
      expect(isPrereleaseVersion(version)).toBe(expected);
    },
  );
});
