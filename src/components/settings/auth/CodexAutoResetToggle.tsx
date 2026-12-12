import { useId } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { Switch } from "@/components/ui/switch";
import { subscriptionApi } from "@/lib/api/subscription";
import { useSettingsQuery } from "@/lib/query/settings";
import { toast } from "@/lib/toast";

const autoResetKey = ["codex_oauth", "auto-reset"] as const;

export function CodexAutoResetToggle({
  accountId,
  login,
}: {
  accountId: string;
  login: string;
}) {
  const { t } = useTranslation();
  const hintId = useId();
  const client = useQueryClient();
  const { data: settings } = useSettingsQuery();
  const accounts = useQuery({
    queryKey: autoResetKey,
    queryFn: subscriptionApi.getCodexAutoReset,
  });
  const save = useMutation({
    mutationFn: (enabled: boolean) =>
      subscriptionApi.setCodexAutoReset(accountId, enabled),
    onError: () => toast.error(t("authCenter.autoReset.saveFailed")),
    onSettled: () => client.invalidateQueries({ queryKey: autoResetKey }),
  });
  const checked = accounts.data?.includes(accountId) ?? false;
  const paused = settings?.officialQuotaManualOnly === true;
  const label = t("authCenter.autoReset.label");
  const hint = accounts.isError
    ? t("authCenter.autoReset.loadFailed")
    : paused
      ? t("authCenter.autoReset.paused")
      : null;

  return (
    <div className="mt-1 text-caption text-fg-2">
      <label className="inline-flex cursor-pointer items-center gap-2">
        <Switch
          size="sm"
          checked={checked}
          disabled={
            !accounts.data ||
            save.isPending ||
            (!checked && (paused || !settings))
          }
          aria-label={`${label} · ${login}`}
          aria-describedby={hint ? hintId : undefined}
          onCheckedChange={(value) => save.mutate(value)}
        />
        {label}
      </label>
      {hint && (
        <p id={hintId} className="text-fg-3">
          {hint}
        </p>
      )}
    </div>
  );
}
