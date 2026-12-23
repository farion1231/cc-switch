import { useCallback, useEffect, useRef, useSyncExternalStore } from "react";
import {
  hashKey,
  isCancelledError,
  useQueryClient,
} from "@tanstack/react-query";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import type { ManagedAuthStatus } from "@/lib/api/auth";
import { isTransientUsageError, KEEP_LAST_GOOD_MS } from "@/lib/query/queries";
import { useQuotaPolicy } from "@/lib/query/quotaPolicy";
import {
  agyAuthStatusQuery,
  isAgyGatewayRace,
  useAgyAccountLastQuota,
  useAgyAccountQuota,
} from "@/lib/query/subscription";
import { toast } from "@/lib/toast";
import { extractErrorMessage } from "@/utils/errorUtils";
import {
  quotaFailureReason,
  quotaRows,
} from "@/components/SubscriptionQuotaFooter";
import type { QuotaDisplay } from "@/components/quota/quotaRules";
import type {
  AgyAccountQuota as AgyAccountQuotaResult,
  SubscriptionQuota,
} from "@/types/subscription";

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

function hasUsableQuotaRows(
  t: TFunction,
  quota: SubscriptionQuota | null | undefined,
  locale: string,
  options: { inline: boolean; display: QuotaDisplay },
): quota is SubscriptionQuota {
  if (!quota?.success) return false;
  if (
    quota.credentialStatus === "not_found" ||
    quota.credentialStatus === "parse_error"
  ) {
    return false;
  }
  return quotaRows(t, quota, locale, options).length > 0;
}

const AGY_AUTH_STATUS_QUERY_HASH = hashKey(agyAuthStatusQuery.queryKey);

export interface UseAgyLiveAccountQuotaOptions {
  accountId: string;
  display: QuotaDisplay;
  inline?: boolean;
  autoQuery?: boolean;
  autoQueryIntervalMinutes?: number;
  /** 自动模式下实时查询失败时是否继续保留旧快照（授权中心显示更新时间，保留快照；供应商卡片直接透出失败）。 */
  keepSnapshotOnAutoFailure?: boolean;
}

/**
 * Antigravity 当前可实时刷新账号的共享状态机（供应商卡片 `LiveAgyQuotaFooter` 与授权中心
 * `CurrentAgyAccountQuota` 共用）：
 * - 同时订阅实时查询 `["agy_oauth", "quota", accountId]` 与纯本地读盘 `last_quota`，按 `queriedAt`
 *   优先展示较新的有效快照（手动模式回显、自动模式加载占位；是否以旧快照掩盖自动查询失败由调用方控制）；
 * - 检测竞态 `gatewayInUse: true` 并结合 `agyAuthStatusQuery` 时间戳避免手动模式下被旧缓存锁死；
 * - 统一处理并发代次取消、失败 toast 提示以及卡片 `isError: true` 回传。
 */
