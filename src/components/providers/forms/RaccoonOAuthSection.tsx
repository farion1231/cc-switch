import React from "react";
import { useTranslation } from "react-i18next";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  AlertTriangle,
  ChevronDown,
  ChevronRight,
  ExternalLink,
  Gift,
  Loader2,
  Plus,
  RefreshCw,
  Settings2,
  Sparkles,
  User,
} from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { HoverTip } from "@/components/ui/hover-tip";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { toast } from "@/lib/toast";
import { authApi } from "@/lib/api";
import { useRaccoonOauth } from "./hooks/useRaccoonOauth";
import {
  ManagedAccountRemoveDialog,
  type ManagedAccountRemoveTarget,
} from "./ManagedAccountRemoveDialog";
import { useManagedAccountUsers } from "./hooks/useManagedAccountUsers";
import {
  ManagedAccountsGroup,
  type GroupAccountRow,
} from "@/components/settings/auth/ManagedAccountsGroup";
import { RaccoonAccountQuota } from "@/components/settings/auth/AccountQuota";
import { signedInDate } from "@/components/settings/auth/accountDetails";

interface RaccoonOAuthSectionProps {
  className?: string;
  /** select：供应商表单里（选账号 + 登录）；manage：授权中心里的小浣熊账号区。 */
  mode?: "manage" | "select";
  selectedAccountId?: string | null;
  onAccountSelect?: (accountId: string | null) => void;
  /** 表单里点「管理账号」打开授权中心的小浣熊分组。 */
  onManageAccounts?: () => void;
  helpSide?: "top" | "bottom";
}

function formatPoints(points: number, locale: string): string {
  try {
    return new Intl.NumberFormat(locale, { maximumFractionDigits: 0 }).format(
      points,
    );
  } catch {
    return String(points);
  }
}

export function formatRaccoonMultiplier(
  raw: string | null | undefined,
): string | null {
  if (!raw) return null;
  const trimmed = raw.trim();
  if (!trimmed) return null;
  const normalized = trimmed.replace(/^[xX×]\s*/, "");
  const num = Number(normalized);
  if (Number.isFinite(num) && num === 0) return "免费";
  if (Number.isFinite(num)) return `×${normalized}`;
  return `×${trimmed}`;
}

/** 浏览器回跳失败时手动粘贴完整回调链接（深链或 127.0.0.1 回调链接均可）。 */
function RaccoonPasteCallbackBox({ flowId }: { flowId: string }) {
  const { t } = useTranslation();
  const [expanded, setExpanded] = React.useState(false);
  const [value, setValue] = React.useState("");
  const [submitting, setSubmitting] = React.useState(false);
  const [submitted, setSubmitted] = React.useState(false);
  const [submitError, setSubmitError] = React.useState<string | null>(null);

  React.useEffect(() => {
    setExpanded(false);
    setValue("");
    setSubmitted(false);
    setSubmitError(null);
  }, [flowId]);

  const submit = async () => {
    const pasted = value.trim();
    if (!pasted || submitting || submitted) return;
    setSubmitting(true);
    setSubmitError(null);
    try {
      await authApi.raccoonOauthSubmitCallback(flowId, pasted);
      setSubmitted(true);
      // 结果已写入后端会话，useManagedAuth 的后台轮询会在下一次读取到并统一收尾
    } catch (error) {
      setSubmitError(error instanceof Error ? error.message : String(error));
    } finally {
      setSubmitting(false);
    }
  };

  if (!expanded) {
    return (
      <div className="text-center">
        <button
          type="button"
          onClick={() => setExpanded(true)}
          className="text-xs text-fg-2 underline-offset-2 hover:underline"
        >
          {t("raccoonOauth.pasteToggle", {
            defaultValue: "浏览器没有自动跳回？粘贴回调链接",
          })}
        </button>
      </div>
    );
  }

  return (
    <div className="space-y-2 rounded-md border border-border bg-surface p-3 text-left">
      <p className="text-xs leading-relaxed text-fg-2">
        {t("raccoonOauth.pasteHint", {
          defaultValue:
            "复制浏览器地址栏里的完整回调链接（含 code 和 state，http://127.0.0.1:… 或 office-raccoon://… 开头均可）。若页面一直停在官方客户端，请把地址栏链接复制过来。",
        })}
      </p>
      <div className="flex gap-2">
        <Input
          value={value}
          onChange={(event) => {
            setValue(event.target.value);
            if (submitError) setSubmitError(null);
          }}
          onKeyDown={(event) => {
            if (event.key === "Enter") {
              event.preventDefault();
              void submit();
            }
          }}
          placeholder="http://127.0.0.1:…/auth/callback?code=…&state=…"
          aria-label={t("raccoonOauth.pasteLabel", {
            defaultValue: "小浣熊回调链接",
          })}
          disabled={submitting || submitted}
          className="h-8 flex-1 font-mono text-xs"
        />
        <Button
          type="button"
          size="sm"
          disabled={!value.trim() || submitting || submitted}
          onClick={() => void submit()}
          className="h-8 shrink-0"
        >
          {(submitting || submitted) && (
            <Loader2 className="mr-1 h-3.5 w-3.5 animate-spin" />
          )}
          {t("raccoonOauth.pasteSubmit", { defaultValue: "提交" })}
        </Button>
      </div>
      {submitted && (
        <p className="text-xs text-success-text">
          {t("raccoonOauth.pasteSubmitted", {
            defaultValue: "回调链接已提交，正在完成登录…",
          })}
        </p>
      )}
      {submitError && <p className="text-xs text-danger-text">{submitError}</p>}
    </div>
  );
}

