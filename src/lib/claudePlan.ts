import type { TFunction } from "i18next";

/**
 * Claude 订阅套餐的显示名。优先用 Claude Code 缓存的服务器显示名（`displayName`，即
 * `.claude.json` 的 `oauthAccount.planDisplayName`），官方再改名时不用改这里。没有时按
 * `subscriptionType`（Claude Code 记在凭据里）加 `rateLimitTier` 区分 Max / Ultra、
 * Team 高级席位。认不出的套餐照原样写，读不到时为 null。
 *
 * Anthropic 2026-10-30 把 Max 20x 改名为 Ultra、Max 5x 改名为 Max，凭据里的字段没变
 * （仍是 `max` + `default_claude_max_20x` / `default_claude_max_5x`）。
 */
export function claudePlanLabel(
  t: TFunction,
  subscriptionType: string | null | undefined,
  rateLimitTier: string | null | undefined,
  displayName?: string | null,
): string | null {
  const shown = displayName?.trim();
  if (shown) return shown;
  const type = subscriptionType?.trim().toLowerCase();
  if (!type) return null;
  const key = "provider.form.claudeAccount.plan";
  switch (type) {
    case "pro":
      return t(`${key}.pro`, { defaultValue: "Pro" });
    case "max":
      if (rateLimitTier === "default_claude_max_20x") {
        return t(`${key}.ultra`, { defaultValue: "Ultra" });
      }
      return t(`${key}.max`, { defaultValue: "Max" });
    case "team":
      // Claude Code 自己也按这个组合认 Team 的高级席位
      return rateLimitTier === "default_claude_max_5x"
        ? t(`${key}.teamPremium`, { defaultValue: "Team 高级席位" })
        : t(`${key}.team`, { defaultValue: "Team" });
    case "enterprise":
      return t(`${key}.enterprise`, { defaultValue: "Enterprise" });
    default:
      return type.charAt(0).toUpperCase() + type.slice(1);
  }
}
