import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { AlertTriangle } from "lucide-react";
import { authApi } from "@/lib/api";
import type { Provider } from "@/types";
import { WORKBUDDY_ACCOUNT_AUTH_PROVIDER } from "@/config/workbuddyOfficialMeta";
import { workbuddyPlanLabel } from "@/components/settings/auth/workbuddyPlan";
import { useWorkBuddyEdition } from "@/hooks/useWorkBuddyEdition";
import {
  boundWorkBuddyAccountId,
  workbuddyAccountIdEdition,
  workbuddyAppName,
  workbuddyStatusKey,
} from "./workbuddyOfficial";
import { useWorkBuddyAccountQuota } from "./workbuddyQuota";

interface WorkBuddyOfficialAccountLineProps {
  provider: Provider;
  onEdit: (provider: Provider) => void;
}

/**
 * WorkBuddy 官方登录卡的第二行：绑定账号的昵称和套餐（查到过额度时用后端给的套餐名，否则用
 * 明文画像里的版型）；账号删了或属于另一个版本时给相应提示。
 */
export function WorkBuddyOfficialAccountLine({
  provider,
  onEdit,
}: WorkBuddyOfficialAccountLineProps) {
  const { t } = useTranslation();
  const edition = useWorkBuddyEdition();
  const bound = boundWorkBuddyAccountId(provider);
  const boundEdition = bound ? workbuddyAccountIdEdition(bound) : null;
  const otherEdition = Boolean(
    boundEdition && edition && boundEdition !== edition,
  );
  const queryEnabled = Boolean(edition) && !otherEdition;
  const {
    data: statusData,
    isSuccess,
    isError,
  } = useQuery({
    queryKey: workbuddyStatusKey(edition),
    queryFn: () => authApi.authGetStatus(WORKBUDDY_ACCOUNT_AUTH_PROVIDER),
    enabled: queryEnabled,
    staleTime: 30_000,
  });
  const activeData = queryEnabled ? statusData : undefined;
  const account = bound
    ? activeData?.accounts.find((item) => item.id === bound)
    : undefined;
  const note = provider.notes?.trim();
  // 和右侧额度列共用一份查询，不会多查
  const { data: quota } = useWorkBuddyAccountQuota(
    account && !otherEdition ? bound : null,
  );
  const planName = quota?.snapshot?.planName?.trim();

  if (otherEdition && boundEdition) {
    return (
      <div className="mt-0.5 flex min-w-0 items-center gap-2 text-caption">
        <span className="inline-flex min-w-0 items-center gap-1 text-warning-text">
          <AlertTriangle className="h-3.5 w-3.5 shrink-0" />
          <span className="truncate">
            {t("workbuddy.official.otherEditionHint", {
              app: workbuddyAppName(boundEdition),
            })}
          </span>
        </span>
        <button
          type="button"
          className="shrink-0 text-body font-medium text-action-text hover:underline"
          onClick={() => onEdit(provider)}
        >
          {t("codex.chooseAccount")}
        </button>
      </div>
    );
  }
  if (account) {
    const plan =
      planName ||
      (account.account_kind
        ? workbuddyPlanLabel(t, account.account_kind)
        : undefined);
    const parts = [account.login, ...(plan ? [plan] : [])].join(" · ");
    return (
      <div className="mt-0.5 flex min-w-0 items-center gap-2 text-caption text-fg-2">
        <span className="min-w-0 truncate" title={note ?? parts}>
          {note ?? parts}
        </span>
        {account.requires_reauth && (
          <span className="inline-flex shrink-0 items-center gap-1 text-warning-text">
            <AlertTriangle className="h-3.5 w-3.5" />
            {t("authCenter.needsReauth")}
          </span>
        )}
      </div>
    );
  }
  if (queryEnabled && isError) {
    return (
      <div className="mt-0.5 flex min-w-0 items-center gap-1 text-caption text-warning-text">
        <AlertTriangle className="h-3.5 w-3.5 shrink-0" />
        <span className="truncate">{t("codex.accountStatusUnavailable")}</span>
      </div>
    );
  }
  if ((!queryEnabled || !isSuccess) && bound) {
    return (
      <div className="mt-0.5 min-w-0 truncate text-caption text-fg-2">
        {t("codex.accountLoading")}
      </div>
    );
  }
  return (
    <div className="mt-0.5 flex min-w-0 items-center gap-2 text-caption">
      <span className="inline-flex min-w-0 items-center gap-1 text-warning-text">
        <AlertTriangle className="h-3.5 w-3.5 shrink-0" />
        <span className="truncate">
          {bound
            ? t("workbuddy.official.accountDeleted")
            : t("workbuddy.official.accountUnset")}
        </span>
      </span>
      <button
        type="button"
        className="shrink-0 text-body font-medium text-action-text hover:underline"
        onClick={() => onEdit(provider)}
      >
        {t("codex.chooseAccount")}
      </button>
    </div>
  );
}
