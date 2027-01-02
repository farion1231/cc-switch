import type { TFunction } from "i18next";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import type { AppId } from "@/lib/api";

/**
 * 后端给会话日志导入的用量返回的占位供应商名（`usage_stats.rs` 的
 * `provider_name_coalesce`）。这些名字同时是供应商筛选的取值，原样回传后端
 * 精确匹配，所以只在显示时翻译，不能改动传给后端的值。
 */
const SESSION_PROVIDER_APPS: Record<string, AppId> = {
  "Claude (Session)": "claude",
  "Codex (Session)": "codex",
  "Gemini (Session)": "gemini",
  "OpenCode (Session)": "opencode",
  "Grok Build (Session)": "grokbuild",
  "MiniMax Code (Session)": "mcode",
  "Kimi Code (Session)": "kimi",
  "WorkBuddy (Session)": "workbuddy",
  "CodeBuddy (Session)": "codebuddy",
  "Pi (Session)": "pi",
  "Oh My Pi (Session)": "omp",
  "Antigravity (Session)": "agy",
  "Copilot CLI (Session)": "copilot",
  "DeepSeek Harness (Session)": "dsh",
  "ZCode (Session)": "zcode",
  "Qoder CLI (Session)": "qoder",
  "Qoder CLI CN (Session)": "qoder",
  "Step Code (Session)": "stepcode",
};

/**
 * 同样来自会话日志、但能认出走的是官方账号登录（OAuth）的占位名。
 * DeepSeek Harness 的 Web 与 Desktop 共用一份 DeepSeek 账号登录，用量合并记在 dsh 下。
 */
const SESSION_ACCOUNT_PROVIDER_APPS: Record<string, AppId> = {
  "DeepSeek Harness (OAuth)": "dsh",
};

/** 会话日志占位名中需要自定义应用展示名的条目。 */
const SESSION_PROVIDER_APP_LABELS: Record<string, string> = {
  "Qoder IDE (Session)": "Qoder IDE",
  "Qoder IDE CN (Session)": "Qoder IDE CN",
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
  const customAppLabel = SESSION_PROVIDER_APP_LABELS[name];
  if (customAppLabel) {
    return {
      label: t("usage.sessionProvider.label", { app: customAppLabel }),
      shortLabel: t("usage.sessionProvider.short"),
      hint: t("usage.sessionProvider.hint"),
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
