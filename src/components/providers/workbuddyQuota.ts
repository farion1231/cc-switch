import { useCallback, useEffect, useRef, useSyncExternalStore } from "react";
import type { TFunction } from "i18next";
import {
  notifyManager,
  useQuery,
  useQueryClient,
  type QueryClient,
} from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { authApi } from "@/lib/api";
import { toast } from "@/lib/toast";
import type {
  ManagedAuthStatus,
  WorkBuddyCreditExpiry,
  WorkBuddyEdition,
  WorkBuddyLiveState,
  WorkBuddyQuota,
  WorkBuddyQuotaSnapshot,
} from "@/lib/api/auth";
import { WORKBUDDY_ACCOUNT_AUTH_PROVIDER } from "@/config/workbuddyOfficialMeta";
import { useWorkBuddyEdition } from "@/hooks/useWorkBuddyEdition";
import { isManualIdle, useQuotaPolicy } from "@/lib/query/quotaPolicy";
import { extractErrorMessage } from "@/utils/errorUtils";
import {
  WORKBUDDY_LIVE_KEY,
  WORKBUDDY_STATUS_KEY,
  workbuddyAccountIdEdition,
  workbuddyLiveKey,
  workbuddyStatusKey,
} from "./workbuddyOfficial";
import {
  buildCreditExpiryLine,
  buildCreditExpiryOrStaleLine,
  failedLines,
  formatCompactCredits,
  hasPendingCreditExpiries,
  toneForLeft,
  type QuotaDisplay,
  type QuotaLine,
} from "@/components/quota/quotaRules";

export const WORKBUDDY_QUOTA_KEY = ["workbuddy-account-quota"] as const;
export const WORKBUDDY_LAST_QUOTA_KEY = [
  "workbuddy-account-last-quota",
] as const;

const REFETCH_INTERVAL = 5 * 60 * 1000;

const WORKBUDDY_RACE_UNAVAILABLE = new Set(["not_running", "not_current"]);
const WORKBUDDY_RESETTABLE_UNAVAILABLE = new Set([
  "not_running",
  "not_current",
  "not_signed_in",
]);

/**
 * 判断结果是否属于本地运行/当前账号态与 WBIPC 间的竞态（`not_running` / `not_current`，
 * 或明确标记 `current: false` 的 `not_signed_in`）。
 * 注意：当前号因 401/403 返回 `{ current: true, unavailable: "not_signed_in" }` 时本地登录文件
 * 仍是该号，不属于 `not_current` 竞态，不能把 `↻` 锁死为非当前号或清空旧快照的陈旧提示。
 */
function isWorkBuddyRaceUnavailable(
  quota: WorkBuddyQuota | null | undefined,
): boolean {
  const unavailable = quota?.unavailable;
  if (!unavailable) return false;
  if (WORKBUDDY_RACE_UNAVAILABLE.has(unavailable)) return true;
  return unavailable === "not_signed_in" && quota.current === false;
}

let workbuddyForceRefreshEpoch = 0;

/** 授权中心「全部刷新」时调用：让下一次 WorkBuddy 额度重查同样跳过后端 5 分钟缓存。 */
export function markWorkBuddyQuotaForceRefresh() {
  workbuddyForceRefreshEpoch += 1;
}

/**
 * 清理 WorkBuddy live 额度缓存中因竞态留下的不可用结果（`not_running` / `not_current` / `not_signed_in`），
 * 避免手动查询模式下（`enabled: false`）仅 `invalidateQueries` 不清旧 `state.data` 导致永久锁死在只读态。
 */
export function invalidateWorkBuddyQuotaCaches(queryClient: QueryClient) {
  notifyManager.batch(() => {
    const queries = queryClient.getQueryCache().findAll({
      queryKey: WORKBUDDY_QUOTA_KEY,
      predicate: (query) => {
        const unavailable = (query.state.data as WorkBuddyQuota | undefined)
          ?.unavailable;
        return Boolean(
          unavailable && WORKBUDDY_RESETTABLE_UNAVAILABLE.has(unavailable),
        );
      },
    });
    for (const query of queries) {
      query.reset();
    }
  });
  return queryClient.invalidateQueries({ queryKey: WORKBUDDY_QUOTA_KEY });
}

