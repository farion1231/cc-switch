import React, { useEffect, useId, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "@/lib/toast";
import {
  CircleAlert,
  Copy,
  ExternalLink,
  Link2,
  Loader2,
  MoreHorizontal,
  Plus,
  RefreshCw,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { HelpTip } from "@/components/ui/help-tip";
import { HoverTip } from "@/components/ui/hover-tip";
import { Notice } from "@/components/ui/notice";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { ManagedAccountUsage } from "@/components/providers/forms/ManagedAccountRemoveDialog";
import type { ManagedAccountUser } from "@/lib/managedAccountUsage";
import type {
  ManagedAuthAccount,
  ManagedAuthDeviceCodeResponse,
} from "@/lib/api";
import { copyText } from "@/lib/clipboard";
import { settingsApi } from "@/lib/api";
import { readAuthOpenBrowser } from "@/lib/authLoginLink";
import { cn } from "@/lib/utils";
import { ProviderIcon } from "@/components/ProviderIcon";

export interface GroupAccountMenuItem {
  id: string;
  label: string;
  disabled?: boolean;
  onSelect: () => void;
}

export interface GroupAccountRow {
  id: string;
  login: string;
  avatarUrl?: string | null;
  /** 第二行的片段，用「·」连起来：套餐、域名、登录日期；需要重新登录时是原因 */
  details: React.ReactNode[];
  isDefault: boolean;
  needsReauth: boolean;
  /** 在用这个账号的供应商（第三行写「N 个供应商在用」，悬停列名字） */
  users: ManagedAccountUser[];
  /** 右侧的额度（AccountQuotaColumn）；需要重新登录的账号不传 */
  quota?: React.ReactNode;
  /** ⋯ 菜单里附加的操作项（排在「重新登录」之前） */
  extraMenuItems?: GroupAccountMenuItem[];
  /** ⋯ 里删除项的文案（Kimi Code 自己的登录是「移出列表」） */
  removeLabel?: string;
  /** 删除项不能点的原因（Kimi 正在用的号要先切走），照常列出、原因写在下面 */
  removeDisabledReason?: string;
}

export interface GroupLoginFlow {
  /** 正在向服务要验证码（还没拿到） */
  starting: boolean;
  /** 已拿到验证码，等用户在浏览器里授权 */
  polling: boolean;
  pollingState: "idle" | "polling" | "success" | "error";
  deviceCode: Pick<
    ManagedAuthDeviceCodeResponse,
    "user_code" | "verification_uri"
  > | null;
  error: string | null;
  onCancel: () => void;
  /** 等待块里取消按钮的文案（CodeBuddy 退出过原登录时是「恢复原来的登录」） */
  cancelLabel?: string;
  onRetry: () => void;
  /** 没有验证码时等待块里的说明（默认是「已在浏览器打开登录页」；CodeBuddy 是在终端里登录） */
  pendingNote?: string;
  /** 等待块里「重新打开」按钮的文案和动作（默认重新打开登录页） */
  reopenLabel?: string;
  onReopen?: () => void;
  /** 等待块里浏览器说明下面的附加内容（Claude 官方账号：浏览器回不到本机时粘贴代码） */
  extra?: React.ReactNode;
  /** 最近一次完成的登录（用于校验重登是否登回目标账号） */
  completedLogin?: {
    account: Pick<ManagedAuthAccount, "id" | "login">;
    created: boolean;
  } | null;
}

interface ManagedAccountsGroupProps {
  /** DOM id 前缀 */
  slug: string;
  name: string;
  /** ProviderIcon 的图标名（githubcopilot / openai / xai） */
  iconName: string;
  /** 「?」里的说明：这个服务的账号用在哪些预设上、没指定账号时用哪个 */
  help: string;
  helpSide?: "top" | "bottom";
  accounts: GroupAccountRow[];
  status: "loading" | "error" | "ready";
  statusErrorText: string;
  onRetryStatus: () => void;
  /** 标题行下面的提示（Copilot 旧数据迁移失败） */
  notice?: React.ReactNode;
  /** 不能登录的原因（Claude 官方账号：配置目录在 WSL 里）：「添加账号」「重新登录」置灰，原因显示在标题行下面 */
  loginDisabledReason?: string;
  emptyText: string;
  /** 标题行的「添加账号」，有没有账号都在（Copilot 先打开部署类型选择） */
  onAdd: () => void;
  /** Copilot 选部署类型的那块；有它时不显示空状态那行 */
  chooser?: React.ReactNode;
  /** 放在「添加账号」左边的控件（ChatGPT 的登录方式） */
  loginControl?: React.ReactNode;
  /** 「默认」徽标和 ⋯ 里「设为默认」的文案（Antigravity 是「agy 在用」「切换 agy 到这个账号」） */
  defaultLabel?: string;
  setDefaultLabel?: string;
  /** ⋯ 里有没有「重新登录」（Copilot 没有） */
  canReauth: boolean;
  /** 只给「需要重新登录」的账号显示（Claude 官方账号：重新登录会替换掉原来的登录，凭据好好的时候不该点到） */
  reauthOnlyWhenExpired?: boolean;
  onReauth: (accountId: string) => void;
  /** 不传就没有「设为默认」（Claude 官方账号用哪个号由卡片决定；CodeBuddy 在供应商列表里切换） */
  onSetDefault?: (accountId: string) => void;
  settingDefault: boolean;
  onRemove: (accountId: string, login: string) => void;
  removing: boolean;
  login: GroupLoginFlow;
  /** 确认框等 */
  children?: React.ReactNode;
}

const PILL =
  "inline-flex h-[18px] shrink-0 items-center rounded-full px-1.5 text-badge";

/**
 * 授权中心的一个服务（v7 Auth 画板）：标题行（图标、名字、「?」、添加账号），
 * 每个账号一行（头像、名字 + 默认 / 需要重新登录、第二行、在用的供应商、额度、⋯），空状态，
 * 登录等待块。删账号走确认框（列出受影响的供应商），由调用方传进 children。
 */
export function ManagedAccountsGroup({
  slug,
  name,
  iconName,
  help,
  helpSide,
  accounts,
  status,
  statusErrorText,
  onRetryStatus,
  notice,
  loginDisabledReason,
  emptyText,
  onAdd,
  chooser,
  loginControl,
  defaultLabel,
  setDefaultLabel,
  canReauth,
  reauthOnlyWhenExpired = false,
  onReauth,
  onSetDefault,
  settingDefault,
  onRemove,
  removing,
  login,
  children,
}: ManagedAccountsGroupProps) {
  const { t } = useTranslation();
  const pendingId = `auth-pending-${slug}`;
  // 正在重新登录哪个账号（等待块的标题、成功后的 toast 用）
  const [reauthTarget, setReauthTarget] = useState<{
    id: string;
    login: string;
  } | null>(null);
  const busy = login.starting || login.polling;
  const blockedId = `auth-blocked-${slug}`;
  const loginBlocked = Boolean(loginDisabledReason);

  const targetAccount = reauthTarget
    ? accounts.find((account) => account.id === reauthTarget.id)
    : undefined;

  // 登录成功的 toast：pollingState 走到 success 时报一次
  const prevPolling = useRef(login.pollingState);
  useEffect(() => {
    const prev = prevPolling.current;
    prevPolling.current = login.pollingState;
    if (prev === "success" || login.pollingState !== "success") return;
    const completed = login.completedLogin;
    if (reauthTarget) {
      if (!completed || completed.account.id === reauthTarget.id) {
        toast.success(
          t("authCenter.toast.reauthed", {
            defaultValue: "{{login}} 已重新登录。",
            login:
              completed?.account.login ??
              targetAccount?.login ??
              reauthTarget.login,
          }),
        );
      } else {
        const values = {
          target: targetAccount?.login ?? reauthTarget.login,
          login: completed.account.login,
        };
        toast.warning(
          completed.created
            ? t("authCenter.toast.reauthOtherAdded", {
                defaultValue:
                  "登录的不是 {{target}}，已把 {{login}} 作为新账号收录。",
                ...values,
              })
            : t("authCenter.toast.reauthOtherUpdated", {
                defaultValue:
                  "登录的不是 {{target}}，{{login}} 已在列表里，副本已更新。",
                ...values,
              }),
        );
      }
    } else {
      toast.success(
        t("authCenter.toast.added", {
          defaultValue: "已添加 {{service}} 账号。",
          service: name,
        }),
      );
    }
    setReauthTarget(null);
  }, [
    login.completedLogin,
    login.pollingState,
    name,
    reauthTarget,
    t,
    targetAccount,
  ]);

  const add = () => {
    if (busy || loginBlocked) return;
    setReauthTarget(null);
    onAdd();
  };

  const reauth = (accountId: string) => {
    if (busy || loginBlocked) return;
    const account = accounts.find((item) => item.id === accountId);
    setReauthTarget({ id: accountId, login: account?.login ?? accountId });
    onReauth(accountId);
  };

  const cancel = () => {
    setReauthTarget(null);
    login.onCancel();
  };

  const pendingTitle = reauthTarget
    ? t("authCenter.pending.reauth", {
        defaultValue: "重新登录 {{login}} · 等待授权中…",
        login: targetAccount?.login ?? reauthTarget.login,
      })
    : t("authCenter.pending.add", {
        defaultValue: "添加 {{service}} 账号 · 等待授权中…",
        service: name,
      });

  const copyCode = async () => {
    if (!login.deviceCode?.user_code) return;
    try {
      await copyText(login.deviceCode.user_code);
      toast.success(
        t("authCenter.pending.copied", { defaultValue: "验证码已复制。" }),
      );
    } catch (e) {
      console.debug("[AuthCenter] Failed to copy user code:", e);
    }
  };

  // 这次登录开始时有没有打开浏览器（授权中心的开关），换一次登录链接才重新读：
  // 中途拨开关不改这次的说明
  const verificationUri = login.deviceCode?.verification_uri;
  const linkOnly = useMemo(
    () => Boolean(verificationUri) && !readAuthOpenBrowser(),
    [verificationUri],
  );

  const copyLink = async () => {
    const uri = login.deviceCode?.verification_uri;
    if (!uri) return;
    try {
      await copyText(uri);
      toast.success(
        t("authCenter.pending.linkCopied", {
          defaultValue: "登录链接已复制。",
        }),
      );
    } catch (e) {
      console.debug("[AuthCenter] Failed to copy login link:", e);
    }
  };

  const openPage = () => {
    const uri = login.deviceCode?.verification_uri;
    if (uri) void settingsApi.openExternal(uri);
  };

  const ready = status === "ready";
  const showEmpty = ready && accounts.length === 0 && !busy && !chooser;

  return (
    <section
      aria-label={name}
      className="auth-group shrink-0 rounded-panel border border-border bg-surface"
    >
      <div className="flex h-[52px] items-center gap-3 pe-2.5 ps-4">
        <span
          aria-hidden="true"
          className="flex h-7 w-7 shrink-0 items-center justify-center text-fg-1"
        >
          <ProviderIcon icon={iconName} name={name} size={20} />
        </span>
        <div className="flex min-w-0 flex-1 items-center gap-0.5">
          <h2 className="m-0 truncate text-strong font-semibold text-fg-1">
            {name}
          </h2>
          <HelpTip
            title={t("authCenter.group.helpTitle", {
              defaultValue: "{{service}} 账号怎么用",
              service: name,
            })}
            side={helpSide}
          >
            {help}
          </HelpTip>
        </div>
        {ready && loginControl}
        {ready && (
          <Button
            type="button"
            id={`auth-add-${slug}`}
            variant="neutral"
            size="compact"
            className="gap-1.5 pe-3 ps-2.5"
            aria-disabled={busy || loginBlocked || undefined}
            aria-describedby={
              busy ? pendingId : loginBlocked ? blockedId : undefined
            }
            onClick={add}
          >
            <Plus className="h-3.5 w-3.5" strokeWidth={2} />
            {t("authCenter.addAccount", { defaultValue: "添加账号" })}
          </Button>
        )}
      </div>

      {notice && <div className="px-3 pb-3">{notice}</div>}
      {loginDisabledReason && (
        <div id={blockedId} className="px-3 pb-3">
          <Notice tone="warning" title={loginDisabledReason} />
        </div>
      )}

      {status === "loading" && (
        <div className="flex items-center gap-2 border-t border-border py-3.5 pe-3 ps-4 text-caption text-fg-2">
          <Loader2 className="h-3.5 w-3.5 motion-safe:animate-spin" />
          {t("authCenter.statusLoading", { defaultValue: "正在加载账号…" })}
        </div>
      )}

      {status === "error" && (
        <div className="flex items-center gap-3 border-t border-border py-3 pe-3 ps-4">
          <CircleAlert
            aria-hidden="true"
            strokeWidth={1.5}
            className="h-4 w-4 shrink-0 text-danger-text"
          />
          <span className="min-w-0 flex-1 text-caption text-fg-1">
            {statusErrorText}
          </span>
          <Button
            type="button"
            variant="neutral"
            size="compact"
            onClick={onRetryStatus}
          >
            <RefreshCw className="h-3.5 w-3.5" strokeWidth={1.5} />
            {t("authCenter.retry", { defaultValue: "重试" })}
          </Button>
        </div>
      )}

      {ready &&
        accounts.map((account) => (
          <AccountRow
            key={account.id}
            account={account}
            defaultLabel={defaultLabel}
            setDefaultLabel={setDefaultLabel}
            canReauth={
              canReauth && (!reauthOnlyWhenExpired || account.needsReauth)
            }
            busy={busy}
            pendingId={pendingId}
            loginBlockedId={loginBlocked ? blockedId : undefined}
            settingDefault={settingDefault}
            removing={removing}
            onReauth={reauth}
            onSetDefault={onSetDefault}
            onRemove={onRemove}
          />
        ))}

      {showEmpty && (
        <div className="border-t border-border py-3.5 pe-3 ps-4 text-caption text-fg-2">
          {emptyText}
        </div>
      )}

      {chooser}

      <div role="status">
        {busy && (
          <div className="mx-3 mb-3 flex flex-col gap-2 rounded-[8px] bg-subtle px-3.5 py-3">
            <div className="flex items-center gap-2">
              <Loader2
                aria-hidden="true"
                className="h-[15px] w-[15px] shrink-0 text-fg-2 motion-safe:animate-spin"
              />
              <span
                id={pendingId}
                className="min-w-0 flex-1 text-body font-medium text-fg-1"
              >
                {pendingTitle}
              </span>
              <Button
                type="button"
                variant="neutral"
                size="compact"
                onClick={cancel}
              >
                {login.cancelLabel ??
                  t("common.cancel", { defaultValue: "取消" })}
              </Button>
            </div>
            {login.deviceCode && !login.deviceCode.user_code && (
              <div className="flex flex-wrap items-center gap-2 text-caption text-fg-2">
                <span className="min-w-0 flex-1">
                  {login.pendingNote ??
                    (linkOnly
                      ? t("authCenter.pending.linkNote", {
                          defaultValue:
                            "登录链接已复制。在你要用的浏览器里打开，登录并同意授权后这里会自动更新。",
                        })
                      : t("authCenter.pending.browserNote", {
                          defaultValue:
                            "已在浏览器打开 {{service}} 的登录页，登录并同意授权后这里会自动更新。",
                          service: name,
                        }))}
                </span>
                {verificationUri && (
                  <Button
                    type="button"
                    variant="quiet"
                    size="compact"
                    className="gap-1"
                    onClick={() => void copyLink()}
                  >
                    <Copy className="h-3.5 w-3.5" strokeWidth={1.5} />
                    {t("authCenter.pending.copyLink", {
                      defaultValue: "复制登录链接",
                    })}
                  </Button>
                )}
                {(login.onReopen || !linkOnly) && (
                  <Button
                    type="button"
                    variant="quiet"
                    size="compact"
                    className="gap-1"
                    onClick={login.onReopen ?? openPage}
                  >
                    <ExternalLink className="h-3.5 w-3.5" strokeWidth={1.5} />
                    {login.reopenLabel ??
                      t("authCenter.pending.reopen", {
                        defaultValue: "重新打开登录页",
                      })}
                  </Button>
                )}
              </div>
            )}
            {login.deviceCode && !login.deviceCode.user_code && login.extra}
            {login.deviceCode?.user_code && (
              <>
                <div className="flex flex-wrap items-center gap-2 text-caption text-fg-2">
                  <span>
                    {t("authCenter.pending.enterCode", {
                      defaultValue: "在浏览器中输入验证码：",
                    })}
                  </span>
                  <code className="inline-flex h-7 items-center rounded-control border border-border-strong bg-surface px-2.5 font-mono text-section tracking-[1px] text-fg-1">
                    {login.deviceCode.user_code}
                  </code>
                  <HoverTip
                    content={t("authCenter.pending.copy", {
                      defaultValue: "复制验证码",
                    })}
                  >
                    <Button
                      type="button"
                      variant="quiet"
                      size="icon-compact"
                      aria-label={t("authCenter.pending.copy", {
                        defaultValue: "复制验证码",
                      })}
                      onClick={() => void copyCode()}
                    >
                      <Copy className="h-3.5 w-3.5" strokeWidth={1.5} />
                    </Button>
                  </HoverTip>
                  <HoverTip
                    content={t("authCenter.pending.copyLink", {
                      defaultValue: "复制登录链接",
                    })}
                  >
                    <Button
                      type="button"
                      variant="quiet"
                      size="icon-compact"
                      aria-label={t("authCenter.pending.copyLink", {
                        defaultValue: "复制登录链接",
                      })}
                      onClick={() => void copyLink()}
                    >
                      <Link2 className="h-3.5 w-3.5" strokeWidth={1.5} />
                    </Button>
                  </HoverTip>
                  {!linkOnly && (
                    <HoverTip
                      content={t("authCenter.pending.open", {
                        defaultValue: "打开授权页面",
                      })}
                    >
                      <Button
                        type="button"
                        variant="quiet"
                        size="icon-compact"
                        aria-label={t("authCenter.pending.open", {
                          defaultValue: "打开授权页面",
                        })}
                        onClick={openPage}
                      >
                        <ExternalLink
                          className="h-3.5 w-3.5"
                          strokeWidth={1.5}
                        />
                      </Button>
                    </HoverTip>
                  )}
                </div>
                <span className="text-caption text-fg-2">
                  {linkOnly
                    ? t("authCenter.pending.linkCodeNote", {
                        defaultValue:
                          "登录链接已复制。在你要用的浏览器里打开并输入验证码，完成后这里会自动更新。注意 {{service}} 的使用条款。",
                        service: name,
                      })
                    : t("authCenter.pending.note", {
                        defaultValue:
                          "已在浏览器打开授权页面，完成后这里会自动更新。注意 {{service}} 的使用条款。",
                        service: name,
                      })}
                </span>
              </>
            )}
          </div>
        )}
        {!busy && login.pollingState === "error" && login.error && (
          <div className="mx-3 mb-3">
            <Notice
              tone="danger"
              title={t("authCenter.loginFailed", {
                defaultValue: "登录没有完成",
              })}
              actions={
                <>
                  <Button
                    type="button"
                    variant="neutral"
                    size="compact"
                    onClick={login.onRetry}
                  >
                    {t("authCenter.retry", { defaultValue: "重试" })}
                  </Button>
                  <Button
                    type="button"
                    variant="quiet"
                    size="compact"
                    onClick={cancel}
                  >
                    {t("common.close", { defaultValue: "关闭" })}
                  </Button>
                </>
              }
            >
              <span className="[overflow-wrap:anywhere]">{login.error}</span>
            </Notice>
          </div>
        )}
      </div>

      {children}
    </section>
  );
}

const AVATAR_RETRY_DELAYS_MS = [1000, 3000] as const;

type AvatarLoadState = {
  url: string;
  attempt: number;
  status: "loading" | "waiting" | "failed";
};

/**
 * 头像加载状态：URL 变化时重置失败标记；加载失败后先回退到占位内容，
 * 静默退避重试最多 2 次，耗尽后停留在占位内容。
 */
export function useAvatarImage(avatarUrl?: string | null) {
  const url = avatarUrl?.trim() || null;
  const [state, setState] = useState<AvatarLoadState | null>(null);

  // URL 变化时立刻丢弃旧地址状态，避免 A -> B -> A 残留旧的失败/重试记录
  if (state && state.url !== url) {
    setState(null);
  }
  const active = url && state?.url === url ? state : null;
  const attempt = active?.attempt ?? 0;
  const status = active?.status ?? "loading";

  useEffect(() => {
    if (!url || status !== "waiting") return;
    const delay = AVATAR_RETRY_DELAYS_MS[attempt];
    if (delay === undefined) return;
    const timer = window.setTimeout(() => {
      setState((prev) =>
        prev?.url === url &&
        prev.status === "waiting" &&
        prev.attempt === attempt
          ? { url, attempt: attempt + 1, status: "loading" }
          : prev,
      );
    }, delay);
    return () => window.clearTimeout(timer);
  }, [attempt, status, url]);

  const onError = () => {
    if (!url) return;
    setState((prev) => {
      const currentAttempt = prev?.url === url ? prev.attempt : 0;
      if (currentAttempt < AVATAR_RETRY_DELAYS_MS.length) {
        return { url, attempt: currentAttempt, status: "waiting" };
      }
      return { url, attempt: currentAttempt, status: "failed" };
    });
  };

  return {
    src: status === "loading" ? url : null,
    imageKey: `${url ?? ""}#${attempt}`,
    onError,
  };
}

function AccountAvatar({
  login,
  avatarUrl,
}: {
  login: string;
  avatarUrl?: string | null;
}) {
  const { src, imageKey, onError } = useAvatarImage(avatarUrl);
  return (
    <span
      aria-hidden="true"
      className="flex h-7 w-7 shrink-0 items-center justify-center overflow-hidden rounded-full border border-border bg-subtle text-caption font-semibold text-fg-2"
    >
      {src ? (
        <img
          key={imageKey}
          src={src}
          alt=""
          className="h-full w-full object-cover"
          loading="lazy"
          referrerPolicy="no-referrer"
          onError={onError}
        />
      ) : (
        login.charAt(0).toUpperCase()
      )}
    </span>
  );
}

interface AccountRowProps {
  account: GroupAccountRow;
  defaultLabel?: string;
  setDefaultLabel?: string;
  canReauth: boolean;
  busy: boolean;
  pendingId: string;
  /** 不能登录时，说明原因的元素 id（「重新登录」置灰） */
  loginBlockedId?: string;
  settingDefault: boolean;
  removing: boolean;
  onReauth: (accountId: string) => void;
  onSetDefault?: (accountId: string) => void;
  onRemove: (accountId: string, login: string) => void;
}

function AccountRow({
  account,
  defaultLabel,
  setDefaultLabel,
  canReauth,
  busy,
  pendingId,
  loginBlockedId,
  settingDefault,
  removing,
  onReauth,
  onSetDefault,
  onRemove,
}: AccountRowProps) {
  const { t } = useTranslation();
  const subId = useId();
  const canSetDefault =
    onSetDefault !== undefined && !account.isDefault && !account.needsReauth;
  const separator = " · ";

  return (
    <div className="auth-account-row flex min-h-[56px] items-center gap-3 border-t border-border py-2 pe-2.5 ps-4">
      <AccountAvatar login={account.login} avatarUrl={account.avatarUrl} />
      <div className="flex min-w-0 flex-1 flex-col">
        <div className="flex min-w-0 items-center gap-1.5">
          <span
            title={account.login}
            className="min-w-0 truncate text-body font-medium text-fg-1"
          >
            {account.login}
          </span>
          {account.isDefault && (
            <span className={cn(PILL, "border border-border-strong text-fg-2")}>
              {defaultLabel ??
                t("authCenter.default", { defaultValue: "默认" })}
            </span>
          )}
          {account.needsReauth && (
            <span className={cn(PILL, "bg-danger-soft text-danger-text")}>
              {t("authCenter.needsReauth", { defaultValue: "需要重新登录" })}
            </span>
          )}
        </div>
        {account.details.length > 0 && (
          <div id={subId} className="min-w-0 truncate text-caption text-fg-2">
            {account.details.map((part, index) => (
              <React.Fragment key={index}>
                {index > 0 && separator}
                {part}
              </React.Fragment>
            ))}
          </div>
        )}
        {/* 单独一行：跟在第二行后面时，窄窗口里会把域名、登录日期挤成省略号 */}
        {account.users.length > 0 && (
          <div className="flex min-w-0">
            <ManagedAccountUsage
              users={account.users}
              className="min-w-0 shrink truncate text-fg-3"
            />
          </div>
        )}
      </div>

      {!account.needsReauth && account.quota && (
        <div className="auth-account-quota flex shrink-0 items-center gap-3">
          {account.quota}
        </div>
      )}

      {account.needsReauth && canReauth && (
        <Button
          type="button"
          variant="neutral"
          size="compact"
          aria-disabled={busy || Boolean(loginBlockedId) || undefined}
          aria-describedby={busy ? pendingId : (loginBlockedId ?? subId)}
          onClick={() => onReauth(account.id)}
        >
          {t("authCenter.reauth", { defaultValue: "重新登录" })}
        </Button>
      )}

      <DropdownMenu>
        <HoverTip content={t("common.more", { defaultValue: "更多" })}>
          <DropdownMenuTrigger asChild>
            <Button
              type="button"
              variant="quiet"
              size="icon-compact"
              aria-label={t("authCenter.accountMenu", {
                defaultValue: "{{login}} 的更多操作",
                login: account.login,
              })}
            >
              <MoreHorizontal className="h-[15px] w-[15px]" />
            </Button>
          </DropdownMenuTrigger>
        </HoverTip>
        <DropdownMenuContent
          align="end"
          className="min-w-[148px] rounded-panel bg-surface p-1 shadow-v7-md"
        >
          {canSetDefault && (
            <DropdownMenuItem
              disabled={settingDefault || busy}
              onSelect={() => onSetDefault?.(account.id)}
              className="h-[30px] rounded-control px-2.5 text-body"
            >
              {setDefaultLabel ??
                t("authCenter.setDefault", { defaultValue: "设为默认" })}
            </DropdownMenuItem>
          )}
          {account.extraMenuItems?.map((item) => (
            <DropdownMenuItem
              key={item.id}
              disabled={item.disabled}
              onSelect={item.onSelect}
              className="min-h-[30px] flex-col items-start justify-center gap-0 rounded-control px-2.5 text-body data-[disabled]:opacity-100"
            >
              <span className={cn(item.disabled && "text-fg-3")}>
                {item.label}
              </span>
            </DropdownMenuItem>
          ))}
          {canReauth && (
            <DropdownMenuItem
              disabled={busy || Boolean(loginBlockedId)}
              onSelect={() => onReauth(account.id)}
              className="min-h-[30px] flex-col items-start justify-center gap-0 rounded-control px-2.5 text-body data-[disabled]:opacity-100"
            >
              <span className={cn((busy || loginBlockedId) && "text-fg-3")}>
                {t("authCenter.reauth", { defaultValue: "重新登录" })}
              </span>
              {busy && (
                <span className="text-caption text-fg-3">
                  {t("authCenter.busyHint", {
                    defaultValue: "先完成或取消正在进行的登录",
                  })}
                </span>
              )}
            </DropdownMenuItem>
          )}
          <DropdownMenuItem
            disabled={removing || Boolean(account.removeDisabledReason)}
            onSelect={() => onRemove(account.id, account.login)}
            className={cn(
              "min-h-[30px] flex-col items-start justify-center gap-0 rounded-control px-2.5 text-body text-danger-text focus:text-danger-text",
              account.removeDisabledReason && "data-[disabled]:opacity-100",
            )}
          >
            <span className={cn(account.removeDisabledReason && "text-fg-3")}>
              {account.removeLabel ??
                t("authCenter.removeAccount", { defaultValue: "删除账号…" })}
            </span>
            {account.removeDisabledReason && (
              <span className="text-caption text-fg-3">
                {account.removeDisabledReason}
              </span>
            )}
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
    </div>
  );
}
