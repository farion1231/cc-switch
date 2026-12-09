import { describe, expect, it } from "vitest";
import { APP_IDS, APP_SPECS } from "@/config/appSpecs";
import {
  KNOWN_APP_TYPES,
  getCacheWriteAvailability,
  omitsCacheWrites,
} from "@/types/usage";

describe("KNOWN_APP_TYPES", () => {
  // 清单从应用表派生；这里钉住派生前手写的内容和顺序，用量页的筛选按钮按它排。
  it("keeps the apps and order of the dashboard filter", () => {
    expect(KNOWN_APP_TYPES).toEqual([
      "claude",
      "codex",
      "gemini",
      "grokbuild",
      "opencode",
      "pi",
      "mcode",
      "kimi",
      "dsh",
      "agy",
      "omp",
      "copilot",
      "workbuddy",
      "codebuddy",
      "zcode",
      "qoder",
    ]);
  });

  it("is the apps with a session-log importer, in the default app order", () => {
    expect(KNOWN_APP_TYPES).toEqual(
      APP_IDS.filter((app) => APP_SPECS[app].sessionUsage),
    );
  });
});

describe("getCacheWriteAvailability", () => {
  it("distinguishes cache-write support across fixed protocols", () => {
    expect(getCacheWriteAvailability(["claude"])).toBe("ok");
    expect(getCacheWriteAvailability(["codex"])).toBe("ok");
    expect(getCacheWriteAvailability(["claude", "codex"])).toBe("ok");
    expect(getCacheWriteAvailability(["pi"])).toBe("partial");
    expect(getCacheWriteAvailability(["codex", "gemini"])).toBe("partial");
    expect(getCacheWriteAvailability(["gemini", "grokbuild"])).toBe("na");
    expect(getCacheWriteAvailability([])).toBe("ok");
  });

  it("treats a zero cache write as unreported only for Gemini and Grok Build", () => {
    expect(omitsCacheWrites("codex")).toBe(false);
    expect(omitsCacheWrites("claude")).toBe(false);
    expect(omitsCacheWrites("gemini")).toBe(true);
    expect(omitsCacheWrites("grokbuild")).toBe(true);
  });
});