/** 从 WorkBuddy live 额度结果或纯本地快照中提取套餐名。 */
export function pickWorkBuddyQuotaPlan(
  data: unknown,
): string | null | undefined {
  if (!data || typeof data !== "object") return undefined;
  const carrier = data as {
    snapshot?: { planName?: string | null } | null;
    planName?: string | null;
  };
  return carrier.snapshot ? carrier.snapshot.planName : carrier.planName;
}

export type WorkBuddyUnrefreshableReason = "not_current" | "not_running";

export interface UseWorkBuddyAccountQuotaOptions {
  autoRefresh?: boolean;
  /** 已知是否为当前账号（授权中心可直接传入） */
  isCurrent?: boolean;
  /** 已知 WorkBuddy 是否在运行（授权中心可直接传入） */
  isRunning?: boolean;
  /** 卡片场景自动订阅共享的 workbuddyStatusKey / workbuddyLiveKey 判定是否可实时刷新 */
  resolveLiveState?: boolean;
}

function pickNewerSnapshot(
  a: WorkBuddyQuotaSnapshot | null | undefined,
  b: WorkBuddyQuotaSnapshot | null | undefined,
): WorkBuddyQuotaSnapshot | null {
  if (!a) return b ?? null;
  if (!b) return a;
  return b.queriedAt > a.queriedAt ? b : a;
}

function getWorkBuddyLiveState(
  queryClient: QueryClient,
  edition: WorkBuddyEdition,
) {
  const scoped = queryClient.getQueryState<WorkBuddyLiveState>(
    workbuddyLiveKey(edition),
  );
  return scoped?.data !== undefined
    ? scoped
    : queryClient.getQueryState<WorkBuddyLiveState>(WORKBUDDY_LIVE_KEY);
}

function getWorkBuddyStatusState(
  queryClient: QueryClient,
  edition: WorkBuddyEdition,
) {
  const scoped = queryClient.getQueryState<ManagedAuthStatus>(
    workbuddyStatusKey(edition),
  );
  return scoped?.data !== undefined
    ? scoped
    : queryClient.getQueryState<ManagedAuthStatus>(WORKBUDDY_STATUS_KEY);
}

/**
 * 判断 WorkBuddy live 缓存里的竞态 `unavailable`（`not_running` / `not_current` / 非当前号 `not_signed_in`）
 * 是否仍生效；若共享运行/登录状态在更晚时间戳已恢复为运行中或当前账号，或更新的查询已报错，则不再把旧竞态视为锁死。
 */
export function resolveWorkBuddyRaceReason(
  queryClient: QueryClient,
  accountId: string,
  quota?: WorkBuddyQuota | null,
): WorkBuddyUnrefreshableReason | null {
  const quotaState = queryClient.getQueryState<WorkBuddyQuota>([
    ...WORKBUDDY_QUOTA_KEY,
    accountId,
  ]);
  if (
    quota === undefined &&
    quotaState?.status === "error" &&
    (quotaState.errorUpdatedAt ?? 0) >= (quotaState.dataUpdatedAt ?? 0)
  ) {
    return null;
  }
  const effectiveQuota = quota ?? quotaState?.data;
  if (!isWorkBuddyRaceUnavailable(effectiveQuota)) {
    return null;
  }
  const unavailable = effectiveQuota!.unavailable;
  const quotaUpdatedAt = quotaState?.dataUpdatedAt ?? 0;
  const edition = workbuddyAccountIdEdition(accountId);

  if (unavailable === "not_running") {
    const liveState = getWorkBuddyLiveState(queryClient, edition);
    if (
      liveState?.data?.running === true &&
      liveState.dataUpdatedAt > quotaUpdatedAt
    ) {
      return null;
    }
    return "not_running";
  }

  const statusState = getWorkBuddyStatusState(queryClient, edition);
  if (
    statusState?.data?.default_account_id === accountId &&
    statusState.dataUpdatedAt > quotaUpdatedAt
  ) {
    return null;
  }
  return "not_current";
}

