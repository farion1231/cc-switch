import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { SettingsSwitchRow } from "@/components/settings/SettingsLayout";
import {
  claudeSettingsIsolationKey,
  useClaudeSettingsIsolation,
} from "@/hooks/useClaudeSettingsIsolation";
import { settingsApi } from "@/lib/api";
import { toast } from "@/lib/toast";
import { extractErrorMessage } from "@/utils/errorUtils";

export function ClaudeSettingsIsolationSwitch() {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const isolation = useClaudeSettingsIsolation();
  const saveIsolation = useMutation({
    mutationFn: (enabled: boolean) =>
      settingsApi.setClaudeSettingsIsolation(enabled),
    onError: (error) =>
      toast.error(t("notifications.claudeSettingsIsolationFailed"), {
        description: extractErrorMessage(error),
      }),
    onSettled: () =>
      queryClient.invalidateQueries({ queryKey: claudeSettingsIsolationKey }),
  });

  return (
    <SettingsSwitchRow
      label={t("settings.claudeSettingsIsolation")}
      help={{
        title: t("settings.claudeSettingsIsolation"),
        body: t("settings.claudeSettingsIsolationDescription"),
      }}
      checked={isolation.data ?? false}
      disabled={!isolation.isSuccess || saveIsolation.isPending}
      onCheckedChange={(enabled) => saveIsolation.mutate(enabled)}
    />
  );
}
