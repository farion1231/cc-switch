import { useTranslation } from "react-i18next";
import type { Provider } from "@/types";
import { QuotaLines } from "@/components/quota/QuotaLines";
import { useQuotaDisplay } from "@/components/quota/useQuotaDisplay";
import { ManualQuotaIdle } from "@/components/SubscriptionQuotaFooter";
import { boundWorkBuddyAccountId } from "./workbuddyOfficial";
import {
  useWorkBuddyAccountQuota,
  workbuddyCardLines,
  workbuddyRefreshDisabledHint,
  type WorkBuddyUnrefreshableReason,
} from "./workbuddyQuota";

/**
 * WorkBuddy 官方登录卡右侧的额度：绑定账号的积分（剩余 / 总量），与授权中心共用单活查额度规范。
 * 仅当前账号且 WorkBuddy 运行中时可实时刷新（含手动模式回显本地快照）；
 * 非当前账号或未运行时纯本地展示历史快照与更新时间，隐藏 ↻、不触发刷新、不弹 toast。
 */
export function WorkBuddyQuotaFooter({ provider }: { provider: Provider }) {
  const { t, i18n } = useTranslation();
  const display = useQuotaDisplay();
  const accountId = boundWorkBuddyAccountId(provider);
  const query = useWorkBuddyAccountQuota(accountId, {
    autoRefresh: true,
    resolveLiveState: true,
  });
  const { data, isFetching, refresh, manualIdle } = query;
  const inferredReason: WorkBuddyUnrefreshableReason | null =
    query.canLiveRefresh !== undefined
      ? (query.unavailableReason ?? null)
      : (query.unavailableReason ??
        (data?.unavailable === "not_current" ||
        data?.unavailable === "not_running"
          ? data.unavailable
          : null));
  const canLiveRefresh =
    query.canLiveRefresh ??
    (inferredReason === null && (data?.current ?? true));

  if (!data) {
    return canLiveRefresh && manualIdle ? (
      <ManualQuotaIdle inline loading={isFetching} refetch={refresh} />
    ) : null;
  }
  const lines = workbuddyCardLines(t, data, i18n.language, display);
  if (!lines) return null;
  const refreshHint =
    inferredReason &&
    (data.snapshot != null || inferredReason === "not_current")
      ? workbuddyRefreshDisabledHint(t, inferredReason)
      : undefined;
  return (
    <QuotaLines
      lines={lines}
      queriedAt={data?.snapshot?.queriedAt ?? null}
      loading={canLiveRefresh ? isFetching : false}
      onRefresh={canLiveRefresh ? refresh : undefined}
      refreshHint={canLiveRefresh ? undefined : refreshHint}
    />
  );
}
