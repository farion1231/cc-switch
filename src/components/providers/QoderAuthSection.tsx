import { useState } from "react";
import type { QoderEdition } from "@/config/qoder";
import { useQoderEdition } from "@/hooks/useQoderEdition";
import { QoderAccountLogin } from "./QoderAccountLogin";

interface QoderAuthSectionProps {
  installedEditions?: readonly QoderEdition[];
  helpSide?: "top" | "bottom";
}

/**
 * 授权中心里的 Qoder 一组：只管理本机实际安装的版本（只装了一个时直接锁定它，
 * 两个都装了则允许在授权中心内切换要管理/登录的版本）。
 */
export function QoderAuthSection({
  installedEditions,
  helpSide,
}: QoderAuthSectionProps) {
  const preferredEdition = useQoderEdition();
  const [selectedEdition, setSelectedEdition] = useState<QoderEdition | null>(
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
      : selectedEdition && availableEditions.includes(selectedEdition)
        ? selectedEdition
        : preferredEdition && availableEditions.includes(preferredEdition)
          ? preferredEdition
          : availableEditions[0];

  return (
    <QoderAccountLogin
      key={activeEdition}
      edition={activeEdition}
      availableEditions={availableEditions}
      onSelectEdition={setSelectedEdition}
      helpSide={helpSide}
    />
  );
}
