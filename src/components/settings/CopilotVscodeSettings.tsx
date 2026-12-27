import { useState } from "react";
import { useTranslation } from "react-i18next";
import { copilotVscodeApi } from "@/lib/api/copilotVscode";
import type { Settings } from "@/types";
import { toast } from "@/lib/toast";
import { extractErrorMessage } from "@/utils/errorUtils";
import { SettingsSwitchRow } from "./SettingsLayout";

export function CopilotVscodeSettings({
  settings,
  isSaving,
  onAutoSave,
}: {
  settings: Settings;
  isSaving: boolean;
  onAutoSave: (updates: Pick<Settings, "copilotVscode">) => Promise<boolean>;
}) {
  const { t } = useTranslation();
  const options = settings.copilotVscode ?? { enabled: false, targets: [] };
  const [working, setWorking] = useState(false);
  const busy = working || isSaving;

  const save = async (enabled: boolean) => {
    if (busy) return;
    setWorking(true);
    try {
      let targets = options.targets;
      if (enabled) {
        const discoveredTargets = await copilotVscodeApi.targets();
        targets = Array.from(new Set(discoveredTargets));
        if (targets.length === 0) {
          toast.error(t("settings.copilotVscode.noTargets"));
          return;
        }
      }
      await onAutoSave({ copilotVscode: { enabled, targets } });
    } catch (error) {
      toast.error(t("settings.copilotVscode.failed"), {
        description: extractErrorMessage(error),
      });
    } finally {
      setWorking(false);
    }
  };

  return (
    <SettingsSwitchRow
      label={t("settings.copilotVscode.enable")}
      help={{
        title: t("settings.copilotVscode.enable"),
        body: t("settings.copilotVscode.description"),
      }}
      checked={options.enabled}
      disabled={busy}
      onCheckedChange={(enabled) => void save(enabled)}
    />
  );
}
