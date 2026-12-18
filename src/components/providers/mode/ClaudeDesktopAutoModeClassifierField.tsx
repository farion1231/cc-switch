import { useState } from "react";
import { useTranslation } from "react-i18next";
import { useQueryClient } from "@tanstack/react-query";
import { toast } from "@/lib/toast";
import { settingsApi } from "@/lib/api";
import { useSettingsQuery } from "@/lib/query";
import { extractErrorMessage } from "@/utils/errorUtils";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import type { ClaudeDesktopAutoModeClassifier } from "@/types";

// Radix Select 不收空值：代表「不写 autoModeClassifierModel，沿用 Desktop 默认」。
const DESKTOP_DEFAULT_CLASSIFIER = "__desktop_default__";
const SELECT_ID = "claude-desktop-auto-mode-classifier";

const ROLE_OPTIONS: Array<{
  value: ClaudeDesktopAutoModeClassifier;
  labelKey: string;
  defaultLabel: string;
}> = [
  {
    value: "sonnet",
    labelKey: "claudeDesktop.routeRoleSonnet",
    defaultLabel: "Sonnet",
  },
  {
    value: "opus",
    labelKey: "claudeDesktop.routeRoleOpus",
    defaultLabel: "Opus",
  },
  {
    value: "fable",
    labelKey: "claudeDesktop.routeRoleFable",
    defaultLabel: "Fable",
  },
  {
    value: "haiku",
    labelKey: "claudeDesktop.routeRoleHaiku",
    defaultLabel: "Haiku",
  },
];

/**
 * Claude Desktop 3P 的设备级「Auto Mode 审查模型」档位选择。后端写 profile 时按当前映射
 * 解析成实际发布给 Desktop 的 route ID 写入 `autoModeClassifierModel`。
 */
export function ClaudeDesktopAutoModeClassifierField() {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const { data: settings } = useSettingsQuery();
  const [saving, setSaving] = useState(false);
  const label = t("claudeDesktop.autoModeClassifierLabel", {
    defaultValue: "Auto Mode 审查模型",
  });
  const saved = settings?.claudeDesktopAutoModeClassifier;
  const selected =
    ROLE_OPTIONS.some((option) => option.value === saved) && saved
      ? saved
      : DESKTOP_DEFAULT_CLASSIFIER;

  const save = async (next: string) => {
    setSaving(true);
    try {
      const current = await settingsApi.get();
      await settingsApi.save({
        ...current,
        claudeDesktopAutoModeClassifier:
          next === DESKTOP_DEFAULT_CLASSIFIER
            ? undefined
            : (next as ClaudeDesktopAutoModeClassifier),
      });
    } catch (error) {
      console.error("[ClaudeDesktopAutoModeClassifier] Failed to save", error);
      toast.error(
        t("settings.saveFailedGeneric", { defaultValue: "保存失败，请重试" }),
        { description: extractErrorMessage(error) || undefined },
      );
    } finally {
      await queryClient.invalidateQueries({ queryKey: ["settings"] });
      setSaving(false);
    }
  };

  return (
    <div
      data-testid="claude-desktop-auto-mode-classifier"
      className="mb-3 rounded-panel border border-border bg-surface px-4 py-3"
    >
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="min-w-0 flex-1 space-y-1">
          <label htmlFor={SELECT_ID} className="text-sm font-medium text-fg-1">
            {label}
          </label>
          <p className="text-xs leading-relaxed text-fg-2">
            {t("claudeDesktop.autoModeClassifierHint", {
              defaultValue:
                "可选。选择 Auto Mode 安全审查使用的模型档位，CC Switch 会按当前模型映射解析出实际发布给 Claude Desktop 的模型 ID，写入配置档的 autoModeClassifierModel。不设置时沿用 Claude Desktop 默认；配置档设置后会优先于用户级 CLAUDE_CODE_AUTO_MODE_MODEL；修改后需要重启 Claude Desktop。",
            })}
          </p>
        </div>
        <Select
          value={selected}
          onValueChange={(next) => void save(next)}
          disabled={!settings || saving}
        >
          <SelectTrigger
            id={SELECT_ID}
            className="w-[210px]"
            aria-label={label}
          >
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value={DESKTOP_DEFAULT_CLASSIFIER}>
              {t("claudeDesktop.autoModeClassifierDefault", {
                defaultValue: "不设置（沿用 Desktop 默认）",
              })}
            </SelectItem>
            {ROLE_OPTIONS.map((option) => (
              <SelectItem key={option.value} value={option.value}>
                {t(option.labelKey, { defaultValue: option.defaultLabel })}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      </div>
    </div>
  );
}