function RaccoonPollingBox({
  flowId,
  verificationUri,
  onCancel,
}: {
  flowId: string;
  verificationUri: string;
  onCancel: () => void;
}) {
  const { t } = useTranslation();
  return (
    <div className="space-y-3 rounded-lg border bg-subtle p-4">
      <div className="flex items-center justify-center gap-2 text-sm text-fg-2">
        <Loader2 className="h-4 w-4 animate-spin" />
        {t("raccoonOauth.waitingForAuth", {
          defaultValue: "等待小浣熊授权中…",
        })}
      </div>
      <p className="text-center text-xs leading-relaxed text-fg-3">
        {t("raccoonOauth.pendingNote", {
          defaultValue:
            "在浏览器里登录并确认授权后，同机浏览器会自动回跳本机完成登录。若授权页跳到了官方客户端或回调未到达，请展开下方手动粘贴回调链接。",
        })}
      </p>
      {verificationUri && (
        <div className="text-center">
          <a
            href={verificationUri}
            rel="noopener noreferrer"
            onClick={(event) => {
              event.preventDefault();
              void import("@/lib/api").then(({ settingsApi }) =>
                settingsApi
                  .openExternal(verificationUri)
                  .catch(() => undefined),
              );
            }}
            className="inline-flex max-w-full items-center gap-1 truncate text-xs text-fg-2 hover:underline"
          >
            <span className="truncate">
              {t("raccoonOauth.reopenAuthPage", {
                defaultValue: "重新打开授权页面",
              })}
            </span>
            <ExternalLink className="h-3 w-3 shrink-0" />
          </a>
        </div>
      )}
      <RaccoonPasteCallbackBox flowId={flowId} />
      <div className="text-center">
        <Button type="button" variant="ghost" size="sm" onClick={onCancel}>
          {t("common.cancel", "取消")}
        </Button>
      </div>
    </div>
  );
}

