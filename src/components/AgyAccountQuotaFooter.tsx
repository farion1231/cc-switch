import React, { useEffect } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import {
  agyAuthStatusQuery,
  syncAgyLoginOnWindowFocus,
  useAgyAccountLastQuota,
  useAgyAccountQuota,
} from "@/lib/query/subscription";
import { subscribeWindowFocus } from "@/lib/windowActivity";
import { toast } from "@/lib/toast";
import { SubscriptionQuotaView } from "@/components/SubscriptionQuotaFooter";
import { useQuotaDisplay } from "@/components/quota/useQuotaDisplay";
import { formatRelativeTime } from "@/components/quota/quotaRules";

interface AgyAccountQuotaFooterProps {
  accountId: string;
  inline?: boolean;
  /** 是否为当前激活的供应商 */
  isCurrent?: boolean;
  autoQueryInterval?: number;
}

/**
 * 绑了授权中心账号的 Antigravity 官方卡：显示绑定那个号的额度，和授权中心那一行共用同一份查询。
 * 这个号不是 agy 现在登着的号时，显示切走前最后一次查到的（没有就不显示）；这时点刷新只会
 * 读回同一份旧结果，另外提示只能查 agy 当前登着的号（和授权中心那一行同一句）。
 */
const AgyAccountQuotaFooter: React.FC<AgyAccountQuotaFooterProps> = ({
  accountId,
  inline = false,
  isCurrent = false,
  autoQueryInterval = 5,
}) => {
  const { t } = useTranslation();
  const display = useQuotaDisplay();
  const queryClient = useQueryClient();
  // 和授权中心共用同一份账号状态缓存：default_account_id 就是 agy 现在登着的号
  const { data: authStatus } = useQuery(agyAuthStatusQuery);
  useEffect(
    () =>
      subscribeWindowFocus(() => void syncAgyLoginOnWindowFocus(queryClient)),
    [queryClient],
  );
  const notCurrent =
    authStatus != null && authStatus.default_account_id !== accountId;
  const {
    data: quota,
    isFetching: loading,
    refetch,
    manualIdle,
  } = useAgyAccountQuota(accountId, {
    enabled: true,
    autoQuery: isCurrent && autoQueryInterval > 0,
    autoQueryIntervalMinutes: autoQueryInterval,
  });

  // 只在首次等待官方结果时回显同一账号的本地记录，不写入实时查询，也不遮住失败状态。
  const waiting = inline && loading && !quota;
  const { data: saved } = useAgyAccountLastQuota(accountId, waiting);
  const preview =
    waiting && saved?.success && saved.tiers.length && saved.queriedAt
      ? saved
      : undefined;

  const view = (
    <SubscriptionQuotaView
      quota={quota ?? preview}
      loading={loading}
      refetch={() => {
        // 手动查询模式下第一次点仍要读回切走前的结果，所以照常查、原样返回（额度列靠它判断成败），只是另外说明
        const result = refetch();
        if (notCurrent) {
          toast.info(
            t("authCenter.agy.quotaRefreshNotCurrent", {
              defaultValue:
                "agy 只能查当前登着的号的额度，这里显示的是切走前最后一次查到的。切到这个号后再刷新。",
            }),
            { duration: 5000 },
          );
        } else {
          // 网关在用时同样只读回快照（和授权中心那一行同一句）
          void result.then(({ data }) => {
            if (data?.gatewayInUse) {
              toast.info(
                t("authCenter.agy.quotaRefreshGatewayInUse", {
                  defaultValue:
                    "Antigravity 现在用的是第三方网关，官方额度要切回官方卡后才能刷新。这里显示的是上次查到的。",
                }),
                { duration: 5000 },
              );
            }
          });
        }
        return result;
      }}
      idle={manualIdle}
      appIdForExpiredHint="agy"
      inline={inline}
      display={display}
    />
  );

  if (!preview?.queriedAt) return view;
  return (
    <div>
      {view}
      <div role="status" className="text-caption text-fg-3">
        {t("quota.updatedAt", {
          time: formatRelativeTime(preview.queriedAt, Date.now(), t),
        })}
      </div>
    </div>
  );
};

export default AgyAccountQuotaFooter;
