import { useEffect, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { useNow } from "@/components/quota/QuotaLines";
import { quotaWindowMs } from "@/components/quota/quotaPace";
import {
  parseTimestampMs,
  type QuotaLine,
} from "@/components/quota/quotaRules";
import { Button } from "@/components/ui/button";
import { useMoneyFormat } from "@/hooks/useMoneyFormat";
import { useUsageEventBridge } from "@/hooks/useUsageEventBridge";
import { usageApi } from "@/lib/api/usage";
import { useQuotaPolicy } from "@/lib/query/quotaPolicy";
import { usageKeys } from "@/lib/query/usage";
import { fmtInt, getLocaleFromLanguage, getResolvedLang } from "./format";

export function CodexWindowUsage({
  accountId,
  line,
  onRefresh,
  loading,
}: {
  accountId: string;
  line: QuotaLine;
  onRefresh: () => void;
  loading: boolean;
}) {
  const { t, i18n } = useTranslation();
  const locale = getLocaleFromLanguage(getResolvedLang(i18n));
  const { money } = useMoneyFormat();
  const [scope, setScope] = useState<"account" | "app">("account");
  const { autoAllowed } = useQuotaPolicy();
  const resetMs = parseTimestampMs(line.resetsAt);
  const duration = resetMs === null ? null : quotaWindowMs(line, resetMs);
  const startMs =
    resetMs !== null && duration && duration > 0 ? resetMs - duration : NaN;
  const now = useNow(true);
  const active =
    Number.isFinite(startMs) &&
    startMs <= now &&
    resetMs !== null &&
    now < resetMs;

  // 不把过期快照平移到下一周期。重置后只自动重查一次，未开始或手动模式仍可点刷新。
  const refreshed = useRef<number | null>(null);
  useEffect(() => {
    if (
      autoAllowed &&
      !loading &&
      resetMs !== null &&
      resetMs <= now &&
      refreshed.current !== resetMs
    ) {
      refreshed.current = resetMs;
      onRefresh();
    }
  }, [autoAllowed, loading, now, onRefresh, resetMs]);

  useUsageEventBridge();
  const usage = useQuery({
    queryKey: [
      ...usageKeys.all,
      "codex-cycle",
      scope,
      accountId,
      startMs,
      resetMs,
    ],
    enabled: active,
    queryFn: () => {
      // 日志按整秒存储，查询含两端，重置时刻属于下一个周期。
      const start = Math.ceil(startMs / 1000);
      const end = Math.min(
        Math.floor(Date.now() / 1000),
        Math.ceil(Number(resetMs) / 1000) - 1,
      );
      return scope === "account"
        ? usageApi.getCodexAccountUsage(accountId, start, end)
        : usageApi.getUsageSummary(start, end, "codex");
    },
    refetchOnMount: "always",
    retry: false,
  });

  if (!active) {
    return (
      <div className="flex max-w-[320px] items-center gap-3 text-caption text-fg-2">
        {t("usage.codexCycle.unavailable")}
        <Button
          type="button"
          size="compact"
          variant="neutral"
          onClick={onRefresh}
          disabled={loading}
        >
          {t("common.refresh")}
        </Button>
      </div>
    );
  }

  const data = usage.data;
  const date = new Intl.DateTimeFormat(locale, {
    dateStyle: "short",
    timeStyle: "medium",
  });
  return (
    <div className="w-[310px] max-w-[75vw] space-y-2 text-caption text-fg-2">
      <div className="tabular-nums">
        {date.format(startMs)} → {t("usage.liveEndTimeNow")}
        <div className="text-fg-3">
          {t("usage.codexCycle.reset", { time: date.format(resetMs) })}
        </div>
      </div>
      <div className="flex items-center gap-1">
        {(["account", "app"] as const).map((key) => (
          <Button
            key={key}
            type="button"
            variant={key === scope ? "neutral" : "quiet"}
            size="compact"
            aria-pressed={scope === key}
            onClick={() => setScope(key)}
          >
            {t(
              key === "account"
                ? "usage.codexCycle.account"
                : "usage.codexCycle.app",
            )}
          </Button>
        ))}
      </div>
      <p className="text-fg-3">
        {t(
          scope === "account"
            ? "usage.codexCycle.accountHint"
            : "usage.codexCycle.appHint",
        )}
      </p>
      {usage.isError ? (
        <div role="alert" className="flex items-center justify-between">
          {t("usage.queryFailed")}
          <Button
            type="button"
            size="compact"
            variant="neutral"
            onClick={() => void usage.refetch()}
          >
            {t("common.retry")}
          </Button>
        </div>
      ) : !data ? (
        <p role="status">{t("common.loading")}</p>
      ) : data.totalRequests === 0 ? (
        <p>{t("usage.codexCycle.empty")}</p>
      ) : (
        <dl className="space-y-1 border-t border-border pt-2 tabular-nums">
          <div className="flex items-baseline justify-between gap-2 font-medium text-fg-1">
            <dt>{t("usage.realTotal")}</dt>
            <dd className="text-section">
              {fmtInt(data.realTotalTokens, locale)}
            </dd>
          </div>
          {[
            [t("usage.freshInput"), fmtInt(data.totalInputTokens, locale)],
            [t("usage.outputTokens"), fmtInt(data.totalOutputTokens, locale)],
            [
              t("usage.cacheReadTokens"),
              fmtInt(data.totalCacheReadTokens, locale),
            ],
            [
              t("usage.cacheCreationTokens"),
              fmtInt(data.totalCacheCreationTokens, locale),
            ],
            [t("usage.totalRequests"), fmtInt(data.totalRequests, locale)],
            [t("usage.codexCycle.estimate"), money(data.totalCost, 4)],
          ].map(([label, value]) => (
            <div className="flex justify-between gap-2" key={label}>
              <dt>{label}</dt>
              <dd className="text-fg-1">{value}</dd>
            </div>
          ))}
        </dl>
      )}
    </div>
  );
}