export const RaccoonOAuthSection: React.FC<RaccoonOAuthSectionProps> = ({
  className,
  mode,
  selectedAccountId,
  onAccountSelect,
  onManageAccounts,
  helpSide,
}) => {
  const { t, i18n } = useTranslation();
  const queryClient = useQueryClient();
  const {
    accounts,
    defaultAccountId,
    hasAnyAccount,
    isAuthenticated,
    isStatusSuccess,
    isStatusError,
    pollingState,
    deviceCode,
    error,
    lastCompletedLogin,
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
    logout,
    refetchStatus,
  } = useRaccoonOauth();
  const accountUsers = useManagedAccountUsers(
    "raccoon_oauth",
    defaultAccountId,
  );
  const [removeTarget, setRemoveTarget] =
    React.useState<ManagedAccountRemoveTarget | null>(null);
  const [claiming, setClaiming] = React.useState(false);
  const [showModels, setShowModels] = React.useState(false);
  const resolvedMode = mode ?? (onAccountSelect ? "select" : "manage");

  const claimRewards = async () => {
    const targets = accounts.filter((account) => !account.requires_reauth);
    if (!targets.length || claiming) return;
    setClaiming(true);
    try {
      let gained = 0;
      let claimedCount = 0;
      let alreadyCount = 0;
      const errors: string[] = [];
      for (const account of targets) {
        try {
          const result = await authApi.raccoonOauthClaimLoginReward(account.id);
          if (result.granted) {
            claimedCount += 1;
            gained += result.points;
          } else {
            alreadyCount += 1;
          }
        } catch (err) {
          errors.push(err instanceof Error ? err.message : String(err));
        }
      }
      await queryClient.invalidateQueries({
        queryKey: ["raccoon_oauth", "quota"],
      });
      if (errors.length > 0) {
        toast.error(
          t("raccoonOauth.grantPartialError", {
            claimed: claimedCount,
            already: alreadyCount,
            error: errors[0],
            defaultValue:
              "部分账号领取失败：{{error}}（成功 {{claimed}} 个，已领过 {{already}} 个）",
          }),
        );
      } else if (claimedCount > 0) {
        toast.success(
          t("raccoonOauth.grantSuccess", {
            claimed: claimedCount,
            points: formatPoints(gained, i18n.language),
            defaultValue:
              "领取成功：{{claimed}} 个账号共 +{{points}} 积分（一次性登录奖励）",
          }),
        );
      } else {
        toast.info(
          t("raccoonOauth.grantAlready", {
            already: alreadyCount,
            defaultValue:
              "{{already}} 个账号均已领取过一次性登录奖励（每日积分自动发放）",
          }),
        );
      }
    } finally {
      setClaiming(false);
    }
  };

  const modelsQuery = useQuery({
    queryKey: ["raccoon_oauth", "models_detailed", defaultAccountId],
    queryFn: () => authApi.getRaccoonOauthModelsDetailed(defaultAccountId),
    enabled: showModels && hasAnyAccount,
    staleTime: 5 * 60 * 1000,
    retry: 1,
  });

  const confirmRemove = () => {
    const target = removeTarget;
    setRemoveTarget(null);
    if (!target) return;
    if (target.kind === "all") {
      logout();
      return;
    }
    removeAccount(target.accountId);
    if (selectedAccountId === target.accountId) onAccountSelect?.(null);
  };

  const removeDialog = (
    <ManagedAccountRemoveDialog
      target={removeTarget}
      serviceName={t("raccoonOauth.serviceName", { defaultValue: "小浣熊" })}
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
      note={t("raccoonOauth.removeNote", {
        defaultValue:
          "只删除 CC Switch 里保存的小浣熊登录凭据，不会退出官方客户端；绑定该账号的供应商卡会改为跟随默认账号。",
      })}
      pending={isRemovingAccount}
      onConfirm={confirmRemove}
      onCancel={() => setRemoveTarget(null)}
    />
  );

  if (resolvedMode === "manage") {
    const rows: GroupAccountRow[] = accounts.map((account) => {
      const date = signedInDate(account.authenticated_at, i18n.language);
      const needsReauth = account.requires_reauth;
      return {
        id: account.id,
        login: account.login,
        avatarUrl: account.avatar_url,
        details: needsReauth
          ? [
              t("raccoonOauth.reauthNote", {
                defaultValue: "登录凭据已失效，用到它的供应商无法调用",
              }),
            ]
          : [
              date
                ? t("authCenter.signedInOn", {
                    defaultValue: "{{date}}登录",
                    date,
                  })
                : null,
            ].filter(Boolean),
        isDefault: defaultAccountId === account.id,
        needsReauth,
        users: accountUsers([account.id]),
        quota: needsReauth ? undefined : (
          <RaccoonAccountQuota accountId={account.id} login={account.login} />
        ),
      };
    });

    const pendingLogin = Boolean(pollingState === "polling" && deviceCode);

    return (
      <div className={className ?? ""}>
        <ManagedAccountsGroup
          slug="raccoon"
          name={t("raccoonOauth.serviceName", { defaultValue: "小浣熊" })}
          iconName="raccoon"
          help={t("authCenter.group.raccoonHelp", {
            defaultValue:
              "用于 Claude Code、Codex 的小浣熊预设（OpenAI Chat 协议经本地路由转换），按账号可用积分与模型目录调用。没指定账号的供应商用「默认」账号。",
          })}
          helpSide={helpSide}
          subtitle={t("raccoonOauth.subtitle", {
            defaultValue:
              "每日积分由小浣熊服务端自动发放；此处可领官方桌面端的一次性登录奖励（每号一次）。",
          })}
          accounts={rows}
          status={
            isStatusError ? "error" : isStatusSuccess ? "ready" : "loading"
          }
          statusErrorText={t("raccoonOauth.statusLoadFailed", {
            defaultValue: "无法加载小浣熊账号状态，请重试。",
          })}
          onRetryStatus={() => void refetchStatus()}
          emptyText={t("authCenter.empty", {
            defaultValue: "还没有登录 {{service}} 账号。",
            service: t("raccoonOauth.serviceName", { defaultValue: "小浣熊" }),
          })}
          onAdd={addAccount}
          loginControl={
            hasAnyAccount ? (
              <Button
                type="button"
                variant="outline"
                disabled={claiming || isPolling}
                onClick={() => void claimRewards()}
              >
                {claiming ? (
                  <Loader2 className="h-4 w-4 animate-spin" />
                ) : (
                  <Gift className="h-4 w-4" />
                )}
                {t("raccoonOauth.claimGrant", { defaultValue: "领登录奖励" })}
              </Button>
            ) : undefined
          }
          canReauth
          onReauth={(accountId) => reauthAccount(accountId)}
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
            completedLogin: lastCompletedLogin,
            pendingNote: t("raccoonOauth.groupPendingNote", {
              defaultValue:
                "已在浏览器打开小浣熊官方授权页；同机授权后会自动完成登录。若浏览器没有跳回本机，展开下方手动粘贴回调链接。",
            }),
            extra:
              pendingLogin && deviceCode ? (
                <div className="w-full space-y-2 text-left">
                  {deviceCode.verification_uri && (
                    <div className="flex items-center justify-between gap-2 text-xs text-fg-3">
                      <span className="truncate">
                        {t("raccoonOauth.callbackTarget", {
                          uri:
                            new URL(
                              deviceCode.verification_uri,
                            ).searchParams.get("redirect") || "",
                          defaultValue: "回调地址：{{uri}}",
                        })}
                      </span>
                    </div>
                  )}
                  <RaccoonPasteCallbackBox flowId={deviceCode.device_code} />
                </div>
              ) : undefined,
          }}
        >
          {removeDialog}
        </ManagedAccountsGroup>

        {hasAnyAccount && (
          <div className="mt-3 rounded-lg border border-border">
            <div className="flex items-center justify-between px-3 py-2">
              <button
                type="button"
                onClick={() => setShowModels((prev) => !prev)}
                className="flex items-center gap-1.5 text-sm font-medium text-fg-1"
              >
                {showModels ? (
                  <ChevronDown className="h-4 w-4" />
                ) : (
                  <ChevronRight className="h-4 w-4" />
                )}
                {t("raccoonOauth.modelsTitle", {
                  defaultValue: "模型目录与计费倍率",
                })}
              </button>
              {showModels && (
                <HoverTip
                  content={t("common.refresh", { defaultValue: "刷新" })}
                >
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon"
                    className="h-7 w-7"
                    disabled={modelsQuery.isFetching}
                    onClick={() => void modelsQuery.refetch()}
                    aria-label={t("common.refresh", { defaultValue: "刷新" })}
                  >
                    <RefreshCw
                      className={
                        modelsQuery.isFetching
                          ? "h-3.5 w-3.5 animate-spin"
                          : "h-3.5 w-3.5"
                      }
                    />
                  </Button>
                </HoverTip>
              )}
            </div>
            {showModels && (
              <div className="border-t border-border px-3 py-2">
                {modelsQuery.isLoading || modelsQuery.isFetching ? (
                  <div className="flex items-center justify-center gap-2 py-4 text-xs text-fg-3">
                    <Loader2 className="h-3.5 w-3.5 animate-spin" />
                    {t("raccoonOauth.loadingModels", {
                      defaultValue: "正在拉取模型目录…",
                    })}
                  </div>
                ) : modelsQuery.isError ? (
                  <div className="flex items-center justify-between gap-2 py-2 text-xs text-danger-text">
                    <span className="truncate">
                      {modelsQuery.error instanceof Error
                        ? modelsQuery.error.message
                        : String(modelsQuery.error)}
                    </span>
                    <Button
                      type="button"
                      variant="ghost"
                      size="sm"
                      onClick={() => void modelsQuery.refetch()}
                    >
                      {t("common.retry", { defaultValue: "重试" })}
                    </Button>
                  </div>
                ) : (
                  <div className="max-h-56 space-y-1 overflow-y-auto">
                    {(modelsQuery.data ?? []).map((model) => {
                      const multiplier = formatRaccoonMultiplier(
                        model.billingMultiplier,
                      );
                      return (
                        <div
                          key={model.id}
                          className="flex items-center justify-between gap-3 rounded px-1.5 py-1 text-xs hover:bg-subtle"
                        >
                          <div className="min-w-0">
                            <div className="truncate font-medium text-fg-1">
                              {model.name}
                            </div>
                            <div className="truncate font-mono text-[11px] text-fg-3">
                              {model.id}
                            </div>
                          </div>
                          <div className="flex shrink-0 items-center gap-2 text-fg-3">
                            <span>
                              {model.contextWindow >= 1_000_000
                                ? `${(model.contextWindow / 1_000_000).toFixed(1)}M`
                                : `${Math.round(model.contextWindow / 1000)}K`}
                            </span>
                            {multiplier && (
                              <Badge
                                variant="secondary"
                                className="text-[11px]"
                              >
                                {multiplier}
                              </Badge>
                            )}
                          </div>
                        </div>
                      );
                    })}
                  </div>
                )}
              </div>
            )}
          </div>
        )}
      </div>
    );
  }

  // select 模式：供应商表单里选账号 + 快捷登录
  const usableAccounts = accounts.filter((account) => !account.requires_reauth);

  return (
    <div className={"space-y-3 " + (className ?? "")}>
      <div className="flex items-center justify-between gap-2">
        <Label>
          {t("raccoonOauth.authStatus", { defaultValue: "小浣熊账号认证" })}
        </Label>
        <div className="flex items-center gap-1.5">
          <Badge
            variant={isAuthenticated ? "default" : "secondary"}
            className={
              isAuthenticated
                ? "bg-success hover:bg-success"
                : hasAnyAccount
                  ? "border-warning text-warning-text"
                  : ""
            }
          >
            {isAuthenticated
              ? t("raccoonOauth.accountCount", {
                  total: usableAccounts.length,
                  defaultValue: `${usableAccounts.length} 个可用账号`,
                })
              : hasAnyAccount
                ? t("raccoonOauth.reauthRequired", {
                    defaultValue: "需要重新登录",
                  })
                : t("raccoonOauth.notAuthenticated", {
                    defaultValue: "未登录",
                  })}
          </Badge>
          {onManageAccounts && (
            <Button
              type="button"
              variant="ghost"
              size="sm"
              className="h-7 px-2 text-xs"
              onClick={onManageAccounts}
            >
              <Settings2 className="mr-1 h-3.5 w-3.5" />
              {t("raccoonOauth.manageAccounts", { defaultValue: "管理账号" })}
            </Button>
          )}
        </div>
      </div>

      {accounts.length > 0 && onAccountSelect && (
        <div className="space-y-1.5">
          <Label className="text-xs text-fg-2">
            {t("raccoonOauth.selectAccount", { defaultValue: "使用账号" })}
          </Label>
          <Select
            value={selectedAccountId || "none"}
            onValueChange={(value) =>
              onAccountSelect(value === "none" ? null : value)
            }
          >
            <SelectTrigger
              aria-label={t("raccoonOauth.selectAccount", {
                defaultValue: "使用账号",
              })}
            >
              <SelectValue
                placeholder={t("raccoonOauth.selectAccountPlaceholder", {
                  defaultValue: "选择小浣熊账号",
                })}
              />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="none">
                {t("raccoonOauth.useDefaultAccount", {
                  defaultValue: "跟随默认账号",
                })}
              </SelectItem>
              {accounts.map((account) => (
                <SelectItem
                  key={account.id}
                  value={account.id}
                  disabled={account.requires_reauth}
                >
                  <span className="flex items-center gap-2">
                    {account.requires_reauth ? (
                      <AlertTriangle className="h-3.5 w-3.5 text-warning-text" />
                    ) : (
                      <User className="h-3.5 w-3.5 text-fg-2" />
                    )}
                    <span>{account.login}</span>
                    {defaultAccountId === account.id && (
                      <span className="text-xs text-fg-3">
                        (
                        {t("raccoonOauth.defaultTag", { defaultValue: "默认" })}
                        )
                      </span>
                    )}
                    {account.requires_reauth && (
                      <span className="text-xs text-warning-text">
                        (
                        {t("raccoonOauth.expiredTag", {
                          defaultValue: "已失效",
                        })}
                        )
                      </span>
                    )}
                  </span>
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
      )}

      {isPolling && deviceCode ? (
        <RaccoonPollingBox
          flowId={deviceCode.device_code}
          verificationUri={deviceCode.verification_uri}
          onCancel={cancelAuth}
        />
      ) : (
        <Button
          type="button"
          variant="outline"
          className="w-full"
          disabled={isAddingAccount}
          onClick={addAccount}
        >
          {hasAnyAccount ? (
            <Plus className="h-4 w-4" />
          ) : (
            <Sparkles className="h-4 w-4" />
          )}
          {hasAnyAccount
            ? t("raccoonOauth.addOrReauth", {
                defaultValue: "添加小浣熊账号 / 重新登录",
              })
            : t("raccoonOauth.login", { defaultValue: "登录小浣熊账号" })}
        </Button>
      )}

      {pollingState === "error" && error && (
        <p className="text-xs text-danger-text">{error}</p>
      )}

      {removeDialog}
    </div>
  );
};
