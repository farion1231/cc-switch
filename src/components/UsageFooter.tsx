import React from "react";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import { type AppId } from "@/lib/api";
import { useUsageQuery } from "@/lib/query/queries";
import { UsageData, Provider } from "@/types";
import {
  collapseInlineGroups,
  tierBreakdown,
  tierLabel,
  tierShortLabel,
} from "@/components/SubscriptionQuotaFooter";
import type { QuotaTier } from "@/types/subscription";
import { QuotaBars, QuotaLines } from "@/components/quota/QuotaLines";
import { qwenError, qwenTiers } from "@/lib/qwenPlan";
import { effectiveCodingPlanProvider } from "@/config/codingPlanProviders";
import { useQuotaDisplay } from "@/components/quota/useQuotaDisplay";
import {
  balanceLine,
  expiredLine,
  failedLines,
  remainingLimitLine,
  tierLine,
  type QuotaDisplay,
  type QuotaLine,
} from "@/components/quota/quotaRules";

interface UsageFooterProps {
  provider: Provider;
  providerId: string;
  appId: AppId;
  usageEnabled: boolean; // 是否启用了用量查询
  inline?: boolean; // 是否内联显示（在按钮左侧）
}

/** UsageData → QuotaTier 转换（Token Plan 使用） */
function toQuotaTier(data: UsageData): QuotaTier {
  const extra = data.extra;
  if (extra && extra.startsWith("{")) {
    try {
      const parsed = JSON.parse(extra);
      return {
        name: data.planName || "",
        utilization: data.used || 0,
        resetsAt: parsed.resetsAt || null,
        paceWindow: data.paceWindow,
        usedValueUsd: parsed.usedValueUsd ?? null,
        maxValueUsd: parsed.maxValueUsd ?? null,
        planLabel: parsed.planLabel ?? null,
      };
    } catch {
      // fall through to plain string
    }
  }
  return {
    name: data.planName || "",
    utilization: data.used || 0,
    resetsAt: extra || null,
    paceWindow: data.paceWindow,
  };
}

/** 脚本用量的一个套餐 → 一行（名字和明细进悬停说明） */
function planLine(
  t: TFunction,
  data: UsageData,
  index: number,
  display: QuotaDisplay,
): QuotaLine | null {
  const key = `${index}-${data.planName ?? ""}`;
  const amount = (value: number) =>
    `${value === -1 ? "∞" : value.toFixed(2)}${data.unit ? ` ${data.unit}` : ""}`;
  const isKeyLimit =
    data.remainingKind === "keyLimit" && data.remaining !== undefined;
  const usedDetail =
    data.used !== undefined ? `${t("usage.used")} ${amount(data.used)}` : "";
  const remainingLimitDetail =
    isKeyLimit && data.remaining !== undefined
      ? t("quota.remainingLimitFull", { value: amount(data.remaining) })
      : "";
  const detail = [
    data.planName,
    data.total !== undefined ? `${t("usage.total")} ${amount(data.total)}` : "",
    usedDetail,
    ...(isKeyLimit ? [remainingLimitDetail] : []),
    data.extra,
  ]
    .filter(Boolean)
    .join(" · ");

  if (data.isValid === false) {
    return expiredLine(t, data.invalidMessage || detail || undefined, key);
  }
  if (data.remaining !== undefined) {
    if (data.remainingKind === "keyLimit") {
      return remainingLimitLine(t, {
        key,
        remaining: data.remaining,
        total: data.total === -1 ? null : data.total,
        used: data.used,
        unit: data.unit,
        detail: detail || undefined,
        display,
      });
    }
    return balanceLine(t, {
      key,
      remaining: data.remaining,
      total: data.total === -1 ? null : data.total,
      unit: data.unit,
      detail: detail || undefined,
    });
  }
  if (data.used !== undefined) {
    return {
      key,
      left: Infinity,
      tone: "plain",
      text: `${t("usage.used")} ${amount(data.used)}`,
      detail: detail || undefined,
    };
  }
  return null;
}

