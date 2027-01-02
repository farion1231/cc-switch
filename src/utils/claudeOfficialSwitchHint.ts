import type { TFunction } from "i18next";
import type { ExternalToast } from "sonner";

/**
 * Claude Code 从第三方（或本地路由）回到官方直连时，成功提示下面多一行。
 *
 * 开着的会话每次请求都重读地址和 Key，但模型名、`anthropic-beta` 里的 oauth 标记（按模型名
 * 缓存）留在它自己的进程里，改 `settings.json` 影响不到：会继续拿第三方的模型名请求官方；
 * 模型名没变时缺 oauth 标记，第一条会 401，CLI 刷新登录后下一条恢复（2.1.353 用假接口核实）。
 */
export function claudeOfficialSwitchToastExtras(
  t: TFunction,
): Pick<ExternalToast, "description" | "duration"> {
  return {
    description: t("notifications.claudeOpenSessionsHint", {
      defaultValue:
        "已打开的会话请用 /model 重选模型；若报 401，再发一次即可。",
    }),
    duration: 8000,
  };
}
