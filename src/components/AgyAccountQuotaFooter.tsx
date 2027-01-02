import React, { useEffect } from "react";
import {
  isCancelledError,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import {
  agyAuthStatusQuery,
  syncAgyLoginOnWindowFocus,
  useAgyAccountQuota,
} from "@/lib/query/subscription";
import { subscribeWindowFocus } from "@/lib/windowActivity";
import { toast } from "@/lib/toast";
import {
  quotaFailureReason,
  SubscriptionQuotaView,
} from "@/components/SubscriptionQuotaFooter";
import { useQuotaDisplay } from "@/components/quota/useQuotaDisplay";

interface AgyAccountQuotaFooterProps {
  accountId: string;
  inline?: boolean;
  /** 是否为当前激活的供应商 */
  isCurrent?: boolean;
  autoQueryInterval?: number;
}

/**
 * 绑了授权中心账号的 Antigravity 官方卡：显示绑定那个号的额度，和授权中心那一行共用同一份查询。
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

  return (
    <SubscriptionQuotaView
      quota={
        notCurrent &&
        quota?.credentialStatus === "not_found" &&
        !quota.credentialMessage &&
        !quota.gatewayInUse
          ? undefined
          : quota
      }
      loading={loading}
      refetch={() => {
        const queryKey = ["agy_oauth", "quota", accountId] as const;
        const prevDataUpdateCount =
          queryClient.getQueryState(queryKey)?.dataUpdateCount ?? 0;
        const result = refetch();
        void result.then(({ data, error, isError }) => {
          if (isError || isCancelledError(error)) return;
          const nextDataUpdateCount =
            queryClient.getQueryState(queryKey)?.dataUpdateCount ?? 0;
          if (nextDataUpdateCount <= prevDataUpdateCount || !data) return;
          if (data.gatewayInUse) {
            toast.info(
              t("authCenter.agy.quotaRefreshGatewayInUse", {
                defaultValue:
                  "Antigravity 现在用的是第三方网关，官方额度要切回官方卡后才能刷新。这里显示的是上次查到的。",
              }),
              { duration: 5000 },
            );
          } else if (
            data.credentialStatus === "not_found" &&
            !data.credentialMessage
          ) {
            toast.error(t("quota.failed", { defaultValue: "额度查询失败" }), {
              description: quotaFailureReason(t, data),
            });
          }
        });
        return result;
      }}
      idle={manualIdle || notCurrent}
      appIdForExpiredHint="agy"
      inline={inline}
      display={display}
    />
  );
};

export default AgyAccountQuotaFooter;
