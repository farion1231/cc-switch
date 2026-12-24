import React from "react";
import { useTranslation } from "react-i18next";
import type { ProviderMeta } from "@/types";
import { useRaccoonQuota } from "@/lib/query/subscription";
import { raccoonQuotaState } from "@/components/settings/auth/AccountQuota";
import { ManualQuotaIdle } from "@/components/SubscriptionQuotaFooter";
import { QuotaLines } from "@/components/quota/QuotaLines";
import { failedLines } from "@/components/quota/quotaRules";
import { extractErrorMessage } from "@/utils/errorUtils";

interface RaccoonQuotaFooterProps {
  meta?: ProviderMeta;
  inline?: boolean;
  isCurrent?: boolean;
  autoQueryInterval?: number;
}

/** 小浣熊托管 OAuth 供应商卡右侧的可用积分（按卡上绑定的账号查，未绑定时查默认账号）。 */
const RaccoonQuotaFooter: React.FC<RaccoonQuotaFooterProps> = ({
  meta,
  inline = true,
  isCurrent = false,
  autoQueryInterval = 5,
}) => {
  const { t } = useTranslation();
  const {
    data: quota,
    isFetching: loading,
    isError,
    error,
    refetch,
    manualIdle,
  } = useRaccoonQuota(meta, {
    enabled: true,
    autoQuery: isCurrent && autoQueryInterval > 0,
    autoQueryIntervalMinutes: autoQueryInterval,
  });

  if (!quota && !isError && manualIdle) {
    return (
      <ManualQuotaIdle inline={inline} loading={loading} refetch={refetch} />
    );
  }

  const state =
    isError && !quota
      ? {
          kind: "failed" as const,
          reason: extractErrorMessage(error) || t("subscription.queryFailed"),
        }
      : raccoonQuotaState(t, quota, loading);

  if (!state || state.kind === "loading") return null;
  const lines =
    state.kind === "failed"
      ? failedLines(t, state.reason)
      : state.kind === "note"
        ? [
            {
              key: "raccoon_points",
              left: Infinity,
              tone: "normal" as const,
              text: state.text,
              detail: state.text,
            },
          ]
        : state.rows.map(({ label, line }) => ({
            ...line,
            text: label + " " + line.text,
          }));

  return (
    <QuotaLines
      lines={lines}
      queriedAt={quota?.queriedAt ?? null}
      loading={loading}
      onRefresh={() => void refetch()}
    />
  );
};

export default RaccoonQuotaFooter;
