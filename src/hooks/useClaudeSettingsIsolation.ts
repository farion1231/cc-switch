import { useQuery } from "@tanstack/react-query";
import { settingsApi } from "@/lib/api";

export const claudeSettingsIsolationKey = [
  "claude-settings-isolation",
] as const;

export function useClaudeSettingsIsolation(enabled = true) {
  return useQuery({
    queryKey: claudeSettingsIsolationKey,
    queryFn: () => settingsApi.getClaudeSettingsIsolation(),
    enabled,
  });
}