const UsageFooter: React.FC<UsageFooterProps> = ({
  provider,
  providerId,
  appId,
  usageEnabled,
  inline = false,
}) => {
  const { t } = useTranslation();
  const display = useQuotaDisplay();
  const isTokenPlan =
    provider.meta?.usage_script?.templateType === "token_plan";

  const isQwen =
    effectiveCodingPlanProvider(appId, provider) === "qwen_token_plan";

  // 按用户配置自动查询，未启用的供应商也可能在其他客户端产生用量。
  const autoQueryInterval = provider.meta?.usage_script?.autoQueryInterval ?? 0;

  const {
    data: usage,
    isFetching: loading,
    isError,
    lastQueriedAt,
    refetch,
  } = useUsageQuery(providerId, appId, {
    enabled: usageEnabled,
    autoQueryInterval,
  });
  const refresh = () => refetch();

  // 只在启用用量查询且有数据时显示。后端把瞬时传输失败转成了 reject：有缓存
  // 成功值时 react-query 保留 data 照常展示；首次查询就失败则 data 为空——
  // 此时（isError）仍要渲染失败态给出重试入口，否则 footer 整体消失、无从重查。
  if (!usageEnabled || (!usage && !isError)) return null;

  // 错误状态（业务失败，或无缓存成功值的 reject）
  const qwen =
    isQwen && usage?.success ? qwenTiers(usage.data ?? []) : undefined;
  const invalidQwen = qwen?.length === 0;
  if (!usage || !usage.success || invalidQwen) {
    const reason = invalidQwen
      ? qwenError(t, "qwenInvalidResponse")
      : isQwen && (!usage || usage.error?.startsWith("qwen"))
        ? qwenError(t, usage?.error)
        : usage?.error || t("usage.queryFailed");
    if (inline) {
      return (
        <QuotaLines
          lines={failedLines(t, reason)}
          queriedAt={lastQueriedAt}
          loading={loading}
          onRefresh={refresh}
        />
      );
    }
    return (
      <QuotaBars
        className="mt-3"
        title={t("usage.planUsage")}
        rows={[]}
        loading={loading}
        onRefresh={refresh}
        footer={
          <p className="text-caption">
            <span className="font-medium text-danger-text">
              {t("quota.failed")}
            </span>{" "}
            <span className="text-fg-3">{reason}</span>
          </p>
        }
      />
    );
  }

  const usageDataList = usage.data || [];
  if (usageDataList.length === 0) return null;

  // Token Plan：按档写剩余（或已用）百分比。智谱按量账户没有套餐时后端回落成
  // 账户余额（单位是币种不是 %），走下面的余额样式。
  if (qwen || (isTokenPlan && usageDataList.every((d) => d.unit === "%"))) {
    return (
      <TokenPlanQuota
        tiers={qwen ?? usageDataList.map(toQuotaTier)}
        isQwen={isQwen}
        inline={inline}
        queriedAt={lastQueriedAt}
        loading={loading}
        onRefresh={refresh}
      />
    );
  }

  const lines = usageDataList
    .map((data, index) => planLine(t, data, index, display))
    .filter((line): line is QuotaLine => line !== null);
  if (lines.length === 0) return null;

  if (inline) {
    return (
      <QuotaLines
        lines={lines}
        queriedAt={lastQueriedAt}
        loading={loading}
        onRefresh={refresh}
      />
    );
  }

  return (
    <QuotaBars
      className="mt-3"
      title={t("usage.planUsage")}
      rows={usageDataList.flatMap((data, index) => {
        const line = planLine(t, data, index, display);
        return line
          ? [
              {
                label: data.planName || "—",
                line: { ...line, value: line.text },
                note: data.extra,
              },
            ]
          : [];
      })}
      queriedAt={lastQueriedAt}
      loading={loading}
      onRefresh={refresh}
    />
  );
};

export function TokenPlanQuota({
  tiers,
  isQwen = false,
  inline = false,
  queriedAt,
  loading,
  onRefresh,
}: {
  tiers: QuotaTier[];
  isQwen?: boolean;
  inline?: boolean;
  queriedAt?: number | null;
  loading?: boolean;
  onRefresh?: () => unknown;
}) {
  const { t, i18n } = useTranslation();
  const display = useQuotaDisplay();
  const planLabel = tiers[0]?.planLabel;
  const visibleTiers = inline ? collapseInlineGroups(tiers) : tiers;
  const rows = visibleTiers.map((tier, index) => {
    const label = tierLabel(t, tier.name, inline);
    const line = tierLine(t, tier, label, {
      short: tierShortLabel(t, tier.name, inline),
      display,
      fractional: isQwen,
    });
    const reset =
      isQwen && tier.resetsAt
        ? new Date(tier.resetsAt).toLocaleString(i18n.language, {
            hour12: false,
          })
        : null;
    return {
      label,
      line: {
        ...line,
        key: `${index}-${tier.name}`,
        detail: [
          planLabel,
          line.detail,
          reset && `${t("usageScript.resetDate")} ${reset}`,
        ]
          .filter(Boolean)
          .join(" · "),
      },
    };
  });
  return inline ? (
    <QuotaLines
      lines={rows.map((row) => row.line)}
      queriedAt={queriedAt}
      loading={loading}
      onRefresh={onRefresh}
      breakdown={
        tierBreakdown(t, tiers, display, {
          queriedAt,
        }) ?? undefined
      }
    />
  ) : (
    <QuotaBars
      className="mt-3"
      title={planLabel || t("usage.planUsage")}
      rows={rows}
      queriedAt={queriedAt}
      loading={loading}
      onRefresh={onRefresh}
    />
  );
}

export default UsageFooter;
