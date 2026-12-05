import type { Provider } from "@/types";
import type { AppId } from "@/lib/api/types";
import type {
  ProviderQuotaSource,
  QuotaDisplay as QuotaSourceDisplay,
} from "@/lib/api/subscription";
import { QuotaFooterView } from "./QuotaFooter";
import {
  quotaRegistration,
  type QuotaCardArgs,
  type QuotaRegistration,
} from "./quotaRegistry";
import type { QuotaView } from "./quotaView";
import { useQuotaViewContext } from "./useQuotaDisplay";

type StandardRegistration = Extract<QuotaRegistration, { toView: unknown }>;

/** 登记表里走通用画法的条目：查询 → 排版 → 画。`expanded`：卡片展开后的额度条。 */
function RegisteredQuotaFooter({
  entry,
  args,
  expanded,
}: {
  entry: StandardRegistration;
  args: QuotaCardArgs;
  expanded: boolean;
}) {
  const ctx = useQuotaViewContext(expanded ? "expanded" : "card", {
    appId: args.appId,
  });
  const query = entry.useCardQuota(args);
  const view: QuotaView =
    query.data !== undefined
      ? entry.toView(ctx, query.data, args.display as never)
      : query.failure
        ? {
            kind: "failed",
            reason: query.failure,
            title: query.failureTitle,
          }
        : null;
  return (
    <QuotaFooterView
      view={view}
      queriedAt={query.queriedAt}
      loading={query.loading}
      refetch={query.refetch}
      idle={query.data === undefined && !query.failure && query.manualIdle}
      inline={!expanded}
    />
  );
}

interface ProviderQuotaFooterProps {
  appId: AppId;
  provider: Provider;
  /** 后端解析出的额度来源 */
  source: ProviderQuotaSource;
  /** 是否为当前激活的供应商 */
  isCurrent?: boolean;
  /** 画卡片展开后的额度条（多套餐逐条列出），而不是卡片右侧的两行 */
  expanded?: boolean;
}

/**
 * 供应商卡片右侧的额度区（`expanded` 时是卡片展开后的额度条）：按后端下发的展示方式到
 * 登记表里取条目，不认具体是哪家的额度。
 */
export function ProviderQuotaFooter({
  appId,
  provider,
  source,
  isCurrent = false,
  expanded = false,
}: ProviderQuotaFooterProps) {
  const renderAs = (display: QuotaSourceDisplay) => {
    const entry = quotaRegistration(display.kind);
    // 登记表里没有的展示方式：不画额度区，卡片其余部分照常
    if (!entry) return null;
    const args: QuotaCardArgs = {
      appId,
      provider,
      display,
      sourceKey: source.key,
      isCurrent,
      autoQueryMinutes: source.autoQueryMinutes,
    };
    if ("renderCard" in entry) {
      // 自己画的条目只有卡片右侧那一种版面
      return expanded ? null : entry.renderCard(args, renderAs);
    }
    // 换了展示方式就是换了一组 hook：按种类重挂
    return (
      <RegisteredQuotaFooter
        key={display.kind}
        entry={entry}
        args={args}
        expanded={expanded}
      />
    );
  };
  return <>{renderAs(source.display)}</>;
}
