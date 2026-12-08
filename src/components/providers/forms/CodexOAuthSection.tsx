import React from "react";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectSeparator,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Loader2, Plus, AlertTriangle, RefreshCw } from "lucide-react";
import { useCodexOauth } from "./hooks/useCodexOauth";
import type { CodexLoginMethod } from "@/lib/api/auth";
import {
  ManagedAccountRemoveDialog,
  type ManagedAccountRemoveTarget,
} from "./ManagedAccountRemoveDialog";
import { useManagedAccountUsers } from "./hooks/useManagedAccountUsers";
import CodexOauthAccountQuota from "@/components/CodexOauthAccountQuota";
import { cn } from "@/lib/utils";
import { useAccountQuotaPlans } from "@/lib/query/accountPlans";
import {
  ManagedAccountsGroup,
  type GroupAccountRow,
} from "@/components/settings/auth/ManagedAccountsGroup";
import {
  signedInDate,
  withMonoToken,
} from "@/components/settings/auth/accountDetails";
import { authApi } from "@/lib/api";
import { toast } from "@/lib/toast";

const HOUR_MS = 60 * 60 * 1000;
const DAY_MS = 24 * HOUR_MS;

function formatTokenRemaining(
  expiresAtMs: number | null | undefined,
  nowMs: number,
  t: TFunction,
): { label: string; tone: "normal" | "warning" | "danger" } | null {
  if (expiresAtMs == null || expiresAtMs <= 0) return null;
  const remainingMs = expiresAtMs - nowMs;
  if (remainingMs <= 0) {
    return {
      tone: "danger",
      label: t("codexOauth.tokenExpired", { defaultValue: "Token 已过期" }),
    };
  }
  if (remainingMs < DAY_MS) {
    const hours = Math.floor(remainingMs / HOUR_MS);
    return hours >= 1
      ? {
          tone: "warning",
          label: t("codexOauth.tokenExpiresInHours", {
            defaultValue: "Token 约 {{hours}} 小时后过期",
            hours,
          }),
        }
      : {
          tone: "warning",
          label: t("codexOauth.tokenExpiresSoon", {
            defaultValue: "Token 即将过期",
          }),
        };
  }
  const days = Math.floor(remainingMs / DAY_MS);
  return {
    tone: "normal",
    label: t("codexOauth.tokenExpiresInDays", {
      defaultValue: "Token 约 {{days}} 天后过期",
      days,
    }),
  };
}

interface CodexOAuthSectionProps {
  className?: string;
  /** select 模式只展示账号选择和管理入口；manage 模式展示完整账号管理 */
  mode?: "manage" | "select";
  /** 是否展示每个账号的订阅额度 */
  showAccountQuota?: boolean;
  /** 当前选中的 ChatGPT 账号 ID */
  selectedAccountId?: string | null;
  /** 账号选择回调 */
  onAccountSelect?: (accountId: string | null) => void;
  /** 用户主动选择了登录方式；自动失效清理不会触发 */
  onSelectionConfirmed?: () => void;
  /** 已选账号自动失效；由父级清除与该选择关联的确认状态 */
  onSelectionInvalidated?: () => void;
  /** 打开账号管理入口 */
  onManageAccounts?: () => void;
  /** 账号选择字段标题；官方供应商可使用“登录方式” */
  selectionLabel?: string;
  /** 空选择项文案；默认表示使用托管认证的默认账号 */
  noneOptionLabel?: string;
  /** 空选择项的补充说明；仅由明确知道其含义的调用方提供 */
  noneOptionDescription?: string;
  /** 是否允许不绑定托管账号 */
  allowUnboundSelection?: boolean;
  /** 不绑定选项不依赖托管账号状态，可在状态加载失败时继续选择 */
  allowUnboundSelectionWithoutStatus?: boolean;
  /** 固定展示原生 Codex 当前登录，不允许改绑 */
  nativeLoginOnly?: boolean;
  /** 新建官方卡时不预选登录方式，要求用户明确选择 */
  requireExplicitSelection?: boolean;
  /** 是否开启 Codex FAST mode */
  fastModeEnabled?: boolean;
  /** FAST mode 切换回调 */
  onFastModeChange?: (enabled: boolean) => void;
  /** 授权中心里最后一组的「?」向上弹 */
  helpSide?: "top" | "bottom";
}