/**
 * 只读本地账号表保存的 WorkBuddy 上次额度快照（不探进程、不连 WBIPC），
 * 供授权中心与卡片回显历史快照（含手动模式、非当前号或未运行时）。
 */
export function useWorkBuddyAccountLastQuota(
  accountId: string | null,
  enabled = true,
) {
  return useQuery<WorkBuddyQuotaSnapshot | null>({
    queryKey: [...WORKBUDDY_LAST_QUOTA_KEY, accountId],
    queryFn: () =>
      typeof authApi.workbuddyAccountLastQuota === "function"
        ? authApi.workbuddyAccountLastQuota(accountId!)
        : Promise.resolve(null),
    enabled: Boolean(accountId) && enabled,
    staleTime: 0,
    refetchOnWindowFocus: false,
    retry: false,
  });
}

/** 不可实时刷新时的悬停提示文案（授权中心禁用 ↻ 与卡片悬停共用）。 */
export function workbuddyRefreshDisabledHint(
  t: TFunction,
  reason: WorkBuddyUnrefreshableReason,
): string {
  return reason === "not_current"
    ? t("workbuddy.quota.refreshNotCurrentHint", {
        defaultValue: "切到这个号后才能查最新额度",
      })
    : t("workbuddy.quota.refreshNotRunningHint", {
        defaultValue: "打开 WorkBuddy 后才能查最新额度",
      });
}

/**
 * WorkBuddy 账号的套餐与积分（与 Antigravity 共用同一套单活账号查额度规范）：
 * - 始终纯本地读取 `last_quota` 回显已有历史快照（含手动模式、非当前号或未运行时）；
 * - 仅当前登录号且 WorkBuddy 运行中时才允许实时查询 `workbuddy_account_quota` 与点击刷新；
 * - 非当前号或未运行时禁用刷新、不发 WBIPC、不弹 toast。
 */
