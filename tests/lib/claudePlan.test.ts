import { describe, expect, it } from "vitest";
import type { TFunction } from "i18next";
import { claudePlanLabel } from "@/lib/claudePlan";

// 测试里 i18n 用空资源：按 defaultValue 断言
const t = ((key: string, options?: { defaultValue?: string }) =>
  options?.defaultValue ?? key) as unknown as TFunction;

describe("claudePlanLabel", () => {
  it("names each plan, using the names Anthropic switched to on 2026-10-30", () => {
    expect(claudePlanLabel(t, "pro", null)).toBe("Pro");
    // 凭据仍记作 max + default_claude_max_20x / _5x，官方名称已改为 Ultra / Max
    expect(claudePlanLabel(t, "max", "default_claude_max_20x")).toBe("Ultra");
    expect(claudePlanLabel(t, "max", "default_claude_max_5x")).toBe("Max");
    expect(claudePlanLabel(t, "max", null)).toBe("Max");
    expect(claudePlanLabel(t, "team", null)).toBe("Team");
    expect(claudePlanLabel(t, "team", "default_claude_max_5x")).toBe(
      "Team 高级席位",
    );
    expect(claudePlanLabel(t, "enterprise", "x")).toBe("Enterprise");
  });

  it("looks the names up under the ultra and max keys", () => {
    const keys = ((key: string) => key) as unknown as TFunction;
    expect(claudePlanLabel(keys, "max", "default_claude_max_20x")).toBe(
      "provider.form.claudeAccount.plan.ultra",
    );
    expect(claudePlanLabel(keys, "max", "default_claude_max_5x")).toBe(
      "provider.form.claudeAccount.plan.max",
    );
  });

  it("shows an unknown plan as is and nothing when there is none", () => {
    expect(claudePlanLabel(t, "ultra", null)).toBe("Ultra");
    expect(claudePlanLabel(t, null, "default_claude_max_20x")).toBeNull();
    expect(claudePlanLabel(t, " ", null)).toBeNull();
  });
});
