import { useCallback, useEffect } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { resolveVisibleApps } from "@/config/appConfig";
import { isFeatureEnabled } from "@/config/features";
import { managedAuthStatusQuery } from "@/lib/query/managedAuth";
import { useSettingsQuery } from "@/lib/query/settings";
import {
  useClaudeAccountQuota,
  useCodexOauthQuotaByAccountId,
} from "@/lib/query/subscription";
import { toast } from "@/lib/toast";
import {
  appendSample,
  loadHistory,
  saveHistory,
  toSample,
  type Account,
  type HistoryEntry,
} from "./quotaHistory";

const key = ["local-quota-history"] as const;

export function useQuotaHistory() {
  const client = useQueryClient();
  const { t } = useTranslation();
  const { data } = useQuery({
    queryKey: key,
    queryFn: loadHistory,
    initialData: loadHistory,
    enabled: false,
  });

  const update = useCallback(
    (change: (entries: HistoryEntry[]) => HistoryEntry[]) => {
      // Read the latest value even if two accounts finish in the same render.
      const current = client.getQueryData<HistoryEntry[]>(key) ?? [];
      const next = change(current);
      if (next === current) return;
      try {
        client.setQueryData(key, saveHistory(next));
      } catch {
        toast.error(t("usage.quotaHistory.storageError"));
      }
    },
    [client, t],
  );

  return { entries: data, update };
}

export function useQuotaAccounts(showAll: boolean) {
  const { data: settings } = useSettingsQuery();
  const { entries } = useQuotaHistory();
  const visible = resolveVisibleApps(settings ?? {});
  const enabled = (provider: Account["provider"]) =>
    !!settings &&
    isFeatureEnabled(settings, "usage") &&
    visible[provider === "codex_oauth" ? "codex" : "claude"] &&
    (showAll || entries.some((e) => e.provider === provider && e.since));
  const codex = useQuery({
    ...managedAuthStatusQuery("codex_oauth"),
    enabled: enabled("codex_oauth"),
  });
  const claude = useQuery({
    ...managedAuthStatusQuery("claude_official"),
    enabled: enabled("claude_official"),
  });
  const accounts = (provider: Account["provider"], query: typeof codex) =>
    enabled(provider) && !query.isError
      ? (query.data?.accounts ?? [])
          .filter((a) => !a.reauth_required && !a.requires_reauth)
          .map((a) => ({
            provider,
            id: a.id,
            label:
              (provider === "codex_oauth" ? "ChatGPT" : "Claude") +
              " · " +
              a.login,
          }))
      : [];
  return {
    accounts: [
      ...accounts("codex_oauth", codex),
      ...accounts("claude_official", claude),
    ],
    loading: codex.isLoading || claude.isLoading,
    manual: settings?.officialQuotaManualOnly,
  };
}

// Use the same query observers, cache keys and manual-only policy as the cards.
// Keep the observer mounted when leaving Usage, including while in the tray.
function AccountRecorder({ provider, id }: Account) {
  const { update } = useQuotaHistory();
  const useQuota =
    provider === "codex_oauth"
      ? useCodexOauthQuotaByAccountId
      : useClaudeAccountQuota;
  const { data } = useQuota(id, {
    autoQuery: true,
    autoQueryIntervalMinutes: 15,
  });
  useEffect(() => {
    const point = data && toSample(data);
    if (point)
      update((entries) => appendSample(entries, { provider, id }, point));
  }, [provider, id, data, update]);
  return null;
}

export function QuotaRecorder() {
  const { entries } = useQuotaHistory();
  return entries.some((e) => e.since) ? (
    <ActiveRecorders entries={entries} />
  ) : null;
}

function ActiveRecorders({ entries }: { entries: HistoryEntry[] }) {
  const { accounts } = useQuotaAccounts(false);
  return accounts.map(({ provider, id }) =>
    entries.some((e) => e.provider === provider && e.id === id && e.since) ? (
      <AccountRecorder key={provider + id} provider={provider} id={id} />
    ) : null,
  );
}