export function useWorkBuddyAccountQuota(
  accountId: string | null,
  options: UseWorkBuddyAccountQuotaOptions = {},
) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const force = useRef(false);
  const seenForceEpoch = useRef(workbuddyForceRefreshEpoch);
  const policy = useQuotaPolicy();
  const autoAllowed = policy.autoAllowed;

  const resolveLive = options.resolveLiveState === true;
  const selectedEdition = useWorkBuddyEdition();
  const boundEdition = accountId ? workbuddyAccountIdEdition(accountId) : null;
  const otherEdition = Boolean(
    resolveLive &&
      boundEdition &&
      selectedEdition &&
      boundEdition !== selectedEdition,
  );
  const liveStateEnabled =
    resolveLive &&
    Boolean(accountId) &&
    Boolean(selectedEdition) &&
    !otherEdition;

  const statusQuery = useQuery({
    queryKey: workbuddyStatusKey(selectedEdition),
    queryFn: () => authApi.authGetStatus(WORKBUDDY_ACCOUNT_AUTH_PROVIDER),
    enabled: liveStateEnabled,
    staleTime: 30_000,
  });
  const liveStateQuery = useQuery({
    queryKey: workbuddyLiveKey(selectedEdition),
    queryFn: authApi.workbuddyAccountLiveState,
    enabled: liveStateEnabled,
    refetchInterval: liveStateEnabled ? 5_000 : false,
  });

  // 只监听共享 live / status 缓存的数据更新/移除（过滤 observerAdded 等渲染期事件，避免触发跨组件 setState 警告）
  const subscribeCache = useCallback(
    (onStoreChange: () => void) =>
      queryClient.getQueryCache().subscribe((event) => {
        if (event.type !== "updated" && event.type !== "removed") return;
        const [head, second] = event.query.queryKey;
        if (
          head === WORKBUDDY_LIVE_KEY[0] ||
          (head === WORKBUDDY_STATUS_KEY[0] &&
            second === WORKBUDDY_STATUS_KEY[1])
        ) {
          onStoreChange();
        }
      }),
    [queryClient],
  );
  const sharedStateStamp = useSyncExternalStore(subscribeCache, () => {
    if (!accountId) return "";
    const edition = workbuddyAccountIdEdition(accountId);
    const liveState = getWorkBuddyLiveState(queryClient, edition);
    const statusState = getWorkBuddyStatusState(queryClient, edition);
    return `${liveState?.dataUpdatedAt ?? 0}:${liveState?.dataUpdateCount ?? 0}:${String(liveState?.data?.running ?? "")}:${statusState?.dataUpdatedAt ?? 0}:${statusState?.dataUpdateCount ?? 0}:${String(statusState?.data?.default_account_id ?? "")}`;
  });
  void sharedStateStamp;

  const resolvedCurrent = resolveLive
    ? otherEdition
      ? false
      : statusQuery.data !== undefined
        ? statusQuery.data.default_account_id === accountId
        : undefined
    : options.isCurrent;
  const resolvedRunning = resolveLive
    ? otherEdition
      ? false
      : liveStateQuery.data !== undefined
        ? liveStateQuery.data.running
        : undefined
    : options.isRunning;

  let canLiveRefresh: boolean;
  let liveStatePending = false;
  let unavailableReason: WorkBuddyUnrefreshableReason | null = null;
  if (resolvedCurrent === false) {
    canLiveRefresh = false;
    unavailableReason = "not_current";
  } else if (resolvedRunning === false) {
    canLiveRefresh = false;
    unavailableReason = "not_running";
  } else if (resolvedCurrent === true && resolvedRunning === true) {
    canLiveRefresh = true;
  } else if (
    !resolveLive &&
    options.isCurrent === undefined &&
    options.isRunning === undefined
  ) {
    canLiveRefresh = true;
  } else {
    canLiveRefresh = false;
    liveStatePending = true;
  }

  const cachedRaceReason =
    canLiveRefresh && accountId
      ? resolveWorkBuddyRaceReason(queryClient, accountId)
      : null;
  const metaRefreshable = canLiveRefresh && cachedRaceReason === null;

  const lastQuotaQuery = useWorkBuddyAccountLastQuota(accountId);
  const query = useQuery<WorkBuddyQuota>({
    queryKey: [...WORKBUDDY_QUOTA_KEY, accountId],
    queryFn: async ({ signal }) => {
      const skipCache =
        force.current || seenForceEpoch.current !== workbuddyForceRefreshEpoch;
      force.current = false;
      seenForceEpoch.current = workbuddyForceRefreshEpoch;
      const quota = await authApi.workbuddyAccountQuota(accountId!, skipCache);
      if (quota.snapshot && !signal.aborted) {
        const currentStored =
          queryClient.getQueryData<WorkBuddyQuotaSnapshot | null>([
            ...WORKBUDDY_LAST_QUOTA_KEY,
            accountId,
          ]);
        if (
          !currentStored ||
          quota.snapshot.queriedAt >= currentStored.queriedAt
        ) {
          await queryClient.cancelQueries({
            queryKey: [...WORKBUDDY_LAST_QUOTA_KEY, accountId],
          });
          if (!signal.aborted) {
            queryClient.setQueryData<WorkBuddyQuotaSnapshot | null>(
              [...WORKBUDDY_LAST_QUOTA_KEY, accountId],
              (previous) =>
                previous && previous.queriedAt > quota.snapshot!.queriedAt
                  ? previous
                  : quota.snapshot!,
            );
          }
        }
      }
      return quota;
    },
    enabled: autoAllowed && Boolean(accountId) && canLiveRefresh,
    staleTime: ({ state }) => {
      const unavailable = state.data?.unavailable;
      if (!unavailable) return REFETCH_INTERVAL;
      return isWorkBuddyRaceUnavailable(state.data) ? REFETCH_INTERVAL : 0;
    },
    refetchInterval:
      autoAllowed && canLiveRefresh && options.autoRefresh
        ? REFETCH_INTERVAL
        : false,
    refetchOnWindowFocus: false,
    retry: false,
    meta: { refreshable: metaRefreshable },
  });

  const autoResetGuardRef = useRef<{
    accountId: string | null;
    exhausted: boolean;
  }>({
    accountId,
    exhausted: false,
  });
  if (autoResetGuardRef.current.accountId !== accountId) {
    autoResetGuardRef.current = { accountId, exhausted: false };
  }
  const rawQuota = query.isError ? undefined : query.data;
  const isRawRace = isWorkBuddyRaceUnavailable(rawQuota);
  if (!canLiveRefresh || (rawQuota && !isRawRace)) {
    autoResetGuardRef.current.exhausted = false;
  }

  const raceReason: WorkBuddyUnrefreshableReason | null =
    canLiveRefresh && accountId && !query.isError
      ? resolveWorkBuddyRaceReason(queryClient, accountId, rawQuota)
      : null;
  const staleRaceQuota = canLiveRefresh && isRawRace && raceReason === null;

  const notSignedInCheckedRef = useRef<{
    accountId: string | null;
    updateCount: number;
  }>({ accountId, updateCount: 0 });
  if (notSignedInCheckedRef.current.accountId !== accountId) {
    notSignedInCheckedRef.current = { accountId, updateCount: 0 };
  }
  const quotaUpdateCount = accountId
    ? (queryClient.getQueryState<WorkBuddyQuota>([
        ...WORKBUDDY_QUOTA_KEY,
        accountId,
      ])?.dataUpdateCount ?? 0)
    : 0;
  const isCurrentNotSignedIn =
    canLiveRefresh &&
    !query.isError &&
    query.data?.unavailable === "not_signed_in" &&
    query.data.current !== false;
  useEffect(() => {
    if (!isCurrentNotSignedIn || !accountId) return;
    if (notSignedInCheckedRef.current.updateCount === quotaUpdateCount) {
      return;
    }
    notSignedInCheckedRef.current.updateCount = quotaUpdateCount;
    // 顺手刷新一次本地账号状态（如客户端已真正登出则切回只读），但不 resetQueries，
    // 以免 401/403 登录失效但本地仍是当前号时把陈旧提示与「xx 更新」抹掉。
    void queryClient.invalidateQueries({ queryKey: WORKBUDDY_STATUS_KEY });
  }, [isCurrentNotSignedIn, accountId, quotaUpdateCount, queryClient]);

  useEffect(() => {
    if (!raceReason || !accountId) return;
    if (!policy.manualOnly && autoResetGuardRef.current.exhausted) return;
    const edition = workbuddyAccountIdEdition(accountId);
    const prevLiveUpdateCount =
      getWorkBuddyLiveState(queryClient, edition)?.dataUpdateCount ?? 0;
    const prevStatusUpdateCount =
      getWorkBuddyStatusState(queryClient, edition)?.dataUpdateCount ?? 0;
    const raceQuotaUpdateCount =
      queryClient.getQueryState<WorkBuddyQuota>([
        ...WORKBUDDY_QUOTA_KEY,
        accountId,
      ])?.dataUpdateCount ?? 0;
    let cancelled = false;
    void Promise.all([
      queryClient.invalidateQueries({ queryKey: WORKBUDDY_LIVE_KEY }),
      queryClient.invalidateQueries({ queryKey: WORKBUDDY_STATUS_KEY }),
    ]).then(() => {
      if (cancelled) return;
      const confirmed =
        raceReason === "not_running"
          ? (() => {
              const latestLive = getWorkBuddyLiveState(queryClient, edition);
              return Boolean(
                latestLive &&
                  latestLive.status === "success" &&
                  !latestLive.isInvalidated &&
                  latestLive.dataUpdateCount > prevLiveUpdateCount &&
                  latestLive.data?.running === true,
              );
            })()
          : (() => {
              const latestStatus = getWorkBuddyStatusState(
                queryClient,
                edition,
              );
              return Boolean(
                latestStatus &&
                  latestStatus.status === "success" &&
                  !latestStatus.isInvalidated &&
                  latestStatus.dataUpdateCount > prevStatusUpdateCount &&
                  latestStatus.data?.default_account_id === accountId,
              );
            })();
      if (!confirmed) return;
      if (!policy.manualOnly) {
        autoResetGuardRef.current.exhausted = true;
      }
      const latestQuota = queryClient.getQueryState<WorkBuddyQuota>([
        ...WORKBUDDY_QUOTA_KEY,
        accountId,
      ]);
      if (
        isWorkBuddyRaceUnavailable(latestQuota?.data) &&
        latestQuota?.dataUpdateCount === raceQuotaUpdateCount
      ) {
        void queryClient.resetQueries({
          queryKey: [...WORKBUDDY_QUOTA_KEY, accountId],
          exact: true,
        });
      }
    });
    return () => {
      cancelled = true;
    };
  }, [raceReason, accountId, queryClient, policy.manualOnly]);

  useEffect(() => {
    if (!staleRaceQuota || !accountId) return;
    if (!policy.manualOnly) {
      if (autoResetGuardRef.current.exhausted) return;
      autoResetGuardRef.current.exhausted = true;
    }
    const cached = queryClient.getQueryCache().find({
      queryKey: [...WORKBUDDY_QUOTA_KEY, accountId],
      exact: true,
    });
    if (
      isWorkBuddyRaceUnavailable(
        cached?.state.data as WorkBuddyQuota | undefined,
      )
    ) {
      void queryClient.resetQueries({
        queryKey: [...WORKBUDDY_QUOTA_KEY, accountId],
        exact: true,
      });
    }
  }, [staleRaceQuota, queryClient, accountId, policy.manualOnly]);

  const effectiveUnavailableReason = unavailableReason ?? raceReason;
  const effectiveCanLiveRefresh =
    canLiveRefresh && effectiveUnavailableReason === null;

  const effectiveLiveData =
    staleRaceQuota && policy.manualOnly ? undefined : query.data;
  const bestSnapshot = pickNewerSnapshot(
    effectiveLiveData?.snapshot,
    lastQuotaQuery.data,
  );

  let data: WorkBuddyQuota | undefined;
  if (!effectiveCanLiveRefresh) {
    if (liveStatePending) {
      data = bestSnapshot
        ? {
            snapshot: bestSnapshot,
            current: resolvedCurrent === true,
            unavailable: null,
            error: null,
          }
        : undefined;
    } else if (lastQuotaQuery.isPending && !bestSnapshot) {
      data = undefined;
    } else {
      data = {
        snapshot: bestSnapshot,
        current: resolvedCurrent === true,
        unavailable: effectiveUnavailableReason,
        error: null,
      };
    }
  } else if (bestSnapshot) {
    data = {
      snapshot: bestSnapshot,
      current: true,
      unavailable: query.isError
        ? "failed"
        : (effectiveLiveData?.unavailable ?? null),
      error: query.isError
        ? extractErrorMessage(query.error) || null
        : (effectiveLiveData?.error ?? null),
    };
  } else if (query.isError) {
    data = {
      snapshot: null,
      current: true,
      unavailable: "failed",
      error: extractErrorMessage(query.error) || null,
    };
  } else if (effectiveLiveData) {
    data = effectiveLiveData;
  } else {
    data = undefined;
  }

  const refresh = async () => {
    if (!effectiveCanLiveRefresh) return undefined;
    force.current = true;
    const result = await query.refetch();
    const quota = result.data;
    const stored = queryClient.getQueryData<WorkBuddyQuotaSnapshot | null>([
      ...WORKBUDDY_LAST_QUOTA_KEY,
      accountId,
    ]);
    const hasSnapshot = Boolean(stored ?? quota?.snapshot);
    if (
      !result.isError &&
      quota?.unavailable &&
      WORKBUDDY_RESETTABLE_UNAVAILABLE.has(quota.unavailable)
    ) {
      const note = hasSnapshot
        ? workbuddyStaleNote(t, quota)
        : quota.unavailable === "not_running"
          ? t("workbuddy.quota.onlyWhileRunning")
          : quota.unavailable === "not_current"
            ? t("workbuddy.quota.notCurrent", {
                defaultValue: "切到这个号后才能查额度",
              })
            : workbuddyStaleNote(t, quota);
      if (note) toast.info(note);
      return { ...result, isError: true };
    }
    const failed = result.isError || quota?.unavailable === "failed";
    if (failed) {
      const reason = result.isError
        ? extractErrorMessage(result.error) || t("workbuddy.quota.unavailable")
        : quota?.error || t("workbuddy.quota.unavailable");
      if (hasSnapshot) {
        toast.error(t("quota.failed", { defaultValue: "额度查询失败" }), {
          description: reason,
        });
        return { ...result, isError: true };
      }
    }
    return result;
  };

  const manualIdle =
    effectiveCanLiveRefresh &&
    !bestSnapshot &&
    !lastQuotaQuery.isPending &&
    (isManualIdle(policy, query) || (staleRaceQuota && policy.manualOnly));

  return {
    ...query,
    data,
    isFetching: effectiveCanLiveRefresh ? query.isFetching : false,
    refresh,
    manualIdle,
    canLiveRefresh: effectiveCanLiveRefresh,
    unavailableReason: effectiveUnavailableReason,
  };
}

