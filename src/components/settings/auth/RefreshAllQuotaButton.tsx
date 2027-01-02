import { RefreshCw } from "lucide-react";
import { useTranslation } from "react-i18next";
import {
  isCancelledError,
  useIsFetching,
  useQueryClient,
  type Query,
} from "@tanstack/react-query";
import { Button } from "@/components/ui/button";
import { quotaFailureReason } from "@/components/SubscriptionQuotaFooter";
import { toast } from "@/lib/toast";
import { extractErrorMessage } from "@/utils/errorUtils";
import { cn } from "@/lib/utils";
import {
  DSH_ACCOUNT_STATUS_KEY,
  markDshForceRefresh,
} from "@/components/providers/DshAccount";
import {
  WORKBUDDY_QUOTA_KEY,
  markWorkBuddyQuotaForceRefresh,
} from "@/components/providers/workbuddyQuota";
import {
  STEPCODE_QUOTA_KEY,
  markStepcodeQuotaForceRefresh,
} from "@/hooks/useStepcodeAccountQuota";
import {
  refreshAgyQuota,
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
 * 当前页面上（有组件在用）的账号额度。只手动查询时这些 query 是 disabled 的，
 * `queryClient.refetchQueries` 会把 disabled 的过滤掉，所以要直接对 query 调 `fetch()`。
 */
function isShownAccountQuotaQuery(query: Query): boolean {
  return query.getObserversCount() > 0 && isAccountQuotaQuery(query);
}

function isAccountQuotaQuery({ queryKey }: Query): boolean {
  const [service, kind] = queryKey;
  if (service === DSH_ACCOUNT_STATUS_KEY[0]) return true;
  if (service === WORKBUDDY_QUOTA_KEY[0]) return true;
  if (service === STEPCODE_QUOTA_KEY[0]) return true;
  return (
    typeof service === "string" &&
    QUOTA_SERVICES.has(service) &&
    kind === "quota"
  );
}

/**
 * 授权中心页头的「全部刷新」：重查当前页面上所有账号行的额度（DeepSeek 是余额），
 * 跟每行自己的 ↻ 走同一份缓存，所以各行也会一起转圈。
 */
export function RefreshAllQuotaButton() {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const fetching = useIsFetching({ predicate: isAccountQuotaQuery }) > 0;

  return (
    <Button
      type="button"
      variant="quiet"
      size="regular"
      disabled={fetching}
      onClick={async () => {
        markCodebuddyQuotaForceRefresh();
        markDshForceRefresh();
        markWorkBuddyQuotaForceRefresh();
        markStepcodeQuotaForceRefresh();
        const queries = queryClient
          .getQueryCache()
          .findAll({ predicate: isShownAccountQuotaQuery });
        const agy: ReturnType<typeof refreshAgyQuota>[] = [];
        for (const query of queries) {
          if (query.queryKey[0] === "agy_oauth") {
            agy.push(refreshAgyQuota(query));
          } else {
            void query.fetch().catch(() => undefined);
          }
        }
        // 批量刷新不经过行内的点击回调，保留快照的账号也要告知刷新失败。
        const failures: string[] = [];
        let gateway = false;
        let total = 0;
        for (const result of await Promise.allSettled(agy)) {
          if (result.status === "rejected" && isCancelledError(result.reason))
            continue;
          if (result.status === "fulfilled" && result.value.gatewayInUse) {
            gateway = true;
            continue;
          }
          total++;
          if (result.status === "rejected") {
            failures.push(
              extractErrorMessage(result.reason) ||
                t("subscription.queryFailed"),
            );
          } else if (!result.value.success) {
            failures.push(quotaFailureReason(t, result.value));
          }
        }
        if (failures.length > 0) {
          toast.error(
            t("authCenter.agy.quotaBatchFailed", {
              failed: failures.length,
              total,
            }),
            { description: [...new Set(failures)].join("\n"), duration: 5000 },
          );
        }
        if (gateway) {
          toast.info(t("authCenter.agy.quotaRefreshGatewayInUse"), {
            duration: 5000,
          });
        }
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
