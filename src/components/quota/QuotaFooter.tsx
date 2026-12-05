import { useTranslation } from "react-i18next";
import { QuotaBars, QuotaLines } from "./QuotaLines";
import { failedLines, type QuotaLine } from "./quotaRules";
import type { QuotaView } from "./quotaView";

/** 「额度只在手动刷新时查询」开着、还没查过时的占位：一句灰字 + 刷新 */
export function ManualQuotaIdle({
  inline,
  loading = false,
  refetch,
}: {
  inline: boolean;
  loading?: boolean;
  refetch: () => unknown;
}) {
  const { t } = useTranslation();
  const text = t("quota.manualIdle");
  if (inline) {
    return (
      <QuotaLines
        lines={[{ key: "idle", left: Infinity, tone: "muted", text }]}
        queriedAt={null}
        loading={loading}
        onRefresh={refetch}
      />
    );
  }
  return (
    <QuotaBars
      className="mt-3"
      title={t("subscription.title")}
      rows={[]}
      loading={loading}
      onRefresh={refetch}
      footer={<p className="text-caption text-fg-3">{text}</p>}
    />
  );
}

interface QuotaFooterViewProps {
  /** 转行函数的结果；null 不显示 */
  view: QuotaView;
  queriedAt?: number | null;
  loading: boolean;
  /** 原样传 refetch：额度列靠它返回的结果判断点击重查的成败 */
  refetch: () => unknown;
  /** 只手动查询、还没查过：写「点刷新查询额度」（首次手动加载期间也保留，让图标转圈） */
  idle?: boolean;
  /** 卡片右侧的两行（默认），还是展开的额度条 */
  inline?: boolean;
}

/**
 * 额度区的通用画法：各种数据形状先由登记表里的转行函数转成 {@link QuotaView}，这里只管
 * 卡片（inline）和展开两种布局，不认具体是哪家的额度。
 */
export function QuotaFooterView({
  view,
  queriedAt,
  loading,
  refetch,
  idle = false,
  inline = true,
}: QuotaFooterViewProps) {
  const { t } = useTranslation();

  if (idle) {
    return (
      <ManualQuotaIdle inline={inline} loading={loading} refetch={refetch} />
    );
  }
  if (!view) return null;

  if (inline) {
    const lines: QuotaLine[] =
      view.kind === "rows"
        ? view.rows.map((row) => row.line)
        : view.kind === "failed"
          ? failedLines(t, view.reason)
          : [{ key: "empty", left: Infinity, tone: "muted", text: view.text }];
    return (
      <QuotaLines
        lines={lines}
        queriedAt={queriedAt}
        loading={loading}
        onRefresh={refetch}
        breakdown={view.kind === "rows" ? view.breakdown : undefined}
      />
    );
  }

  if (view.kind === "failed") {
    return (
      <QuotaBars
        className="mt-3"
        title={view.title ?? t("subscription.title")}
        rows={[]}
        loading={loading}
        onRefresh={refetch}
        footer={
          <p className="text-caption">
            <span className="font-medium text-danger-text">
              {t("quota.failed")}
            </span>{" "}
            <span className="text-fg-3">
              {view.expandedReason ?? view.reason}
            </span>
          </p>
        }
      />
    );
  }
  if (view.kind === "note") {
    return (
      <QuotaBars
        className="mt-3"
        title={t("subscription.title")}
        rows={[]}
        queriedAt={queriedAt}
        loading={loading}
        onRefresh={refetch}
        footer={<p className="text-caption text-fg-3">{view.text}</p>}
      />
    );
  }
  return (
    <QuotaBars
      className="mt-3"
      title={view.title ?? t("subscription.title")}
      rows={view.rows}
      queriedAt={queriedAt}
      loading={loading}
      onRefresh={refetch}
      footer={view.footer}
    />
  );
}