/** 积分数：一万以上用紧凑写法（「12.3万」「12.3K」） */
export function formatCredits(value: number, locale: string): string {
  return formatCompactCredits(value, locale);
}

/** 没刷新成时补的一句说明（显示的是上次结果时） */
export function workbuddyStaleNote(
  t: TFunction,
  quota: WorkBuddyQuota,
): string | undefined {
  switch (quota.unavailable) {
    case "not_running":
      return t("workbuddy.quota.staleNotRunning");
    case "not_current":
      return t("workbuddy.quota.staleNotCurrent");
    case "not_signed_in":
      return t("workbuddy.quota.staleNotSignedIn");
    case "failed":
      return t("workbuddy.quota.staleFailed");
    default:
      return undefined;
  }
}

export interface WorkBuddyCreditsLine {
  line: QuotaLine;
  /** 套餐名；后端没给时为 undefined */
  planName?: string;
}

/** 积分那一行：剩余（或按设置写已用）/ 总量，条按剩余比例画，悬停写全剩余 / 总量 / 已用。 */
export function workbuddyCreditsLine(
  t: TFunction,
  quota: WorkBuddyQuota,
  locale: string,
  display: QuotaDisplay = "left",
): WorkBuddyCreditsLine | null {
  const snapshot = quota.snapshot;
  if (!snapshot) return null;
  const remaining = formatCredits(snapshot.remaining, locale);
  const used = formatCredits(snapshot.used, locale);
  const total = formatCredits(snapshot.total, locale);
  const planName = snapshot.planName?.trim() || undefined;
  if (snapshot.unlimited) {
    // 不限额的企业号：没有比例可画，只写已用
    const unlimited = t("workbuddy.quota.unlimited");
    const text = t("workbuddy.quota.unlimitedUsed", { used });
    return {
      planName,
      line: {
        key: "workbuddy_credits",
        left: Infinity,
        tone: toneForLeft(Infinity),
        text,
        value: unlimited,
        caption: unlimited,
        detail: [planName, text, workbuddyStaleNote(t, quota)]
          .filter(Boolean)
          .join(" · "),
      },
    };
  }
  const leftPct =
    snapshot.total > 0
      ? Math.max(0, Math.min(100, (snapshot.remaining / snapshot.total) * 100))
      : 0;
  const usedUp = snapshot.remaining <= 0;
  const showUsed = display === "used";
  const value = usedUp ? t("quota.usedUp") : showUsed ? used : remaining;
  const text = usedUp
    ? t("workbuddy.quota.usedUp", { total })
    : showUsed
      ? t("workbuddy.quota.usedOf", { used, total })
      : t("workbuddy.quota.leftOf", { remaining, total });
  const detail = [
    planName,
    t("workbuddy.quota.detail", { remaining, total, used }),
    workbuddyStaleNote(t, quota),
  ]
    .filter(Boolean)
    .join(" · ");
  return {
    planName,
    line: {
      key: "workbuddy_credits",
      left: leftPct,
      bar: showUsed ? 100 - leftPct : leftPct,
      tone: toneForLeft(usedUp ? 0 : leftPct),
      text,
      value,
      detail,
    },
  };
}

