import { useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import type { QoderEdition } from "@/config/qoder";
import { useQoderEdition } from "@/hooks/useQoderEdition";
import { useSaveSettingsMutation, useSettingsQuery } from "@/lib/query";
import type { Settings } from "@/types";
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
  const queryClient = useQueryClient();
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
    if (next === activeEdition || availableEditions.length <= 1) return;
    if (!settings) {
      setFallbackEdition(next);
      return;
    }
    const previous = settings;
    const updated: Settings = { ...settings, qoderEdition: next };
    queryClient.setQueryData<Settings>(["settings"], updated);
    void saveSettings.mutateAsync(updated).catch(() => {
      queryClient.setQueryData<Settings>(["settings"], previous);
    });
  };

  return (
    <QoderAccountLogin
      key={activeEdition}
      edition={activeEdition}
      availableEditions={availableEditions}
      onSelectEdition={handleSelectEdition}
      helpSide={helpSide}
    />
  );
}
