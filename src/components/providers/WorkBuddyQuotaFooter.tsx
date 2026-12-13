import { useTranslation } from "react-i18next";
import type { Provider } from "@/types";
import { QuotaLines, useNow } from "@/components/quota/QuotaLines";
import { useQuotaDisplay } from "@/components/quota/useQuotaDisplay";
import { ManualQuotaIdle } from "@/components/SubscriptionQuotaFooter";
import { boundWorkBuddyAccountId } from "./workbuddyOfficial";
import {
  hasPendingCreditExpiry,
  useWorkBuddyAccountQuota,
  workbuddyCardLines,
} from "./workbuddyQuota";

/**
 * WorkBuddy 官方登录卡右侧的额度：绑定账号的积分（剩余 / 总量）。和授权中心那一行共用一份查询；
 * WorkBuddy 没在运行或不是当前账号时显示上次结果和更新时间。
 */
export function WorkBuddyQuotaFooter({ provider }: { provider: Provider }) {
  const { t, i18n } = useTranslation();
  const display = useQuotaDisplay();
  const accountId = boundWorkBuddyAccountId(provider);
  const { data, isFetching, refresh, manualIdle } = useWorkBuddyAccountQuota(
    accountId,
    {
      autoRefresh: true,
    },
  );
  const now = useNow(
    Boolean(
      data?.snapshot &&
        (data.unavailable || hasPendingCreditExpiry(data.snapshot.expiries)),
    ),
  );
  if (!data) {
    return manualIdle ? (
      <ManualQuotaIdle inline loading={isFetching} refetch={refresh} />
    ) : null;
  }
  const lines = workbuddyCardLines(t, data, i18n.language, display, now);
  if (!lines) return null;
  return (
    <QuotaLines
      lines={lines}
      queriedAt={data?.snapshot?.queriedAt ?? null}
      loading={isFetching}
      onRefresh={refresh}
    />
  );
}
