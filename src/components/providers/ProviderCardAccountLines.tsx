import { useCallback, useSyncExternalStore, type ReactNode } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { AlertTriangle } from "lucide-react";
import { useTranslation } from "react-i18next";
import type { Provider } from "@/types";
import type { SubscriptionQuota } from "@/types/subscription";
import { useNow } from "@/components/quota/QuotaLines";
import {
  formatRelativeTime,
  isValidTimestampMs,
} from "@/components/quota/quotaRules";
import {
  managedAuthStatusQuery,
  xaiAuthStatusQuery,
} from "@/lib/query/managedAuth";
import CodebuddyAccountQuotaFooter from "@/components/CodebuddyAccountQuotaFooter";
import { codebuddyRegion } from "@/components/providers/forms/CodebuddyLogin";

function useResolvedAgyAccount(boundAccountId: string | null) {
  const { data } = useQuery(managedAuthStatusQuery("agy_oauth"));
  const targetAccountId = boundAccountId ?? data?.default_account_id;
  const account = targetAccountId
    ? data?.accounts.find((item) => item.id === targetAccountId)
    : undefined;
  const isReadOnlySnapshot = Boolean(
    boundAccountId &&
      data &&
      (data.default_account_id !== boundAccountId ||
        data.gateway_in_use === true),
  );
  return { account, isReadOnlySnapshot };
}

/** 被动订阅磁盘快照缓存的 queriedAt，不发额外 IPC 请求。 */
function useCachedAgySnapshotQueriedAt(
  accountId: string | null,
): number | null {
  const queryClient = useQueryClient();
  const subscribe = useCallback(
    (onChange: () => void) => queryClient.getQueryCache().subscribe(onChange),
    [queryClient],
  );
  return useSyncExternalStore(subscribe, () => {
    if (!accountId) return null;
    const data = queryClient.getQueryData<SubscriptionQuota | null>([
      "agy_oauth",
      "last_quota",
      accountId,
    ]);
    if (
      data?.success !== true ||
      !isValidTimestampMs(data.queriedAt) ||
      data.queriedAt <= 0 ||
      !Array.isArray(data.tiers) ||
      data.tiers.length === 0
    ) {
      return null;
    }
    return data.queriedAt;
  });
}

/** Antigravity 官方卡副标题（优先显示备注，否则账号邮箱，后接套餐与只读快照时间），和 Claude / Codex 的绑号卡一样；未查到账号时回落默认副标题。 */
export function AgyOfficialSubtitle({
  boundAccountId,
  manualNote,
  planSuffix,
  showSnapshotUpdatedAt = false,
  fallback,
}: {
  boundAccountId: string | null;
  manualNote?: string;
  planSuffix: ReactNode;
  showSnapshotUpdatedAt?: boolean;
  fallback: ReactNode;
}) {
  const { t } = useTranslation();
  const { account, isReadOnlySnapshot } = useResolvedAgyAccount(boundAccountId);
  const snapshotQueriedAt = useCachedAgySnapshotQueriedAt(
    showSnapshotUpdatedAt && isReadOnlySnapshot ? boundAccountId : null,
  );
  const now = useNow(snapshotQueriedAt !== null);

  if (!account) {
    return fallback;
  }

  const label = manualNote ?? account.login;
  const updatedAtText =
    snapshotQueriedAt !== null
      ? t("quota.updatedAt", {
          time: formatRelativeTime(snapshotQueriedAt, now, t),
        })
      : null;

  return (
    <div className="mt-0.5 flex min-w-0 items-center gap-1.5 text-caption text-fg-2">
      <span className="min-w-0 truncate" title={label}>
        {label}
      </span>
      {planSuffix}
      {updatedAtText && (
        <span className="-ms-0.5 shrink-0 tabular-nums text-fg-3">
          · {updatedAtText}
        </span>
      )}
    </div>
  );
}

