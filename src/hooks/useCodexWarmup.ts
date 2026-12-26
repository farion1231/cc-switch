import { useCallback, useContext, useState } from "react";
import { QueryClientContext } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { subscriptionApi } from "@/lib/api/subscription";
import { toast } from "@/lib/toast";
import { extractErrorMessage } from "@/utils/errorUtils";
import type {
  CodexWarmupAccountResult,
  CodexWarmupBatchResult,
} from "@/types/subscription";

/**
 * Codex OAuth 官方账号一键预热 / 单号预热 Hook
 *
 * 复用后端 `CodexOAuthManager`，不改动 `~/.codex/auth.json`，不影响当前主力号；
 * 预热完成后立即将最新 `SubscriptionQuota` 写入 React Query 缓存以刷新倒计时。
 */
export function useCodexWarmup() {
  const { t } = useTranslation();
  const queryClient = useContext(QueryClientContext);
  const [warmingAll, setWarmingAll] = useState(false);
  const [warmingAccountIds, setWarmingAccountIds] = useState<Set<string>>(
    () => new Set(),
  );

  const syncQuotaCache = useCallback(
    async (results: CodexWarmupAccountResult[]) => {
      if (!queryClient) return;
      for (const item of results) {
        if (item.quota) {
          queryClient.setQueryData(
            ["codex_oauth", "quota", item.accountId],
            item.quota,
          );
        }
      }
      await queryClient.invalidateQueries({
        queryKey: ["codex_oauth", "quota"],
      });
    },
    [queryClient],
  );

  const warmupAccount = useCallback(
    async (
      accountId: string,
      displayName?: string,
      force = false,
    ): Promise<CodexWarmupAccountResult | null> => {
      const id = accountId.trim();
      if (!id) return null;

      setWarmingAccountIds((prev) => {
        const next = new Set(prev);
        next.add(id);
        return next;
      });

      try {
        const result = await subscriptionApi.warmupCodexOauthAccount(id, force);
        await syncQuotaCache([result]);
        const label = displayName?.trim() || result.email || id;

        if (result.status === "warmed") {
          toast.success(
            t("codexOauth.warmup.singleWarmed", {
              defaultValue: "已预热 {{name}}（{{model}}），倒计时已开始。",
              name: label,
              model: result.model || "Codex",
            }),
          );
        } else if (result.status === "already_warm") {
          toast.info(
            t("codexOauth.warmup.singleAlreadyWarm", {
              defaultValue: "{{name}} 已在计时中，跳过重复预热。",
              name: label,
            }),
          );
        } else {
          toast.error(
            t("codexOauth.warmup.singleFailed", {
              defaultValue: "预热 {{name}} 失败：{{error}}",
              name: label,
              error: result.error || t("common.unknown"),
            }),
          );
        }
        return result;
      } catch (error) {
        toast.error(
          t("codexOauth.warmup.singleFailed", {
            defaultValue: "预热 {{name}} 失败：{{error}}",
            name: displayName?.trim() || id,
            error: extractErrorMessage(error) || t("common.unknown"),
          }),
        );
        return null;
      } finally {
        setWarmingAccountIds((prev) => {
          const next = new Set(prev);
          next.delete(id);
          return next;
        });
      }
    },
    [syncQuotaCache, t],
  );

  const warmupAll = useCallback(
    async (force = false): Promise<CodexWarmupBatchResult | null> => {
      if (warmingAll) return null;
      setWarmingAll(true);
      try {
        const batch = await subscriptionApi.warmupAllCodexOauthAccounts(force);
        await syncQuotaCache(batch.results);

        if (batch.total === 0) {
          toast.info(
            t("codexOauth.warmup.noAccounts", {
              defaultValue: "暂无可预热的 ChatGPT 官方账号。",
            }),
          );
        } else if (batch.warmed > 0 && batch.failed === 0) {
          toast.success(
            batch.skipped > 0
              ? t("codexOauth.warmup.batchWarmedAndSkipped", {
                  defaultValue:
                    "预热完成：{{warmed}} 个已起表，{{skipped}} 个已在计时跳过。",
                  warmed: batch.warmed,
                  skipped: batch.skipped,
                })
              : t("codexOauth.warmup.batchWarmed", {
                  defaultValue: "一键预热完成：已预热 {{warmed}} 个官方账号。",
                  warmed: batch.warmed,
                }),
          );
        } else if (batch.warmed === 0 && batch.failed === 0) {
          toast.info(
            t("codexOauth.warmup.batchAllAlreadyWarm", {
              defaultValue:
                "全部 {{count}} 个官方账号均已在计时中，无需重复预热。",
              count: batch.skipped,
            }),
          );
        } else {
          const firstErr = batch.results.find(
            (r) => r.status === "failed",
          )?.error;
          toast.warning(
            t("codexOauth.warmup.batchPartial", {
              defaultValue:
                "预热结束：{{warmed}} 成功，{{skipped}} 跳过，{{failed}} 失败{{detail}}",
              warmed: batch.warmed,
              skipped: batch.skipped,
              failed: batch.failed,
              detail: firstErr ? `（${firstErr}）` : "",
            }),
          );
        }
        return batch;
      } catch (error) {
        toast.error(
          t("codexOauth.warmup.batchFailed", {
            defaultValue: "一键预热失败：{{error}}",
            error: extractErrorMessage(error) || t("common.unknown"),
          }),
        );
        return null;
      } finally {
        setWarmingAll(false);
      }
    },
    [syncQuotaCache, t, warmingAll],
  );

  const isWarmingAccount = useCallback(
    (accountId?: string | null) =>
      warmingAll || (Boolean(accountId) && warmingAccountIds.has(accountId!)),
    [warmingAll, warmingAccountIds],
  );

  return {
    warmingAll,
    warmupAccount,
    warmupAll,
    isWarmingAccount,
  };
}
