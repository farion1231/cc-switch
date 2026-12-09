import type { ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import { AlertTriangle } from "lucide-react";
import { useTranslation } from "react-i18next";
import type { Provider } from "@/types";
import type { CardAccount } from "@/lib/api/providers";
import {
  managedAuthStatusQuery,
  xaiAuthStatusQuery,
} from "@/lib/query/managedAuth";
import { codebuddyRegion } from "@/components/providers/forms/CodebuddyLogin";

/**
 * 这些副标题写的是哪个账号都由后端随卡片身份给出（卡上绑的，或者它跟着的默认账号 / 客户端
 * 登录）；这里只到授权中心的账号表里查它的名字和状态，不自己找默认账号。
 */

/** Antigravity 官方卡副标题（优先显示备注，否则账号邮箱，后接套餐），和 Claude / Codex 的绑号卡一样；未查到账号时回落默认副标题。 */
export function AgyOfficialSubtitle({
  accountId,
  manualNote,
  planSuffix,
  fallback,
}: {
  /** 这张卡用的号：绑定的，没绑时是 agy 当前登着的；定不出为 null */
  accountId: string | null;
  manualNote?: string;
  planSuffix: ReactNode;
  fallback: ReactNode;
}) {
  const { data } = useQuery(managedAuthStatusQuery("agy_oauth"));
  const account = accountId
    ? data?.accounts.find((item) => item.id === accountId)
    : undefined;

  if (!account) {
    return fallback;
  }

  const label = manualNote ?? account.login;

  return (
    <div className="mt-0.5 flex min-w-0 items-center gap-1.5 text-caption text-fg-2">
      <span className="min-w-0 truncate" title={label}>
        {label}
      </span>
      {planSuffix}
    </div>
  );
}

/** CodeBuddy 官方登录卡副标题：绑定账号 + 国内/国际版站点；缺失或报错时提供重新选择入口。 */
export function CodebuddyOfficialAccountLine({
  provider,
  accountId,
  manualNote,
  onEdit,
}: {
  provider: Provider;
  accountId: string | null;
  manualNote?: string;
  onEdit: (provider: Provider) => void;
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
        <>
          <span className="inline-flex min-w-0 items-center gap-1 text-warning-text">
            <AlertTriangle className="h-3.5 w-3.5 shrink-0" />
            <span className="truncate">
              {accountId
                ? t("codebuddy.official.accountDeleted", {
                    defaultValue: "账号已删除，请重新选择",
                  })
                : t("codebuddy.official.unbound", {
                    defaultValue: "还没有选择账号，请编辑卡片选择一个",
                  })}
            </span>
          </span>
          <button
            type="button"
            className="shrink-0 text-body font-medium text-action-text hover:underline"
            onClick={() => onEdit(provider)}
          >
            {t("codex.chooseAccount", {
              defaultValue: "选择账号",
            })}
          </button>
        </>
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

/** 用授权中心 ChatGPT 账号的卡片副标题（绑了号的 Codex 官方卡、别的应用下的 Codex OAuth 卡）。 */
export function CodexOauthAccountLine({
  provider,
  accountId,
  manualNote,
  planSuffix,
  onEdit,
}: {
  provider: Provider;
  /** 这张卡用的号；定不出为 null */
  accountId: string | null;
  manualNote?: string;
  planSuffix: ReactNode;
  onEdit: (provider: Provider) => void;
}) {
  const { t } = useTranslation();
  const { data, isSuccess, isError } = useQuery(
    managedAuthStatusQuery("codex_oauth"),
  );
  const account = accountId
    ? data?.accounts.find((item) => item.id === accountId)
    : undefined;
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
          <button
            type="button"
            className="shrink-0 text-body font-medium text-action-text hover:underline"
            onClick={() => onEdit(provider)}
          >
            {t("codex.chooseAccount", {
              defaultValue: "选择账号",
            })}
          </button>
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
  account: cardAccount,
  manualNote,
  planSuffix,
  fallback,
}: {
  providerName: string;
  /** 这张卡用的 GitHub 账号 */
  account: CardAccount;
  manualNote?: string;
  planSuffix: ReactNode;
  fallback: ReactNode;
}) {
  const { t } = useTranslation();
  const { data, isSuccess } = useQuery(
    managedAuthStatusQuery("github_copilot"),
  );
  const { accountId } = cardAccount;
  const account = accountId
    ? data?.accounts.find((item) => item.id === accountId)
    : undefined;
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

  // 卡上绑的号不在了：提示，不换成别的号
  if (cardAccount.binding === "explicit" && isSuccess) {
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
  account: cardAccount,
  manualNote,
  planSuffix,
  fallback,
}: {
  providerName: string;
  /** 这张卡用的 xAI 账号 */
  account: CardAccount;
  manualNote?: string;
  planSuffix: ReactNode;
  fallback: ReactNode;
}) {
  const { t } = useTranslation();
  const { data, isSuccess } = useQuery(xaiAuthStatusQuery);
  const { accountId } = cardAccount;
  const account = accountId
    ? data?.accounts.find((item) => item.id === accountId)
    : undefined;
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

  // 卡上绑的号不在了：提示，不换成别的号
  if (cardAccount.binding === "explicit" && isSuccess) {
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
