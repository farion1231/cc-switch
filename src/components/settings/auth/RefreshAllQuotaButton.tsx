import { RefreshCw } from "lucide-react";
import { useTranslation } from "react-i18next";
import {
  useIsFetching,
  useQueryClient,
  type Query,
  type QueryClient,
} from "@tanstack/react-query";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import type { ManagedAuthStatus, WorkBuddyLiveState } from "@/lib/api/auth";
import {
  DSH_ACCOUNT_STATUS_KEY,
  markDshForceRefresh,
} from "@/components/providers/DshAccount";
import {
  WORKBUDDY_LIVE_KEY,
  WORKBUDDY_STATUS_KEY,
  workbuddyAccountIdEdition,
  workbuddyLiveKey,
  workbuddyStatusKey,
} from "@/components/providers/workbuddyOfficial";
import {
  WORKBUDDY_QUOTA_KEY,
  markWorkBuddyQuotaForceRefresh,
} from "@/components/providers/workbuddyQuota";
import {
  agyAuthStatusQuery,
  markAgyQuotaForceRefresh,
  markCodebuddyQuotaForceRefresh,
} from "@/lib/query/subscription";

/** 授权中心各组账号行的额度缓存：`[服务, "quota", 账号]` */
const QUOTA_SERVICES = new Set([
  "claude_official",
  "copilot",
  "codex_oauth",
  "xai_oauth",
  "kimi_oauth",
  "agy_oauth",
  "codebuddy_oauth",
]);

/**
 * 当前页面上（有组件在用）且允许实时刷新的账号额度。只手动查询时这些 query 是 disabled 的，
 * `queryClient.refetchQueries` 会把 disabled 的过滤掉，所以要直接对 query 调 `fetch()`。
 */
function isShownAccountQuotaQuery(
  query: Query,
  queryClient: QueryClient,
): boolean {
  return (
    query.getObserversCount() > 0 &&
    isAccountQuotaQuery(query) &&
    !isUnrefreshableAgyQuotaQuery(query, queryClient) &&
    !isUnrefreshableWorkBuddyQuotaQuery(query, queryClient)
  );
}

/** Antigravity 只能查当前登着的号且未开第三方网关；登录状态已知时，不可实时刷新的号直接跳过。 */
function isUnrefreshableAgyQuotaQuery(
  query: Query,
  queryClient: QueryClient,
): boolean {
  const [service, kind, accountId] = query.queryKey;
  if (service !== "agy_oauth" || kind !== "quota") return false;
  if (
    (query.state.data as { gatewayInUse?: boolean } | undefined)?.gatewayInUse
  ) {
    return true;
  }
  const status = queryClient.getQueryData<ManagedAuthStatus>(
    agyAuthStatusQuery.queryKey,
  );
  if (!status) return false;
  return (
    Boolean(status.gateway_in_use) || status.default_account_id !== accountId
  );
}

/** WorkBuddy 只能查当前登着的号且客户端运行中；登录 / 运行状态已知时，不可实时刷新的号直接跳过。 */
function isUnrefreshableWorkBuddyQuotaQuery(
  query: Query,
  queryClient: QueryClient,
): boolean {
  const [service, accountId] = query.queryKey;
  if (service !== WORKBUDDY_QUOTA_KEY[0]) return false;
  if (typeof accountId !== "string") return true;
  if (
    query.observers.length > 0 &&
    query.observers.every((obs) => obs.options.meta?.refreshable === false)
  ) {
    return true;
  }
  const edition = workbuddyAccountIdEdition(accountId);
  const status =
    queryClient.getQueryData<ManagedAuthStatus>(workbuddyStatusKey(edition)) ??
    queryClient.getQueryData<ManagedAuthStatus>(WORKBUDDY_STATUS_KEY);
  const live =
    queryClient.getQueryData<WorkBuddyLiveState>(workbuddyLiveKey(edition)) ??
    queryClient.getQueryData<WorkBuddyLiveState>(WORKBUDDY_LIVE_KEY);
  if (status && status.default_account_id !== accountId) return true;
  if (live && !live.running) return true;
  return false;
}

function isAccountQuotaQuery({ queryKey }: Query): boolean {
  const [service, kind] = queryKey;
  if (service === DSH_ACCOUNT_STATUS_KEY[0]) return true;
  if (service === WORKBUDDY_QUOTA_KEY[0]) return true;
  return (
    typeof service === "string" &&
    QUOTA_SERVICES.has(service) &&
    kind === "quota"
  );
}

/**
 * 授权中心页头的「全部刷新」：重查当前页面上所有可实时刷新的账号行额度（DeepSeek 是余额），
 * 自动跳过非当前号 / 网关启用 / 未运行的单活账号，跟每行自己的 ↻ 走同一份缓存。
 */
export function RefreshAllQuotaButton() {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const fetching =
    useIsFetching({
      predicate: (query) =>
        isAccountQuotaQuery(query) &&
        !isUnrefreshableAgyQuotaQuery(query, queryClient) &&
        !isUnrefreshableWorkBuddyQuotaQuery(query, queryClient),
    }) > 0;

  return (
    <Button
      type="button"
      variant="quiet"
      size="regular"
      disabled={fetching}
      onClick={() => {
        const targets = queryClient.getQueryCache().findAll({
          predicate: (query) => isShownAccountQuotaQuery(query, queryClient),
        });
        if (targets.some((q) => q.queryKey[0] === "agy_oauth")) {
          markAgyQuotaForceRefresh();
        }
        if (targets.some((q) => q.queryKey[0] === "codebuddy_oauth")) {
          markCodebuddyQuotaForceRefresh();
        }
        if (targets.some((q) => q.queryKey[0] === DSH_ACCOUNT_STATUS_KEY[0])) {
          markDshForceRefresh();
        }
        if (targets.some((q) => q.queryKey[0] === WORKBUDDY_QUOTA_KEY[0])) {
          markWorkBuddyQuotaForceRefresh();
        }
        void Promise.all(
          targets.map((query) => query.fetch().catch(() => undefined)),
        );
      }}
    >
      <RefreshCw
        className={cn("h-4 w-4", fetching && "motion-safe:animate-spin")}
        strokeWidth={2}
      />
      {t("authCenter.quota.refreshAll", { defaultValue: "全部刷新" })}
    </Button>
  );
}
