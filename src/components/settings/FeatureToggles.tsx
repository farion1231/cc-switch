import { useState } from "react";
import { useTranslation } from "react-i18next";
import { useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { settingsApi, type AppId } from "@/lib/api";
import { useSettingsQuery } from "@/lib/query";
import { appsLeavingMode, useAppModes } from "@/lib/query/proxy";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { appHas } from "@/config/appSpecs";
import { extractErrorMessage } from "@/utils/errorUtils";
import type { Settings } from "@/types";
import {
  FEATURE_IDS,
  disabledFeaturesAfter,
  featureLabel,
  isFeatureEnabled,
  type FeatureId,
} from "@/config/features";
import {
  SettingsBlock,
  SettingsCard,
  SettingsSwitchRow,
} from "@/components/settings/SettingsLayout";

/**
 * 设置 → 通用里的功能开关：用不到的功能整项关掉，入口从侧栏消失，后端也不再为它读写各应用的
 * 文件（`settingsApi.setFeatureEnabled`，名单不走整份保存）。关掉的后果写在操作后的提示里。
 */
export function FeatureToggles() {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const { data: settings } = useSettingsQuery();
  const modes = useAppModes();
  const [pending, setPending] = useState<FeatureId | null>(null);

  const labelOf = (feature: FeatureId) => featureLabel(t, feature);

  const namesOf = (apps: AppId[]) =>
    apps.map((app) => APP_DISPLAY_NAME[app]).join(t("mcpPage.listSeparator"));

  /** 开关下面的说明：依赖的功能关着，或者关掉它会让哪些应用退回直连 */
  const noteOf = (feature: FeatureId) => {
    if (feature === "stack" && !isFeatureEnabled(settings, "routing")) {
      return t("settings.features.stackNeedsRouting");
    }
    const leaving = isFeatureEnabled(settings, feature)
      ? appsLeavingMode(modes, feature)
      : [];
    return leaving.length > 0
      ? t("settings.features.willLeaveRoute", { apps: namesOf(leaving) })
      : undefined;
  };

  /** 关掉之后的提示：退回直连的应用、哪些要重启，再加这项功能自己的说明 */
  const offDescription = (feature: FeatureId, left: AppId[]) => {
    const restart = left.filter((app) => appHas(app, "restartToApply"));
    return [
      left.length > 0 &&
        t("settings.features.leftRoute", { apps: namesOf(left) }),
      restart.length > 0 &&
        t("mode.toast.restartHint", { app: namesOf(restart) }),
      t(`settings.features.offDesc.${feature}`),
    ]
      .filter(Boolean)
      .join(" ");
  };

  const setList = (disabledFeatures: string[] | undefined) =>
    queryClient.setQueryData<Settings>(["settings"], (current) =>
      current ? { ...current, disabledFeatures } : current,
    );

  const toggle = async (feature: FeatureId, enabled: boolean) => {
    if (!settings || pending) return;
    const previous = settings.disabledFeatures;
    const name = labelOf(feature);
    const left = enabled ? [] : appsLeavingMode(modes, feature);
    const affectsModes = feature === "routing" || feature === "stack";
    // 先改界面，失败再改回去；名单以后端为准（刷新设置查询）
    setList(disabledFeaturesAfter(settings, feature, enabled));
    setPending(feature);
    try {
      const changed = await settingsApi.setFeatureEnabled(feature, enabled);
      // 重新打开时后端补了导入和同步，这项功能的数据都要重读；关掉只用刷新设置，关路由、聚合
      // 时应用退回了直连，也要全部重读
      await queryClient.invalidateQueries(
        enabled || affectsModes ? undefined : { queryKey: ["settings"] },
      );
      if (!changed) return;
      if (enabled) {
        toast.success(t("settings.features.turnedOn", { name }));
      } else {
        toast.success(t("settings.features.turnedOff", { name }), {
          description: offDescription(feature, left),
        });
      }
    } catch (error) {
      setList(previous);
      // 有一个应用退不出来，前面几个可能已经退了
      if (affectsModes) void queryClient.invalidateQueries();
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
            description={noteOf(feature)}
            checked={isFeatureEnabled(settings, feature)}
            disabled={
              !settings ||
              pending !== null ||
              (feature === "stack" && !isFeatureEnabled(settings, "routing"))
            }
            onCheckedChange={(value) => void toggle(feature, value)}
          />
        ))}
      </SettingsCard>
    </SettingsBlock>
  );
}