/** CodeBuddy 官方登录卡副标题：绑定账号 + 国内/国际版站点；缺失或未绑定时提示在授权中心管理，不在卡内切号。 */
export function CodebuddyOfficialAccountLine({
  accountId,
  manualNote,
}: {
  accountId: string | null;
  manualNote?: string;
}) {
  const { t } = useTranslation();
  const { data, isSuccess, isError } = useQuery(
    managedAuthStatusQuery("codebuddy_oauth"),
  );
  const account = accountId
    ? data?.accounts.find((item) => item.id === accountId)
    : undefined;
  const regionLabel = (() => {
    const region = codebuddyRegion(account?.github_domain);
    if (region === "mainland")
      return t("authCenter.codebuddy.mainland", { defaultValue: "国内版" });
    if (region === "global")
      return t("authCenter.codebuddy.global", { defaultValue: "国际版" });
    return account?.github_domain || null;
  })();

  return (
    <div className="mt-0.5 flex min-w-0 items-center gap-2 text-caption text-fg-2">
      {account ? (
        <>
          <span
            className="min-w-0 truncate"
            title={manualNote ?? account.login}
          >
            {manualNote ??
              [account.login, regionLabel].filter(Boolean).join(" · ")}
          </span>
          {account.requires_reauth && (
            <span className="inline-flex shrink-0 items-center gap-1 text-warning-text">
              <AlertTriangle className="h-3.5 w-3.5" />
              {t("authCenter.needsReauth", {
                defaultValue: "需要重新登录",
              })}
            </span>
          )}
        </>
      ) : isError ? (
        <span className="inline-flex min-w-0 items-center gap-1 text-warning-text">
          <AlertTriangle className="h-3.5 w-3.5 shrink-0" />
          <span className="truncate">
            {t("authCenter.codebuddy.statusLoadFailed", {
              defaultValue: "无法读取 CodeBuddy 账号，请重试。",
            })}
          </span>
        </span>
      ) : isSuccess || !accountId ? (
        <span className="inline-flex min-w-0 items-center gap-1 text-warning-text">
          <AlertTriangle className="h-3.5 w-3.5 shrink-0" />
          <span className="truncate">
            {accountId
              ? t("codebuddy.official.accountRemoved", {
                  defaultValue: "该账号已从授权中心移除",
                })
              : t("codebuddy.official.unboundManaged", {
                  defaultValue: "未绑定官方账号，请前往授权中心管理",
                })}
          </span>
        </span>
      ) : (
        <span className="min-w-0 truncate">
          {t("codebuddy.official.statusLoading", {
            defaultValue: "正在读取账号…",
          })}
        </span>
      )}
    </div>
  );
}

/** CodeBuddy 官方登录卡右侧额度列，与副标题共用同一份 React Query 缓存。 */
export function CodebuddyOfficialQuota({
  accountId,
}: {
  accountId: string | null;
}) {
  const { data } = useQuery(managedAuthStatusQuery("codebuddy_oauth"));
  const account = accountId
    ? data?.accounts.find((item) => item.id === accountId)
    : undefined;

  if (!account || account.requires_reauth) {
    return null;
  }

  return <CodebuddyAccountQuotaFooter accountId={account.id} />;
}

/** 绑定托管 Codex OAuth 账号的卡片副标题。 */
export function CodexOauthAccountLine({
  provider,
  accountId,
  manualNote,
  planSuffix,
  onEdit,
  allowChooseAccount = true,
}: {
  provider: Provider;
  accountId?: string;
  manualNote?: string;
  planSuffix: ReactNode;
  onEdit: (provider: Provider) => void;
  allowChooseAccount?: boolean;
}) {
  const { t } = useTranslation();
  const { data, isSuccess, isError } = useQuery(
    managedAuthStatusQuery("codex_oauth"),
  );
  const account = data?.accounts.find(
    (item) => item.id === (accountId ?? data?.default_account_id),
  );
  const providerNameIncludesAccountLogin = Boolean(
    account?.login &&
      (provider.name.trim() === account.login ||
        provider.name.trim() === `OpenAI Official (${account.login})`),
  );

  return (
    <div className="mt-0.5 flex min-w-0 items-center gap-2 text-caption text-fg-2">
      {account ? (
        <>
          <span
            className="min-w-0 truncate"
            title={manualNote ?? account.login}
          >
            {manualNote ??
              (providerNameIncludesAccountLogin
                ? t("codex.openAiAccount", {
                    defaultValue: "OpenAI 账号",
                  })
                : account.login)}
          </span>
          {planSuffix}
          {account.reauth_required && (
            <span className="inline-flex shrink-0 items-center gap-1 text-warning-text">
              <AlertTriangle className="h-3.5 w-3.5" />
              {t("codexOauth.reauthBadge", "需要重新登录")}
            </span>
          )}
        </>
      ) : isError ? (
        <span className="inline-flex min-w-0 items-center gap-1 text-warning-text">
          <AlertTriangle className="h-3.5 w-3.5 shrink-0" />
          <span className="truncate">
            {t("codex.accountStatusUnavailable", {
              defaultValue: "无法读取账号信息",
            })}
          </span>
        </span>
      ) : isSuccess ? (
        <>
          <span className="inline-flex min-w-0 items-center gap-1 text-sm text-warning-text">
            <AlertTriangle className="h-3.5 w-3.5 shrink-0" />
            <span className="truncate">
              {t("codex.boundAccountUnavailable", {
                defaultValue: "绑定的账号不可用",
              })}
            </span>
          </span>
          {allowChooseAccount && (
            <button
              type="button"
              className="shrink-0 text-body font-medium text-action-text hover:underline"
              onClick={() => onEdit(provider)}
            >
              {t("codex.chooseAccount", {
                defaultValue: "选择账号",
              })}
            </button>
          )}
        </>
      ) : (
        <span className="min-w-0 truncate">
          {t("codex.accountLoading", {
            defaultValue: "正在加载账号…",
          })}
        </span>
      )}
    </div>
  );
}

