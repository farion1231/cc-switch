import React, { useEffect, useRef } from "react";
import {
  isCancelledError,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import {
  agyAuthStatusQuery,
  syncAgyLoginOnWindowFocus,
  useAgyAccountLastQuota,
  useAgyAccountQuota,
} from "@/lib/query/subscription";
import { isTransientUsageError, KEEP_LAST_GOOD_MS } from "@/lib/query/queries";
import { subscribeWindowFocus } from "@/lib/windowActivity";
import { toast } from "@/lib/toast";
import { extractErrorMessage } from "@/utils/errorUtils";
import {
  quotaFailureReason,
  quotaRows,
  SubscriptionQuotaView,
} from "@/components/SubscriptionQuotaFooter";
import { QuotaBars, QuotaLines } from "@/components/quota/QuotaLines";
import { useQuotaDisplay } from "@/components/quota/useQuotaDisplay";
import type {
  AgyAccountQuota as AgyAccountQuotaResult,
  SubscriptionQuota,
} from "@/types/subscription";

interface AgyAccountQuotaFooterProps {
  accountId: string;
  inline?: boolean;
  /** 是否为当前激活的供应商 */
  isCurrent?: boolean;
  autoQueryInterval?: number;
}

export type AgyReadOnlyReason = "not_current" | "gateway_in_use";

export function agyReadOnlyCopy(t: TFunction, reason: AgyReadOnlyReason) {
  if (reason === "gateway_in_use") {
    return {
      note: t("authCenter.agy.quotaGatewayInUse", {
        defaultValue: "切回官方卡后才能查额度",
      }),
      hint: t("authCenter.agy.quotaRefreshGatewayDisabledHint", {
        defaultValue: "当前使用第三方网关，切回官方卡后才能查最新额度",
      }),
    };
  }
  return {
    note: t("authCenter.agy.quotaNotCurrent", {
      defaultValue: "切到这个号后才能查额度",
    }),
    hint: t("authCenter.agy.quotaRefreshDisabledHint", {
      defaultValue: "切到这个号后才能查最新额度",
    }),
  };
}

export function agyRefreshFailureReason(
  t: TFunction,
  quota: AgyAccountQuotaResult | undefined,
): string | null {
  if (!quota) return null;
  if (quota.credentialStatus === "not_found") {
    return quota.gatewayInUse
      ? null
      : t("authCenter.agy.quotaNotFound", {
          defaultValue: "未检测到 agy 或登录状态已变化，请重试。",
        });
  }
  if (quota.credentialStatus === "parse_error") {
    return quota.error || t("subscription.queryFailed");
  }
  if (!quota.success) {
    return quotaFailureReason(t, quota);
  }
  return null;
}

function renderReadOnlySnapshot(
  t: TFunction,
  locale: string,
  display: ReturnType<typeof useQuotaDisplay>,
  inline: boolean,
  snapshot: SubscriptionQuota | undefined,
  reason: AgyReadOnlyReason,
) {
  const { note, hint } = agyReadOnlyCopy(t, reason);
  const hasRows = Boolean(
    snapshot?.success &&
      quotaRows(t, snapshot, locale, { inline, display }).length > 0,
  );
  if (hasRows && snapshot) {
    return (
      <SubscriptionQuotaView
        quota={snapshot}
        loading={false}
        refreshable={false}
        refreshHint={hint}
        showUpdatedAt={inline}
        hideReset={inline}
        appIdForExpiredHint="agy"
        inline={inline}
        display={display}
      />
    );
  }
  if (inline) {
    return (
      <QuotaLines
        lines={[
          { key: `agy_${reason}`, left: Infinity, tone: "muted", text: note },
        ]}
        queriedAt={null}
        refreshHint={hint}
      />
    );
  }
  return (
    <QuotaBars
      className="mt-3"
      title={t("subscription.title")}
      rows={[]}
      footer={<p className="text-caption text-fg-3">{note}</p>}
    />
  );
}

/**
 * 状态待加载 / 非当前登录号 / 第三方网关启用时的只读视图：纯本地读盘 `last_quota`，不读钥匙串、
 * 不广播伪缓存事件、不提供刷新按钮；卡片保留原生两行档位与多档明细下拉弹窗，并省略行尾重置倒计时
 * （快照时间分别在卡片副标题、明细弹窗标题右侧与悬停提示中展示）。
 * `reason === "pending"` 时无快照返回 null 防闪烁，状态就绪若仍为只读则原地更新、不卸载 DOM。
 */
function ReadOnlyAgyQuotaFooter({
  accountId,
  inline,
  reason,
}: {
  accountId: string;
  inline: boolean;
  reason: AgyReadOnlyReason | "pending";
}) {
  const { t, i18n } = useTranslation();
  const display = useQuotaDisplay();
  const { data: lastQuota, isPending } = useAgyAccountLastQuota(accountId);
  const snapshot = lastQuota?.success ? lastQuota : undefined;
  if (reason === "pending") {
    if (
      !snapshot ||
      quotaRows(t, snapshot, i18n.language, { inline, display }).length === 0
    ) {
      return null;
    }
    return (
      <SubscriptionQuotaView
        quota={snapshot}
        loading={false}
        refreshable={false}
        showUpdatedAt={inline}
        hideReset={inline}
        appIdForExpiredHint="agy"
        inline={inline}
        display={display}
      />
    );
  }
  if (isPending && !snapshot) return null;
  return renderReadOnlySnapshot(
    t,
    i18n.language,
    display,
    inline,
    snapshot,
    reason,
  );
}

function LiveAgyQuotaFooter({
  accountId,
  inline,
  isCurrent,
  autoQueryInterval,
}: {
  accountId: string;
  inline: boolean;
  isCurrent: boolean;
  autoQueryInterval: number;
}) {
  const { t, i18n } = useTranslation();
  const display = useQuotaDisplay();
  const queryClient = useQueryClient();
  const refreshGenerationRef = useRef(0);
  useEffect(() => {
    refreshGenerationRef.current += 1;
    return () => {
      refreshGenerationRef.current += 1;
    };
  }, [accountId]);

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
  const { data: lastQuota, isLoading: lastQuotaLoading } =
    useAgyAccountLastQuota(accountId);

  // 竞态下后端返回 gatewayInUse: true 时，立刻同步账号状态切到只读网关态，不再弹 5 秒 toast
  const gatewayRace = Boolean(quota?.gatewayInUse);
  useEffect(() => {
    if (gatewayRace) {
      void queryClient.invalidateQueries({
        queryKey: agyAuthStatusQuery.queryKey,
      });
    }
  }, [gatewayRace, queryClient]);

  const liveSuccess = quota?.success ? quota : undefined;
  const liveHasRows = Boolean(
    liveSuccess &&
      quotaRows(t, liveSuccess, i18n.language, { inline, display }).length > 0,
  );
  const rawLiveState = queryClient.getQueryState<AgyAccountQuotaResult>([
    "agy_oauth",
    "quota",
    accountId,
  ]);
  const liveGoodAtRef = useRef<{ accountId: string; at: number | null }>({
    accountId,
    at: null,
  });
  if (liveGoodAtRef.current.accountId !== accountId) {
    liveGoodAtRef.current = { accountId, at: null };
  }
  if (!liveHasRows) {
    liveGoodAtRef.current.at = null;
  } else if (rawLiveState?.data?.success) {
    liveGoodAtRef.current.at = rawLiveState.dataUpdatedAt || Date.now();
  }

  const snapshot = lastQuota?.success ? lastQuota : undefined;
  const snapshotHasRows = Boolean(
    snapshot &&
      quotaRows(t, snapshot, i18n.language, { inline, display }).length > 0,
  );

  if (gatewayRace) {
    return renderReadOnlySnapshot(
      t,
      i18n.language,
      display,
      inline,
      liveHasRows ? liveSuccess : snapshot,
      "gateway_in_use",
    );
  }

  const preferSnapshotOverLive =
    snapshotHasRows &&
    snapshot?.queriedAt != null &&
    liveSuccess?.queriedAt != null &&
    snapshot.queriedAt > liveSuccess.queriedAt;

  // 与授权中心一致：优先展示较新的本地/实时成功快照（含手动模式回显、刷新失败保留旧值）；
  // 当前可刷新号无快照且拿到 not_found 时与授权中心一致展示失败与可点 ↻，不把整块额度隐藏掉。
  let displayQuota: SubscriptionQuota | undefined;
  if (liveHasRows && !preferSnapshotOverLive) {
    displayQuota = liveSuccess;
  } else if (snapshotHasRows) {
    displayQuota = snapshot;
  } else if (lastQuotaLoading) {
    displayQuota = undefined;
  } else if (quota?.credentialStatus === "not_found") {
    displayQuota = {
      ...quota,
      credentialStatus: "valid",
      success: false,
      error: t("authCenter.agy.quotaNotFound", {
        defaultValue: "未检测到 agy 或登录状态已变化，请重试。",
      }),
    };
  } else {
    displayQuota = quota;
  }

  const handleRefresh = async () => {
    const targetAccountId = accountId;
    const prevState = queryClient.getQueryState<AgyAccountQuotaResult>([
      "agy_oauth",
      "quota",
      targetAccountId,
    ]);
    const prevDataUpdateCount = prevState?.dataUpdateCount ?? 0;
    const prevErrorUpdateCount = prevState?.errorUpdateCount ?? 0;
    const prevLiveGoodAt =
      liveGoodAtRef.current.accountId === targetAccountId
        ? liveGoodAtRef.current.at
        : null;
    const generation = ++refreshGenerationRef.current;

    const result = await refetch();
    if (refreshGenerationRef.current !== generation) return result;

    const nextState = queryClient.getQueryState<AgyAccountQuotaResult>([
      "agy_oauth",
      "quota",
      targetAccountId,
    ]);
    const settledError =
      (nextState?.errorUpdateCount ?? 0) > prevErrorUpdateCount;
    const settledData = (nextState?.dataUpdateCount ?? 0) > prevDataUpdateCount;
    if (!settledError && !settledData) return result;
    if (settledError && isCancelledError(result.error)) return result;

    if (settledData && result.data?.gatewayInUse) {
      void queryClient.invalidateQueries({
        queryKey: agyAuthStatusQuery.queryKey,
      });
      return result;
    }

    const reason = settledError
      ? extractErrorMessage(result.error) || t("subscription.queryFailed")
      : agyRefreshFailureReason(t, result.data);
    if (!reason) return result;

    const stored = queryClient.getQueryData<SubscriptionQuota | null>([
      "agy_oauth",
      "last_quota",
      targetAccountId,
    ]);
    const hasStoredSnapshot =
      Boolean(stored?.success) &&
      quotaRows(t, stored!, i18n.language, { inline, display }).length > 0;
    const keepsLiveRows =
      prevLiveGoodAt !== null &&
      (settledError ||
        (result.data != null && isTransientUsageError(result.data))) &&
      Date.now() - prevLiveGoodAt < KEEP_LAST_GOOD_MS;

    if (hasStoredSnapshot || keepsLiveRows) {
      toast.error(t("quota.failed", { defaultValue: "额度查询失败" }), {
        description: reason,
      });
      return { ...result, isError: true };
    }
    return result;
  };

  return (
    <SubscriptionQuotaView
      quota={displayQuota}
      loading={loading}
      refetch={handleRefresh}
      idle={manualIdle && !lastQuotaLoading}
      appIdForExpiredHint="agy"
      inline={inline}
      display={display}
    />
  );
}

/**
 * 绑了授权中心账号的 Antigravity 官方卡：与授权中心遵循同一套单活查额度规范。
 * 只有 agy 当前登录号且未开第三方网关时可实时刷新（并优先回显本地快照）；
 * 非当前号或第三方网关启用时纯本地读盘快照，隐藏 ↻ 并保留原生两行档位与多档明细下拉弹窗，
 * 省略行尾倒计时并在副标题、明细弹窗与悬停提示中标出快照时间。
 */
const AgyAccountQuotaFooter: React.FC<AgyAccountQuotaFooterProps> = ({
  accountId,
  inline = false,
  isCurrent = false,
  autoQueryInterval = 0,
}) => {
  const queryClient = useQueryClient();
  // 和授权中心共用同一份账号状态缓存：default_account_id 是当前登录号，gateway_in_use 标识第三方网关是否启用
  const { data: authStatus } = useQuery(agyAuthStatusQuery);
  useEffect(
    () =>
      subscribeWindowFocus(() => void syncAgyLoginOnWindowFocus(queryClient)),
    [queryClient],
  );

  if (authStatus === undefined) {
    return (
      <ReadOnlyAgyQuotaFooter
        accountId={accountId}
        inline={inline}
        reason="pending"
      />
    );
  }

  const isSignedIn = authStatus.default_account_id === accountId;
  const gatewayInUse = authStatus.gateway_in_use === true;
  if (!isSignedIn || gatewayInUse) {
    return (
      <ReadOnlyAgyQuotaFooter
        accountId={accountId}
        inline={inline}
        reason={isSignedIn && gatewayInUse ? "gateway_in_use" : "not_current"}
      />
    );
  }

  return (
    <LiveAgyQuotaFooter
      accountId={accountId}
      inline={inline}
      isCurrent={isCurrent}
      autoQueryInterval={autoQueryInterval}
    />
  );
};

export default AgyAccountQuotaFooter;
