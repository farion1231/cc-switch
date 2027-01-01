import type { Provider } from "@/types";

// ChatGPT 登录 2026-12-02 起不再提供 5.6 Sol 和 Terra（报 "model is not supported when
// using Codex with a ChatGPT account"），按官方给的对应关系换。用 API Key 仍能调用，别处不换。
const REPLACEMENTS: Record<string, string> = { sol: "6.2", terra: "6.1" };
// 型号和显示名都认；后面可能跟着 `[1M]` 之类的后缀，`gpt-5.6-sol-xxx` 是别的型号。
const RETIRED = /\b(gpt-)5\.6([- ])(sol|terra)(?![\w-])/gi;

const upgrade = (text: string) =>
  text.replace(
    RETIRED,
    (_, gpt: string, separator: string, tier: string) =>
      `${gpt}${REPLACEMENTS[tier.toLowerCase()]}${separator}${tier}`,
  );

/**
 * 把 ChatGPT 登录卡（Claude Code / Claude Desktop）里已下线的型号换成新的。
 * 没有要换的返回 null。
 */
export function replaceRetiredChatGptModels(
  provider: Provider,
): { provider: Provider; retired: string[] } | null {
  const retired = new Set<string>();
  const replace = (value: string) => {
    for (const [, , , tier] of value.matchAll(RETIRED))
      retired.add(`GPT-5.6 ${tier[0].toUpperCase()}${tier.slice(1)}`);
    return upgrade(value);
  };

  const next = { ...provider };
  const env = provider.settingsConfig?.env;
  if (env && typeof env === "object") {
    next.settingsConfig = {
      ...provider.settingsConfig,
      env: Object.fromEntries(
        Object.entries(env).map(([key, value]) => [
          key,
          key.includes("MODEL") && typeof value === "string"
            ? replace(value)
            : value,
        ]),
      ),
    };
  }
  const routes = provider.meta?.claudeDesktopModelRoutes;
  if (routes) {
    next.meta = {
      ...provider.meta,
      claudeDesktopModelRoutes: Object.fromEntries(
        Object.entries(routes).map(([id, route]) => [
          id,
          {
            ...route,
            model: replace(route.model),
            ...(route.labelOverride
              ? { labelOverride: replace(route.labelOverride) }
              : {}),
          },
        ]),
      ),
    };
  }
  return retired.size > 0
    ? { provider: next, retired: [...retired].sort() }
    : null;
}