/** 是否有尚未到期的定时积分（有才需要定时刷新倒计时、警告态与过期过滤）。 */
export function hasPendingCreditExpiry(
  expiries: readonly WorkBuddyCreditExpiry[] | null | undefined,
  now = Date.now(),
): boolean {
  return hasPendingCreditExpiries(expiries, now);
}

/** WorkBuddy 账号最早到期的积分，见 {@link creditExpiryLine}。 */
export function workbuddyExpiryLine(
  t: TFunction,
  quota: WorkBuddyQuota,
  locale: string,
  now = Date.now(),
): QuotaLine | null {
  return creditExpiryLine(
    t,
    quota.snapshot?.expiries,
    locale,
    "workbuddy_expiry",
    now,
  );
}

/**
 * 积分最早哪天到期：「496 积分 11月30日到期」，三天内到期时标橙。按日期合并，不止一个日期时
 * 可以点开逐条看。没有会到期的积分（或这次没查到套餐明细）时为 null。缓存的结果里已经过了
 * 到期时间的那几笔不再算。WorkBuddy 和 CodeBuddy 共用同一套计费后端，到期明细形状一样。
 * 附带纯数据 `live` 交由 QuotaLines / AccountQuotaColumn 按 useNow 实时重算。
 */
export function creditExpiryLine(
  t: TFunction,
  expiries: readonly WorkBuddyCreditExpiry[] | null | undefined,
  locale: string,
  lineKey: string,
  now = Date.now(),
): QuotaLine | null {
  const line = buildCreditExpiryLine(t, expiries, locale, lineKey, now);
  if (!line) return null;
  if (!hasPendingCreditExpiries(expiries, now)) return line;
  return {
    ...line,
    live: {
      kind: "credit_expiry",
      expiryKey: lineKey,
      expiries: expiries ?? [],
      since: now,
      locale,
    },
  };
}