/**
 * Codex OAuth 认证区块
 *
 * 通过 OpenAI Device Code 流程登录 ChatGPT Plus/Pro 账号，
 * 用于将 Claude Code 请求反代到 Codex 后端 API。
 */
export const CodexOAuthSection: React.FC<CodexOAuthSectionProps> = ({
  className,
  mode = "manage",
  showAccountQuota = false,
  selectedAccountId,
  onAccountSelect,
  onSelectionConfirmed,
  onSelectionInvalidated,
  onManageAccounts,
  selectionLabel,
  noneOptionLabel,
  noneOptionDescription,
  allowUnboundSelection = true,
  allowUnboundSelectionWithoutStatus = false,
  nativeLoginOnly = false,
  requireExplicitSelection = false,
  fastModeEnabled = false,
  onFastModeChange,
  helpSide,
}) => {
  const { t, i18n } = useTranslation();
  const [loginMethod, setLoginMethod] =
    React.useState<CodexLoginMethod>("browser");

  const {
    accounts,
    defaultAccountId,
    isStatusSuccess,
    isStatusError,
    hasAnyAccount,
    pollingState,
    deviceCode,
    error,
    isPolling,
    isAddingAccount,
    isRemovingAccount,
    isSettingDefaultAccount,
    addAccount,
    reauthAccount,
    retryAuth,
    removeAccount,
    setDefaultAccount,
    cancelAuth,
    refetchStatus,
  } = useCodexOauth(loginMethod);
  const accountUsers = useManagedAccountUsers("codex_oauth", defaultAccountId);
  const [removeTarget, setRemoveTarget] =
    React.useState<ManagedAccountRemoveTarget | null>(null);
  const [refreshingAccountId, setRefreshingAccountId] = React.useState<
    string | null
  >(null);
  const [isBatchRefreshing, setIsBatchRefreshing] = React.useState(false);
  const refreshPendingRef = React.useRef(false);

  const handleRefreshAccountToken = async (
    accountId: string,
    login: string,
    force: boolean,
  ) => {
    if (refreshPendingRef.current || refreshingAccountId || isBatchRefreshing) {
      return;
    }
    refreshPendingRef.current = true;
    setRefreshingAccountId(accountId);
    try {
      const outcome = await authApi.refreshCodexOauthToken(accountId, {
        force,
      });
      switch (outcome.status) {
        case "refreshed":
          toast.success(
            t("codexOauth.tokenRefreshedToast", {
              defaultValue: "{{login}} 的 Token 已刷新（RT 已轮换）。",
              login,
            }),
          );
          break;
        case "adoptedFromCli":
          toast.success(
            t("codexOauth.tokenAdoptedCliToast", {
              defaultValue:
                "已从本机 Codex 同步 {{login}} 的新登录并刷新 Token。",
              login,
            }),
          );
          break;
        case "skippedCooldown":
          toast.info(
            t("codexOauth.tokenSkippedCooldownToast", {
              defaultValue:
                "{{login}} 刚刚刷新过，请约 {{seconds}} 秒后再强制刷新。",
              login,
              seconds: outcome.cooldownRemainingSecs ?? 60,
            }),
          );
          break;
        case "skippedFresh":
          toast.info(
            t("codexOauth.tokenSkippedFreshToast", {
              defaultValue: "{{login}} 的 Token 仍在有效期内，无需刷新。",
              login,
            }),
          );
          break;
        default:
          toast.error(
            outcome.requiresReauth
              ? t("codexOauth.tokenReauthRequiredToast", {
                  defaultValue: "{{login}} 的登录凭据已失效，请重新登录。",
                  login,
                })
              : t("codexOauth.tokenRefreshFailedToast", {
                  defaultValue: "刷新 {{login}} Token 失败：{{error}}",
                  login,
                  error: outcome.error ?? "",
                }),
          );
      }
    } catch (err) {
      toast.error(
        t("codexOauth.tokenRefreshFailedToast", {
          defaultValue: "刷新 {{login}} Token 失败：{{error}}",
          login,
          error: err instanceof Error ? err.message : String(err),
        }),
      );
    } finally {
      refreshPendingRef.current = false;
      setRefreshingAccountId(null);
      void refetchStatus();
    }
  };

  const handleBatchRefreshTokens = async () => {
    if (refreshPendingRef.current || isBatchRefreshing || refreshingAccountId) {
      return;
    }
    refreshPendingRef.current = true;
    setIsBatchRefreshing(true);
    try {
      const summary = await authApi.refreshAllCodexOauthTokens({
        force: false,
      });
      const counts = {
        refreshed: summary.refreshed,
        skipped: summary.skipped,
        failed: summary.failed,
      };
      if (summary.failed === 0 && summary.refreshed === 0) {
        toast.info(
          t("codexOauth.batchRefreshAllFreshToast", {
            defaultValue:
              "全部 {{total}} 个账号的 Token 均在有效期内，无需续期。",
            total: summary.total,
          }),
        );
      } else if (summary.failed > 0) {
        if (summary.rateLimited) {
          toast.warning(
            t("codexOauth.batchRefreshRateLimitedToast", {
              defaultValue:
                "触发限流（429），已中止其余账号：成功 {{refreshed}} 个，跳过 {{skipped}} 个，失败 {{failed}} 个。",
              ...counts,
            }),
          );
        } else {
          const firstFailed = summary.results.find(
            (r) => r.status === "failed",
          );
          toast.warning(
            firstFailed?.error
              ? t("codexOauth.batchRefreshFailedDetailToast", {
                  defaultValue:
                    "续期完成：成功 {{refreshed}} 个，跳过 {{skipped}} 个，失败 {{failed}} 个（{{login}}：{{error}}）。",
                  ...counts,
                  login: firstFailed.login,
                  error: firstFailed.error,
                })
              : t("codexOauth.batchRefreshSummaryToast", {
                  defaultValue:
                    "续期完成：成功 {{refreshed}} 个，跳过 {{skipped}} 个，失败 {{failed}} 个。",
                  ...counts,
                }),
          );
        }
      } else {
        toast.success(
          t("codexOauth.batchRefreshSummaryToast", {
            defaultValue:
              "续期完成：成功 {{refreshed}} 个，跳过 {{skipped}} 个，失败 {{failed}} 个。",
            ...counts,
          }),
        );
      }
    } catch (err) {
      toast.error(err instanceof Error ? err.message : String(err));
    } finally {
      refreshPendingRef.current = false;
      setIsBatchRefreshing(false);
      void refetchStatus();
    }
  };

  const handleAccountSelect = (value: string) => {
    if (value === "__manage_accounts__") {
      onManageAccounts?.();
      return;
    }
    onSelectionConfirmed?.();
    onAccountSelect?.(value === "none" ? null : value);
  };

  React.useEffect(() => {
    // Only clear a bound account when the status query has *successfully*
    // loaded and the account is genuinely gone. On a failed/pending query
    // `accounts` is an empty array, which must not silently unbind the
    // provider's managed account (that would corrupt the saved config).
    if (
      mode !== "select" ||
      !selectedAccountId ||
      !onAccountSelect ||
      !isStatusSuccess
    ) {
      return;
    }

    if (!accounts.some((account) => account.id === selectedAccountId)) {
      onSelectionInvalidated?.();
      onAccountSelect(null);
    }
  }, [
    accounts,
    isStatusSuccess,
    mode,
    onAccountSelect,
    onSelectionInvalidated,
    selectedAccountId,
  ]);

  const confirmRemove = () => {
    const target = removeTarget;
    setRemoveTarget(null);
    // 标题行没有「删除全部」，只会是单个账号
    if (target?.kind !== "one") return;
    removeAccount(target.accountId);
    if (selectedAccountId === target.accountId) {
      onSelectionInvalidated?.();
      onAccountSelect?.(null);
    }
  };

  // 升级前登录的旧账号没有持久化 id_token，需重新登录补全
  const selectedAccountNeedsReauth =
    !!selectedAccountId &&
    accounts.some(
      (account) => account.id === selectedAccountId && account.reauth_required,
    );
  const selectedAccount = accounts.find(
    (account) => account.id === selectedAccountId,
  );
  const accountChoicePlaceholder = t(
    "codexOauth.officialAccountPlaceholder",
    "请选择登录方式",
  );
  const accountSelectValue =
    requireExplicitSelection && !selectedAccountId
      ? "__official_account_required__"
      : (selectedAccountId ??
        (allowUnboundSelection ? "none" : "__managed_account_required__"));
  const isAccountSelectionPlaceholder =
    !selectedAccountId && (requireExplicitSelection || !allowUnboundSelection);
  const accountSelectLabel = isAccountSelectionPlaceholder
    ? accountChoicePlaceholder
    : selectedAccount?.login ||
      (selectedAccountId
        ? isStatusError
          ? t("codex.accountStatusUnavailable", "无法读取账号信息")
          : isStatusSuccess
            ? t("codex.boundAccountUnavailable", "绑定的账号不可用")
            : t("codex.accountLoading", "正在加载账号…")
        : undefined) ||
      (allowUnboundSelection
        ? (noneOptionLabel ?? t("codexOauth.useDefaultAccount", "使用默认账号"))
        : t("codexOauth.selectAccountPlaceholder", "选择一个 ChatGPT 账号"));

  const accountSelect = (isStatusSuccess ||
    (allowUnboundSelection && allowUnboundSelectionWithoutStatus)) &&
    onAccountSelect &&
    (mode === "select" || hasAnyAccount || noneOptionLabel) && (
      <div className="space-y-2.5">
        <Label className="text-sm font-medium text-fg-1">
          {selectionLabel ??
            (mode === "select"
              ? t("codexOauth.accountToUse", "使用的账号")
              : t("codexOauth.selectAccount", "选择账号"))}
        </Label>
        <Select
          value={accountSelectValue}
          onValueChange={handleAccountSelect}
          disabled={nativeLoginOnly}
        >
          <SelectTrigger
            className="h-10 min-w-0 rounded-lg bg-surface px-3 shadow-sm"
            aria-label={
              selectionLabel ?? t("codexOauth.accountToUse", "使用的账号")
            }
          >
            <span
              className={cn(
                "min-w-0 flex-1 truncate text-left text-sm font-medium tracking-tight",
                isAccountSelectionPlaceholder &&
                  "font-normal tracking-normal text-fg-2",
              )}
              title={selectedAccount?.login}
            >
              <SelectValue>{accountSelectLabel}</SelectValue>
            </span>
          </SelectTrigger>
          <SelectContent className="w-[var(--radix-select-trigger-width)] max-w-[var(--radix-select-content-available-width)]">
            {requireExplicitSelection && !selectedAccountId && (
              <SelectItem value="__official_account_required__" disabled>
                <span className="text-fg-2">{accountChoicePlaceholder}</span>
              </SelectItem>
            )}
            {!allowUnboundSelection && !selectedAccountId && (
              <SelectItem value="__managed_account_required__" disabled>
                <span className="text-fg-2">{accountChoicePlaceholder}</span>
              </SelectItem>
            )}
            {!nativeLoginOnly &&
              accounts.map((account, index) => (
                <React.Fragment key={account.id}>
                  <SelectItem
                    value={account.id}
                    className="min-w-0 overflow-hidden py-2 pl-6 [&>span:last-child]:min-w-0 [&>span:last-child]:flex-1 [&>span:last-child]:overflow-hidden"
                  >
                    <div className="flex min-w-0 items-center gap-2">
                      <span aria-hidden className="h-4 w-4 shrink-0" />
                      <span
                        className="min-w-0 truncate text-sm font-medium leading-5"
                        title={account.login}
                      >
                        {account.login}
                      </span>
                      {account.reauth_required && (
                        <span className="ml-1 inline-flex shrink-0 items-center gap-1 text-xs text-warning-text">
                          <AlertTriangle className="h-3 w-3" />
                          {t("codexOauth.reauthBadge", "需要重新登录")}
                        </span>
                      )}
                    </div>
                  </SelectItem>
                  {(index < accounts.length - 1 || onManageAccounts) && (
                    <SelectSeparator
                      data-account-divider="true"
                      className="mx-2 my-0 bg-border/60"
                    />
                  )}
                </React.Fragment>
              ))}
            {!nativeLoginOnly && onManageAccounts && (
              <SelectItem value="__manage_accounts__" className="py-2 pl-6">
                <div className="flex items-center gap-2">
                  <Plus className="h-4 w-4 shrink-0 text-fg-2" />
                  <span className="truncate text-sm font-medium leading-5">
                    {t(
                      "codexOauth.addOrManageAccounts",
                      "添加或管理 ChatGPT 账号…",
                    )}
                  </span>
                </div>
              </SelectItem>
            )}
            {allowUnboundSelection &&
              !nativeLoginOnly &&
              (accounts.length > 0 || onManageAccounts) && (
                <SelectSeparator className="my-1.5 bg-border" />
              )}
            {allowUnboundSelection && (
              <SelectItem
                value="none"
                className="min-w-0 overflow-hidden py-2 pl-6 [&>span:last-child]:min-w-0 [&>span:last-child]:flex-1 [&>span:last-child]:overflow-hidden"
              >
                <div className="flex min-w-0 items-center gap-2">
                  <span aria-hidden className="h-4 w-4 shrink-0" />
                  <span className="shrink-0 text-sm font-medium leading-5">
                    {noneOptionLabel ??
                      t("codexOauth.useDefaultAccount", "使用默认账号")}
                  </span>
                  {noneOptionDescription && (
                    <span className="min-w-0 truncate text-sm leading-5 text-fg-2">
                      {noneOptionDescription}
                    </span>
                  )}
                </div>
              </SelectItem>
            )}
          </SelectContent>
        </Select>
      </div>
    );

  const statusErrorBanner = isStatusError && (
    <div
      role="alert"
      className="flex items-center gap-2 rounded-md border border-transparent bg-danger-soft px-3 py-2 text-sm text-danger-text"
    >
      <AlertTriangle className="h-4 w-4 shrink-0" />
      <span className="min-w-0 flex-1">
        {t(
          "codexOauth.statusLoadFailed",
          "无法加载 ChatGPT 账号状态，请重试。",
        )}
      </span>
      <Button
        type="button"
        variant="outline"
        size="sm"
        className="h-7 shrink-0"
        onClick={() => void refetchStatus()}
      >
        <RefreshCw className="mr-1 h-3.5 w-3.5" />
        {t("codexOauth.retry", "重试")}
      </Button>
    </div>
  );

  // 授权中心第二行的套餐（额度查到才有）
  const plans = useAccountQuotaPlans(
    "codex_oauth",
    accounts.map((account) => account.id),
  );

  if (mode === "select") {
    return (
      <div className={`space-y-4 ${className || ""}`}>
        {statusErrorBanner}

        {!isStatusSuccess && !isStatusError && (
          <div className="flex items-center gap-2 text-sm text-fg-2">
            <Loader2 className="h-4 w-4 animate-spin" />
            {t("codexOauth.statusLoading", "正在加载...")}
          </div>
        )}

        {/* 账号选择器 */}
        {accountSelect}

        {/* 所选账号需重新登录的内联提示 */}
        {selectedAccountNeedsReauth && (
          <div className="flex items-start gap-2 rounded-md border border-transparent bg-warning-soft px-3 py-2 text-xs text-warning-text">
            <AlertTriangle className="mt-0.5 h-3.5 w-3.5 shrink-0 text-warning-text" />
            <div className="flex-1 leading-relaxed">
              {t(
                "codexOauth.reauthSelectHint",
                "该账号需重新登录以启用托管绑定。",
              )}
              {onManageAccounts && (
                <button
                  type="button"
                  onClick={onManageAccounts}
                  className="ml-1 font-medium underline underline-offset-2 hover:text-warning-text"
                >
                  {t("codexOauth.reauthNow", "立即重新登录")}
                </button>
              )}
            </div>
          </div>
        )}

        {onFastModeChange && (
          <div className="flex items-center justify-between rounded-md border bg-subtle p-3">
            <div className="space-y-1 pr-4">
              <Label className="text-sm font-medium">
                {t("codexOauth.fastMode", "FAST mode")}
              </Label>
              <p className="text-xs text-fg-2">
                {t("codexOauth.fastModeDescription", {
                  defaultValue:
                    'Send service_tier="priority" for lower latency. Turn it off if the ChatGPT Codex backend rejects the parameter.',
                })}
              </p>
            </div>
            <Switch
              checked={fastModeEnabled}
              onCheckedChange={onFastModeChange}
              aria-label={t("codexOauth.fastMode", "FAST mode")}
            />
          </div>
        )}
      </div>
    );
  }

  // ── 授权中心（manage） ──

  const nowMs = Date.now();
  const refreshBusy =
    Boolean(refreshingAccountId) ||
    isBatchRefreshing ||
    isAddingAccount ||
    isPolling ||
    isRemovingAccount;
  const rows: GroupAccountRow[] = accounts.map((account) => {
    const date = signedInDate(account.authenticated_at, i18n.language);
    const needsReauth = !!account.reauth_required;
    const isRefreshingThisAccount = refreshingAccountId === account.id;
    const tokenRemaining =
      !needsReauth && !isRefreshingThisAccount
        ? formatTokenRemaining(account.token_expires_at, nowMs, t)
        : null;
    const tokenNode = isRefreshingThisAccount ? (
      <span
        key="token-refreshing"
        className="inline-flex items-center gap-1 text-fg-2"
      >
        <Loader2 className="h-3 w-3 motion-safe:animate-spin" />
        {t("codexOauth.tokenRefreshing", {
          defaultValue: "正在刷新 Token…",
        })}
      </span>
    ) : tokenRemaining ? (
      <span
        key="token-remaining"
        title={
          account.token_expires_at
            ? new Date(account.token_expires_at).toLocaleString(i18n.language)
            : undefined
        }
        className={
          tokenRemaining.tone === "danger"
            ? "text-danger-text"
            : tokenRemaining.tone === "warning"
              ? "text-warning-text"
              : undefined
        }
      >
        {tokenRemaining.label}
      </span>
    ) : null;
    return {
      id: account.id,
      login: account.login,
      details: needsReauth
        ? [
            withMonoToken(
              t("authCenter.codexReauthNote", {
                defaultValue:
                  "缺少登录凭据（id_token），不能用于 Codex 托管绑定",
              }),
              "id_token",
            ),
          ]
        : [
            plans[account.id],
            date
              ? t("authCenter.signedInOn", {
                  defaultValue: "{{date}}登录",
                  date,
                })
              : null,
            tokenNode,
          ].filter(Boolean),
      isDefault: defaultAccountId === account.id,
      needsReauth,
      users: accountUsers([account.id]),
      extraMenuItems: !needsReauth
        ? [
            {
              id: "check-refresh-token",
              label: t("codexOauth.checkRefreshToken", {
                defaultValue: "检查并续期 Token",
              }),
              disabled: refreshBusy,
              onSelect: () => {
                void handleRefreshAccountToken(
                  account.id,
                  account.login,
                  false,
                );
              },
            },
            {
              id: "force-refresh-token",
              label: t("codexOauth.forceRefreshToken", {
                defaultValue: "强制刷新 RT",
              }),
              disabled: refreshBusy,
              onSelect: () => {
                void handleRefreshAccountToken(account.id, account.login, true);
              },
            },
          ]
        : undefined,
      quota:
        showAccountQuota && !needsReauth ? (
          <CodexOauthAccountQuota
            accountId={account.id}
            login={account.login}
          />
        ) : undefined,
    };
  });

  return (
    <ManagedAccountsGroup
      slug="chatgpt"
      name="ChatGPT"
      iconName="openai"
      help={t("authCenter.group.chatgptHelp", {
        defaultValue:
          "用于 Claude Code、Claude Desktop 的 ChatGPT 预设，以及 Codex 官方登录绑定。没指定账号的供应商用「默认」账号。",
      })}
      helpSide={helpSide}
      accounts={rows}
      status={isStatusError ? "error" : isStatusSuccess ? "ready" : "loading"}
      statusErrorText={t("codexOauth.statusLoadFailed", {
        defaultValue: "无法加载 ChatGPT 账号状态，请重试。",
      })}
      onRetryStatus={() => void refetchStatus()}
      emptyText={t("authCenter.empty", {
        defaultValue: "还没有登录 {{service}} 账号。",
        service: "ChatGPT",
      })}
      onAdd={addAccount}
      loginControl={
        <>
          {accounts.some((account) => !account.reauth_required) && (
            <Button
              type="button"
              variant="quiet"
              size="compact"
              className="gap-1.5"
              disabled={refreshBusy}
              onClick={() => void handleBatchRefreshTokens()}
            >
              <RefreshCw
                className={cn(
                  "h-3.5 w-3.5",
                  isBatchRefreshing && "motion-safe:animate-spin",
                )}
                strokeWidth={1.5}
              />
              {t("codexOauth.refreshAllTokens", {
                defaultValue: "续期 Token",
              })}
            </Button>
          )}
          <Select
            value={loginMethod}
            onValueChange={(value) => setLoginMethod(value as CodexLoginMethod)}
            disabled={isAddingAccount}
          >
            <SelectTrigger
              aria-label={t("codexOauth.loginMethod")}
              className="h-7 w-[136px]"
            >
              <SelectValue />
            </SelectTrigger>
            <SelectContent align="end">
              <SelectItem value="browser">
                {t("codexOauth.browserLogin")}
              </SelectItem>
              <SelectItem value="device_code">
                {t("codexOauth.deviceCodeLogin")}
              </SelectItem>
            </SelectContent>
          </Select>
        </>
      }
      canReauth
      onReauth={reauthAccount}
      onSetDefault={setDefaultAccount}
      settingDefault={isSettingDefaultAccount}
      onRemove={(accountId, login) =>
        setRemoveTarget({ kind: "one", accountId, login })
      }
      removing={isRemovingAccount}
      login={{
        starting: isAddingAccount && !isPolling,
        polling: isPolling,
        pollingState,
        deviceCode,
        error,
        onCancel: cancelAuth,
        onRetry: retryAuth,
      }}
    >
      <ManagedAccountRemoveDialog
        target={removeTarget}
        serviceName="ChatGPT"
        users={
          removeTarget
            ? accountUsers(
                removeTarget.kind === "one"
                  ? [removeTarget.accountId]
                  : removeTarget.accountIds,
              )
            : []
        }
        othersRemain={accounts.length > 1}
        pending={isRemovingAccount}
        onConfirm={confirmRemove}
        onCancel={() => setRemoveTarget(null)}
      />
    </ManagedAccountsGroup>
  );
};
