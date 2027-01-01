import { describe, expect, it } from "vitest";
import {
  isAppManaged,
  orderAppIds,
  resolveFeatureApp,
  resolveVisibleApps,
} from "@/config/appConfig";
import { APP_IDS, APP_IDS_WITH } from "@/config/appSpecs";

describe("orderAppIds", () => {
  it("falls back to the default order when nothing is saved", () => {
    expect(orderAppIds(undefined)).toEqual(APP_IDS);
    expect(orderAppIds([])).toEqual(APP_IDS);
  });

  it("keeps the saved order and drops unknown or repeated ids", () => {
    const saved = [...APP_IDS].reverse();
    expect(orderAppIds(["future-app", ...saved, "claude"])).toEqual(saved);
  });

  it("puts an app missing from the saved order after its default predecessor", () => {
    const saved = APP_IDS.filter((app) => app !== "kimi");
    const [first, ...rest] = saved;
    // 把 mimo-desktop（kimi 默认的前一个）挪到最后，kimi 应跟着它
    const moved = [
      first,
      ...rest.filter((app) => app !== "mimo-desktop"),
      "mimo-desktop",
    ];
    expect(orderAppIds(moved)).toEqual([...moved, "kimi"]);
    expect(orderAppIds(APP_IDS.filter((app) => app !== "claude"))[0]).toBe(
      "claude",
    );
  });
  it("uses page-specific defaults without changing the shared default order", () => {
    const defaults = [...APP_IDS].reverse();
    expect(orderAppIds(undefined, defaults)).toEqual(defaults);
    expect(orderAppIds([], defaults)).toEqual(defaults);
    const [first, ...rest] = defaults;
    expect(orderAppIds(rest, defaults)).toEqual([first, ...rest]);
    expect(orderAppIds(undefined)).toEqual(APP_IDS);
  });
});

describe("resolveVisibleApps", () => {
  it("shows and manages every app until a list is written", () => {
    for (const settings of [undefined, null, {}]) {
      const visible = resolveVisibleApps(settings);
      expect(APP_IDS.every((app) => visible[app])).toBe(true);
      expect(APP_IDS.every((app) => isAppManaged(settings, app))).toBe(true);
    }
  });

  it("shows only apps that are enabled and not hidden from the sidebar", () => {
    const settings = {
      managedApps: ["claude", "codex", "gemini"],
      visibleApps: { ...resolveVisibleApps(undefined), gemini: false },
    };
    const visible = resolveVisibleApps(settings);
    expect(APP_IDS.filter((app) => visible[app])).toEqual(["claude", "codex"]);
    // 隐藏不等于停用：Gemini 还归 CC Switch 管，后来新增、不在名单里的应用则不管
    expect(isAppManaged(settings, "gemini")).toBe(true);
    expect(isAppManaged(settings, "qoder")).toBe(false);
  });
});

describe("resolveFeatureApp", () => {
  const promptApps = APP_IDS_WITH.prompts;
  const all = resolveVisibleApps(undefined);

  it("lets Claude Desktop use Claude Code's content while Claude Code is enabled", () => {
    // sharedFeatureAppOf("claude-desktop") 是 "claude"：没有名单、或只是从侧栏隐藏，都照旧借用
    expect(resolveFeatureApp(undefined, ["claude", "claude"], promptApps)).toBe(
      "claude",
    );
    const hidden = { visibleApps: { ...all, claude: false } };
    expect(resolveFeatureApp(hidden, ["claude", "claude"], promptApps)).toBe(
      "claude",
    );
  });

  it("moves to the first shown app once Claude Code is disabled", () => {
    const settings = {
      managedApps: ["claude-desktop", "gemini", "codex"],
      visibleApps: { ...all, gemini: false },
      appOrder: ["claude-desktop", "gemini", "codex"],
    };
    // Gemini 排在前面但从侧栏隐藏了，落到 Codex
    expect(resolveFeatureApp(settings, ["claude", "claude"], promptApps)).toBe(
      "codex",
    );
    // 选中的应用自己有这项功能时不受影响
    expect(resolveFeatureApp(settings, ["codex", "claude"], promptApps)).toBe(
      "codex",
    );
  });

  it("falls back to Claude Code for an app without the feature, and to null when nothing is left", () => {
    expect(
      resolveFeatureApp(undefined, ["openclaw", "claude"], promptApps),
    ).toBe("claude");
    const onlyDesktop = { managedApps: ["claude-desktop", "openclaw"] };
    expect(
      resolveFeatureApp(onlyDesktop, ["claude", "claude"], promptApps),
    ).toBeNull();
  });
});