/**
 * 卡片右侧的额度列：积分一行；第二行写最早到期的积分，显示的是上次结果（WorkBuddy 没在运行等）
 * 时改写「xx 更新」，除非积分三天内就到期。
 * 还没有任何结果时：当前账号且 WorkBuddy 没运行 → 提示打开它；查询失败 → 「额度没查到」；其余不显示。
 */
export function workbuddyCardLines(
  t: TFunction,
  quota: WorkBuddyQuota | undefined,
  locale: string,
  display: QuotaDisplay = "left",
  now = Date.now(),
): QuotaLine[] | null {
  if (!quota) return null;
  const credits = workbuddyCreditsLine(t, quota, locale, display);
  if (credits) {
    const lines = [credits.line];
    const expiries = quota.snapshot?.expiries ?? [];
    const staleFallback =
      quota.unavailable && quota.snapshot
        ? {
            key: "workbuddy_stale",
            queriedAt: quota.snapshot.queriedAt,
            detail: workbuddyStaleNote(t, quota),
          }
        : undefined;
    const secondary = buildCreditExpiryOrStaleLine(t, {
      expiries,
      expiryKey: "workbuddy_expiry",
      staleFallback,
      locale,
      now,
    });
    if (secondary) {
      const needsLive =
        Boolean(staleFallback) || hasPendingCreditExpiries(expiries, now);
      lines.push(
        needsLive
          ? {
              ...secondary,
              live: {
                kind: "credit_expiry",
                expiryKey: "workbuddy_expiry",
                expiries,
                ...(staleFallback ? { staleFallback } : {}),
                since: now,
                locale,
              },
            }
          : secondary,
      );
    }
    return lines;
  }
  if (quota.unavailable === "not_current") {
    return [
      {
        key: "workbuddy_not_current",
        left: Infinity,
        tone: "muted",
        text: t("workbuddy.quota.notCurrent", {
          defaultValue: "切到这个号后才能查额度",
        }),
      },
    ];
  }
  if (quota.unavailable === "not_running" && quota.current) {
    return [
      {
        key: "workbuddy_not_running",
        left: Infinity,
        tone: "muted",
        text: t("workbuddy.quota.openToQuery"),
        detail: t("workbuddy.quota.onlyWhileRunning"),
      },
    ];
  }
  if (quota.unavailable === "failed") {
    return failedLines(t, quota.error || t("workbuddy.quota.unavailable"));
  }
  return null;
}