export function useAgyLiveAccountQuota({
  accountId,
  display,
  inline = false,
  autoQuery = false,
  autoQueryIntervalMinutes,
  keepSnapshotOnAutoFailure = true,
}: UseAgyLiveAccountQuotaOptions) {
  const { t, i18n } = useTranslation();
  const queryClient = useQueryClient();
  const policy = useQuotaPolicy();
  const refreshGenerationRef = useRef(0);

  useEffect(() => {
    refreshGenerationRef.current += 1;
    return () => {
      refreshGenerationRef.current += 1;
    };
  }, [accountId]);

  const {
    data: rawQuota,
    isError: liveIsError,
    error: liveError,
    isFetching: loading,
    refetch,
    manualIdle: rawManualIdle,
  } = useAgyAccountQuota(accountId, {
    enabled: true,
    autoQuery,
    ...(autoQueryIntervalMinutes !== undefined
      ? { autoQueryIntervalMinutes }
      : {}),
  });
  const effectiveRawQuota: AgyAccountQuotaResult | undefined =
    liveIsError && rawQuota && !rawQuota.success
      ? {
          ...rawQuota,
          credentialStatus: "valid",
          success: false,
          gatewayInUse: false,
          error: extractErrorMessage(liveError) || null,
        }
      : rawQuota;
  const { data: lastQuota, isLoading: lastQuotaLoading } =
    useAgyAccountLastQuota(accountId);

  // 只监听 agyAuthStatusQuery 的数据更新/移除（过滤 observerAdded 等渲染期事件，避免触发跨组件 setState 警告）
  const subscribeAuthStatus = useCallback(
    (onStoreChange: () => void) =>
      queryClient.getQueryCache().subscribe((event) => {
        if (
          (event.type === "updated" || event.type === "removed") &&
          event.query.queryHash === AGY_AUTH_STATUS_QUERY_HASH
        ) {
          onStoreChange();
        }
      }),
    [queryClient],
  );
  const authStatusStamp = useSyncExternalStore(subscribeAuthStatus, () => {
    const state = queryClient.getQueryState<ManagedAuthStatus>(
      agyAuthStatusQuery.queryKey,
    );
    return `${state?.dataUpdatedAt ?? 0}:${state?.dataUpdateCount ?? 0}:${String(state?.data?.gateway_in_use ?? "")}`;
  });
  void authStatusStamp;

  const autoResetGuardRef = useRef<{ accountId: string; exhausted: boolean }>({
    accountId,
    exhausted: false,
  });
  if (autoResetGuardRef.current.accountId !== accountId) {
    autoResetGuardRef.current = { accountId, exhausted: false };
  }
  if (effectiveRawQuota && !effectiveRawQuota.gatewayInUse) {
    autoResetGuardRef.current.exhausted = false;
  }

  const gatewayRace = isAgyGatewayRace(
    queryClient,
    accountId,
    effectiveRawQuota,
  );
  const staleGatewayQuota =
    Boolean(effectiveRawQuota?.gatewayInUse) && !gatewayRace;

  useEffect(() => {
    if (!gatewayRace) return;
    const statusState = queryClient.getQueryState<ManagedAuthStatus>(
      agyAuthStatusQuery.queryKey,
    );
    if (statusState?.data?.gateway_in_use === true) return;
    if (!policy.manualOnly && autoResetGuardRef.current.exhausted) return;
    const prevStatusUpdateCount = statusState?.dataUpdateCount ?? 0;
    const raceQuotaUpdateCount =
      queryClient.getQueryState<AgyAccountQuotaResult>([
        "agy_oauth",
        "quota",
        accountId,
      ])?.dataUpdateCount ?? 0;
    let cancelled = false;
    void queryClient
      .invalidateQueries({
        queryKey: agyAuthStatusQuery.queryKey,
      })
      .then(() => {
        if (cancelled) return;
        const latestStatus = queryClient.getQueryState<ManagedAuthStatus>(
          agyAuthStatusQuery.queryKey,
        );
        if (
          !latestStatus ||
          latestStatus.status !== "success" ||
          latestStatus.isInvalidated ||
          latestStatus.dataUpdateCount <= prevStatusUpdateCount ||
          latestStatus.data?.gateway_in_use !== false
        ) {
          return;
        }
        if (!policy.manualOnly) {
          autoResetGuardRef.current.exhausted = true;
        }
        const latestQuota = queryClient.getQueryState<AgyAccountQuotaResult>([
          "agy_oauth",
          "quota",
          accountId,
        ]);
        if (
          latestQuota?.data?.gatewayInUse &&
          latestQuota.dataUpdateCount === raceQuotaUpdateCount
        ) {
          void queryClient.resetQueries({
            queryKey: ["agy_oauth", "quota", accountId],
            exact: true,
          });
        }
      });
    return () => {
      cancelled = true;
    };
  }, [gatewayRace, queryClient, accountId, policy.manualOnly]);

  useEffect(() => {
    if (!staleGatewayQuota) return;
    if (!policy.manualOnly) {
      if (autoResetGuardRef.current.exhausted) return;
      autoResetGuardRef.current.exhausted = true;
    }
    const query = queryClient.getQueryCache().find({
      queryKey: ["agy_oauth", "quota", accountId],
      exact: true,
    });
    if (
      (query?.state.data as AgyAccountQuotaResult | undefined)?.gatewayInUse
    ) {
      void queryClient.resetQueries({
        queryKey: ["agy_oauth", "quota", accountId],
        exact: true,
      });
    }
  }, [staleGatewayQuota, queryClient, accountId, policy.manualOnly]);

  const quota =
    staleGatewayQuota && policy.manualOnly ? undefined : effectiveRawQuota;
  const rowOptions = { inline, display };

  const liveSuccess = hasUsableQuotaRows(t, quota, i18n.language, rowOptions)
    ? quota
    : undefined;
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
  if (!liveSuccess) {
    liveGoodAtRef.current.at = null;
  } else if (rawLiveState?.data?.success && !rawLiveState.data.gatewayInUse) {
    liveGoodAtRef.current.at = rawLiveState.dataUpdatedAt || Date.now();
  }

  const snapshot = hasUsableQuotaRows(t, lastQuota, i18n.language, rowOptions)
    ? lastQuota
    : undefined;

  const preferSnapshotOverLive =
    Boolean(snapshot) &&
    snapshot?.queriedAt != null &&
    liveSuccess?.queriedAt != null &&
    snapshot.queriedAt > liveSuccess.queriedAt;

  const preferredRowsQuota =
    liveSuccess && !preferSnapshotOverLive ? liveSuccess : snapshot;

  const autoFailed =
    policy.autoAllowed &&
    quota != null &&
    !quota.success &&
    !quota.gatewayInUse;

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
      return { ...result, isError: true };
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
    const hasStoredSnapshot = hasUsableQuotaRows(
      t,
      stored,
      i18n.language,
      rowOptions,
    );
    const keepsLiveRows =
      prevLiveGoodAt !== null &&
      (settledError ||
        (result.data != null && isTransientUsageError(result.data))) &&
      Date.now() - prevLiveGoodAt < KEEP_LAST_GOOD_MS;
    const keepsStoredSnapshot =
      hasStoredSnapshot && (!policy.autoAllowed || keepSnapshotOnAutoFailure);

    if (keepsStoredSnapshot || keepsLiveRows) {
      toast.error(t("quota.failed", { defaultValue: "额度查询失败" }), {
        description: reason,
      });
      return { ...result, isError: true };
    }
    return result;
  };

  return {
    quota,
    lastQuotaLoading,
    loading,
    gatewayRace,
    preferredRowsQuota,
    autoFailed,
    idle:
      (rawManualIdle || (staleGatewayQuota && policy.manualOnly)) &&
      !lastQuotaLoading,
    handleRefresh,
  };
}
