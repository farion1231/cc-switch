import type { TFunction } from "i18next";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { APP_IDS_WITH, APP_SPECS } from "@/config/appSpecs";
import type { AppId } from "@/lib/api";

/**
 * 占位供应商名里的应用名和应用全称不一样的：Claude、Gemini 沿用最初的短名
 * （后端 `session_provider_label` 同样处理）。
 */
const SESSION_PROVIDER_APP_NAME: Partial<Record<AppId, string>> = {
  claude: "Claude",
  gemini: "Gemini",
};

/**
 * 后端给 `app` 的会话日志用量返回的占位供应商名（`usage_stats.rs` 的
 * `session_provider_label`），如 `Claude (Session)`；没有会话日志导入器的应用是 null。
 * 两边的结果由 tests/config/backendConstants.test.ts 校验。
 */
export function sessionProviderLabel(app: AppId): string | null {
  if (!APP_SPECS[app].sessionUsage) return null;
  return `${SESSION_PROVIDER_APP_NAME[app] ?? APP_DISPLAY_NAME[app]} (Session)`;
}

/**
 * 占位供应商名 → 应用，从应用表派生。这些名字同时是供应商筛选的取值，原样回传后端
 * 精确匹配，所以只在显示时翻译，不能改动传给后端的值。
 */
const SESSION_PROVIDER_APPS: Record<string, AppId> = {
  ...Object.fromEntries(
    APP_IDS_WITH.sessionUsage.map((app) => [sessionProviderLabel(app), app]),
  ),
  // Qoder CLI 中国版是同一个应用的第二个占位名（后端 `usage_stats.rs` 单独列出）
  "Qoder CLI CN (Session)": "qoder",
};

/**
 * 同样来自会话日志、但能认出走的是官方账号登录（OAuth）的占位名。
 * DeepSeek Harness 的 Web 与 Desktop 共用一份 DeepSeek 账号登录，用量合并记在 dsh 下。
 */
const SESSION_ACCOUNT_PROVIDER_APPS: Record<string, AppId> = {
  "DeepSeek Harness (OAuth)": "dsh",
};

export interface UsageProviderLabel {
  label: string;
  /** 旁边已经有「应用」列时用的短名：会话日志占位名省掉应用名，其余同 label */
  shortLabel: string;
  /** 会话日志占位名才有：说明为什么分不出具体供应商 */
  hint?: string;
}

/** 用量面板里供应商名的显示文案；空名显示「未知供应商」。 */
export function getUsageProviderLabel(
  name: string | undefined,
  t: TFunction,
): UsageProviderLabel {
  if (!name) {
    const label = t("usage.unknownProvider");
    return { label, shortLabel: label };
  }
  const accountApp = SESSION_ACCOUNT_PROVIDER_APPS[name];
  if (accountApp) {
    return {
      label: t("usage.sessionAccountProvider.label", {
        app: APP_DISPLAY_NAME[accountApp],
      }),
      shortLabel: t("usage.sessionAccountProvider.short"),
      hint: t("usage.sessionAccountProvider.hint"),
    };
  }
  const app = SESSION_PROVIDER_APPS[name];
  if (!app) return { label: name, shortLabel: name };
  return {
    label: t("usage.sessionProvider.label", { app: APP_DISPLAY_NAME[app] }),
    shortLabel: t("usage.sessionProvider.short"),
    hint: t("usage.sessionProvider.hint"),
  };
}

/** 悬停提示：名字本身（截断时看全名），会话日志占位名再附上说明。 */
export function usageProviderTitle({
  label,
  hint,
}: Pick<UsageProviderLabel, "label" | "hint">) {
  return hint ? `${label}\n${hint}` : label;
}