/** Copilot 反代卡副标题：绑定或默认 GitHub 账号，读不到且未绑定时回落网址。 */
export function CopilotAccountSubtitle({
  providerName,
  accountId,
  manualNote,
  planSuffix,
  fallback,
}: {
  providerName: string;
  accountId?: string;
  manualNote?: string;
  planSuffix: ReactNode;
  fallback: ReactNode;
}) {
  const { t } = useTranslation();
  const { data, isSuccess } = useQuery(
    managedAuthStatusQuery("github_copilot"),
  );
  const account = data?.accounts.find(
    (item) => item.id === (accountId ?? data?.default_account_id),
  );
  const providerNameIncludesLogin = Boolean(
    account?.login && providerName.includes(account.login),
  );

  if (account) {
    return (
      <div className="mt-0.5 flex min-w-0 items-center gap-2 text-caption text-fg-2">
        <span className="min-w-0 truncate" title={manualNote ?? account.login}>
          {manualNote ??
            (providerNameIncludesLogin
              ? t("copilot.githubAccount", {
                  defaultValue: "GitHub 账号",
                })
              : account.login)}
        </span>
        {planSuffix}
      </div>
    );
  }

  if (accountId && isSuccess) {
    return (
      <div className="mt-0.5 flex min-w-0 items-center gap-1 text-caption text-warning-text">
        <AlertTriangle className="h-3.5 w-3.5 shrink-0" />
        <span className="min-w-0 truncate">
          {t("copilot.statusUnavailable", {
            defaultValue: "状态不可用",
          })}
        </span>
      </div>
    );
  }

  return fallback;
}

/** xAI OAuth (SuperGrok 反代) 卡副标题，挂载期间按 15 秒轮询同步过期/默认号切换状态。 */
export function XaiAccountSubtitle({
  providerName,
  accountId,
  manualNote,
  planSuffix,
  fallback,
}: {
  providerName: string;
  accountId?: string;
  manualNote?: string;
  planSuffix: ReactNode;
  fallback: ReactNode;
}) {
  const { t } = useTranslation();
  const { data, isSuccess } = useQuery(xaiAuthStatusQuery);
  const account = data?.accounts.find(
    (item) => item.id === (accountId ?? data?.default_account_id),
  );
  const providerNameIncludesLogin = Boolean(
    account?.login && providerName.includes(account.login),
  );

  if (account) {
    return (
      <div className="mt-0.5 flex min-w-0 items-center gap-2 text-caption text-fg-2">
        <span className="min-w-0 truncate" title={manualNote ?? account.login}>
          {manualNote ??
            (providerNameIncludesLogin ? t("xaiOauth.account") : account.login)}
        </span>
        {planSuffix}
        {account.requires_reauth && (
          <span className="inline-flex shrink-0 items-center gap-1 text-warning-text">
            <AlertTriangle className="h-3.5 w-3.5" />
            {t("xaiOauth.reauthRequired")}
          </span>
        )}
      </div>
    );
  }

  if (accountId && isSuccess) {
    return (
      <div className="mt-0.5 flex min-w-0 items-center gap-1 text-caption text-warning-text">
        <AlertTriangle className="h-3.5 w-3.5 shrink-0" />
        <span className="min-w-0 truncate">
          {t("copilot.statusUnavailable")}
        </span>
      </div>
    );
  }

  return fallback;
}

/** Copilot CLI 官方卡（绑定托管 GitHub 账号时）的副标题：账号 + 可选模型 + 套餐。 */
export function CopilotCliOfficialSubtitle({
  providerName,
  accountId,
  manualNote,
  model,
  planSuffix,
}: {
  providerName: string;
  accountId: string;
  manualNote?: string;
  model: string | null;
  planSuffix: ReactNode;
}) {
  const { t } = useTranslation();
  const { data, isSuccess } = useQuery(
    managedAuthStatusQuery("github_copilot"),
  );
  const account = data?.accounts.find((item) => item.id === accountId);

  if (!account && isSuccess) {
    return (
      <div className="mt-0.5 flex min-w-0 items-center gap-1 text-caption text-warning-text">
        <AlertTriangle className="h-3.5 w-3.5 shrink-0" />
        <span className="min-w-0 truncate">
          {t("provider.form.managedAccount.missing", {
            defaultValue: "不在这台电脑上的账号",
          })}
        </span>
      </div>
    );
  }

  const providerNameIncludesLogin = Boolean(
    account?.login && providerName.includes(account.login),
  );
  const accountLabel = account
    ? (manualNote ??
      (providerNameIncludesLogin
        ? t("copilot.githubAccount", { defaultValue: "GitHub 账号" })
        : account.login))
    : (manualNote ?? model);

  if (!accountLabel && !model) {
    return null;
  }

  return (
    <div className="mt-0.5 flex min-w-0 items-center gap-1.5 text-caption text-fg-2">
      {accountLabel && (
        <span
          className="min-w-0 truncate"
          title={account?.login ?? accountLabel}
        >
          {accountLabel}
        </span>
      )}
      {account && model && !manualNote && (
        <>
          <span aria-hidden="true">·</span>
          <span className="min-w-0 truncate" title={model}>
            {model}
          </span>
        </>
      )}
      {planSuffix}
    </div>
  );
}
