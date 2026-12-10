import { useState } from "react";
import type { QoderEdition } from "@/config/qoder";
import { useQoderEdition } from "@/hooks/useQoderEdition";
import { useSaveSettingsMutation, useSettingsQuery } from "@/lib/query";
import { QoderAccountLogin } from "./QoderAccountLogin";

interface QoderAuthSectionProps {
  installedEditions?: readonly QoderEdition[];
  helpSide?: "top" | "bottom";
}

/**
 * 授权中心里的 Qoder 一组：只管理本机实际安装的版本（只装了一个时直接锁定该版本登入点，
 * 两个都装了则跟随设置页/应用页选中的版本，并在切换时同步写回设置）。
 */
export function QoderAuthSection({
  installedEditions,
  helpSide,
}: QoderAuthSectionProps) {
  const { data: settings } = useSettingsQuery();
  const saveSettings = useSaveSettingsMutation();
  const preferredEdition = useQoderEdition();
  const [fallbackEdition, setFallbackEdition] = useState<QoderEdition | null>(
    null,
  );
  const availableEditions: readonly QoderEdition[] =
    installedEditions && installedEditions.length > 0
      ? installedEditions
      : preferredEdition
        ? [preferredEdition]
        : [];
  if (availableEditions.length === 0) return null;

  const activeEdition =
    availableEditions.length === 1
      ? availableEditions[0]
      : preferredEdition && availableEditions.includes(preferredEdition)
        ? preferredEdition
        : fallbackEdition && availableEditions.includes(fallbackEdition)
          ? fallbackEdition
          : availableEditions[0];

  const handleSelectEdition = (next: QoderEdition) => {
    if (
      next === activeEdition ||
      availableEditions.length <= 1 ||
      saveSettings.isPending
    )
      return;
    if (!settings) {
      setFallbackEdition(next);
      return;
    }
    // 保存 mutation 要从缓存读取旧版本，成功后会刷新设置及供应商状态。
    void saveSettings
      .mutateAsync({ ...settings, qoderEdition: next })
      .catch(() => {});
  };

  return (
    <QoderAccountLogin
      key={activeEdition}
      edition={activeEdition}
      availableEditions={availableEditions}
      onSelectEdition={handleSelectEdition}
      editionSwitchPending={saveSettings.isPending}
      helpSide={helpSide}
    />
  );
}
