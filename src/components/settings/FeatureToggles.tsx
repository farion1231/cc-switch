import { useState } from "react";
import { useTranslation } from "react-i18next";
import { useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { settingsApi } from "@/lib/api";
import { useSettingsQuery } from "@/lib/query";
import { extractErrorMessage } from "@/utils/errorUtils";
import type { Settings } from "@/types";
import {
  FEATURE_IDS,
  disabledFeaturesAfter,
  isFeatureEnabled,
  type FeatureId,
} from "@/config/features";
import {
  SettingsBlock,
  SettingsCard,
  SettingsSwitchRow,
} from "@/components/settings/SettingsLayout";

/** 功能的名字，和侧栏上的叫法一致（MCP 是专名，不翻译）。 */
const FEATURE_LABEL_KEY: Record<Exclude<FeatureId, "mcp">, string> = {
  skills: "nav.skills",
  prompts: "nav.prompts",
  plugins: "nav.plugins",
  sessions: "nav.sessions",
  usage: "nav.usage",
};

/**
 * 设置 → 通用里的功能开关：用不到的功能整项关掉，入口从侧栏消失，后端也不再为它读写各应用的
 * 文件（`settingsApi.setFeatureEnabled`，名单不走整份保存）。关掉的后果写在操作后的提示里。
 */
export function FeatureToggles() {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const { data: settings } = useSettingsQuery();
  const [pending, setPending] = useState<FeatureId | null>(null);

  const labelOf = (feature: FeatureId) =>
    feature === "mcp" ? "MCP" : t(FEATURE_LABEL_KEY[feature]);

  const setList = (disabledFeatures: string[] | undefined) =>
    queryClient.setQueryData<Settings>(["settings"], (current) =>
      current ? { ...current, disabledFeatures } : current,
    );

  const toggle = async (feature: FeatureId, enabled: boolean) => {
    if (!settings || pending) return;
    const previous = settings.disabledFeatures;
    const name = labelOf(feature);
    // 先改界面，失败再改回去；名单以后端为准（刷新设置查询）
    setList(disabledFeaturesAfter(settings, feature, enabled));
    setPending(feature);
    try {
      const changed = await settingsApi.setFeatureEnabled(feature, enabled);
      // 重新打开时后端补了导入和同步，这项功能的数据都要重读；关掉只用刷新设置
      await queryClient.invalidateQueries(
        enabled ? undefined : { queryKey: ["settings"] },
      );
      if (!changed) return;
      if (enabled) {
        toast.success(t("settings.features.turnedOn", { name }));
      } else {
        toast.success(t("settings.features.turnedOff", { name }), {
          description: t(`settings.features.offDesc.${feature}`),
        });
      }
    } catch (error) {
      setList(previous);
      toast.error(t("settings.saveFailedGeneric"), {
        description: extractErrorMessage(error) || undefined,
      });
    } finally {
      setPending(null);
    }
  };

  return (
    <SettingsBlock
      title={t("settings.features.title")}
      help={{
        title: t("settings.features.title"),
        body: t("settings.features.help"),
      }}
    >
      <SettingsCard>
        {FEATURE_IDS.map((feature) => (
          <SettingsSwitchRow
            key={feature}
            label={labelOf(feature)}
            checked={isFeatureEnabled(settings, feature)}
            disabled={!settings || pending !== null}
            onCheckedChange={(value) => void toggle(feature, value)}
          />
        ))}
      </SettingsCard>
    </SettingsBlock>
  );
}
