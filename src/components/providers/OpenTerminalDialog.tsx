import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Folder, Loader2, X } from "lucide-react";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Notice } from "@/components/ui/notice";
import { providersApi, settingsApi } from "@/lib/api";
import {
  agyAuthStatusQuery,
  invalidateAgyLoginCaches,
} from "@/lib/query/subscription";
import {
  canSwitchAgyAccount,
  resolveManagedAccountId,
} from "@/lib/authBinding";
import type { AppId } from "@/lib/api/types";
import { isLinux } from "@/lib/platform";
import type { Provider } from "@/types";
import { toast } from "@/lib/toast";
import { extractErrorMessage } from "@/utils/errorUtils";
import { cn } from "@/lib/utils";
import {
  isOfficialAccount,
  providerNeedsRouting,
} from "@/utils/providerCapabilities";
import { isCopilotOfficialCard } from "@/config/copilotConfig";

const STORAGE_KEY = "cc-switch:terminal:recent-dirs";
const MAX_RECENT = 5;
/** 跳过权限确认按应用分别记住：同一个人可能只在其中一个工具里这么用 */
const skipPermissionsKey = (appId: AppId) =>
  `cc-switch:terminal:skip-permissions:${appId}`;
/** 附加参数同样按应用记住：各个 CLI 的参数互不通用 */
const extraArgsKey = (appId: AppId) => `cc-switch:terminal:extra-args:${appId}`;

function readRecent(): string[] {
  try {
    const parsed = JSON.parse(window.localStorage.getItem(STORAGE_KEY) ?? "[]");
    return Array.isArray(parsed)
      ? parsed.filter((dir): dir is string => typeof dir === "string")
      : [];
  } catch {
    return [];
  }
}

function writeRecent(dirs: string[]) {
  try {
    window.localStorage.setItem(STORAGE_KEY, JSON.stringify(dirs));
  } catch {
    // 只是记住用过的目录，存不了不影响打开终端
  }
}

function readSkipPermissions(appId: AppId): boolean {
  try {
    return window.localStorage.getItem(skipPermissionsKey(appId)) === "1";
  } catch {
    return false;
  }
}

function writeSkipPermissions(appId: AppId, value: boolean) {
  try {
    if (value) window.localStorage.setItem(skipPermissionsKey(appId), "1");
    else window.localStorage.removeItem(skipPermissionsKey(appId));
  } catch {
    // 同上，只是记住上次的选择
  }
}

function readExtraArgs(appId: AppId): string {
  try {
    return window.localStorage.getItem(extraArgsKey(appId)) ?? "";
  } catch {
    return "";
  }
}

function writeExtraArgs(appId: AppId, value: string) {
  try {
    if (value) window.localStorage.setItem(extraArgsKey(appId), value);
    else window.localStorage.removeItem(extraArgsKey(appId));
  } catch {
    // 同上，只是记住上次填的
  }
}

/** 最后一段当名字、其余当所在位置：路径长时项目名最要紧，不能被截掉 */
function splitPath(dir: string): { name: string; parent: string } {
  const trimmed = dir.replace(/[\\/]+$/, "");
  const index = Math.max(trimmed.lastIndexOf("/"), trimmed.lastIndexOf("\\"));
  if (index < 0) return { name: trimmed || dir, parent: "" };
  return {
    name: trimmed.slice(index + 1) || trimmed,
    parent: trimmed.slice(0, index) || trimmed.slice(0, index + 1),
  };
}

function DirLabel({ dir }: { dir: string }) {
  const { name, parent } = splitPath(dir);
  return (
    <span className="flex min-w-0 flex-col text-left" title={dir}>
      <span className="truncate text-body font-medium text-fg-1">{name}</span>
      {parent && (
        <span className="truncate text-caption text-fg-3">{parent}</span>
      )}
    </span>
  );
}

/** 对话框里说「启动 X」用的产品名 */
const TERMINAL_APP_NAMES: Partial<Record<AppId, string>> = {
  claude: "Claude Code",
  codex: "Codex",
  agy: "Antigravity CLI",
  grokbuild: "Grok Build",
  copilot: "GitHub Copilot CLI",
};

/** 跳过权限确认的参数：Claude Code 和 agy 同名，Codex 同时关掉沙箱，Grok Build 用自己的，Copilot CLI 用 `--allow-all` */
function skipPermissionsFlag(appId: AppId): string {
  if (appId === "codex") return "--dangerously-bypass-approvals-and-sandbox";
  if (appId === "grokbuild") return "--always-approve";
  if (appId === "copilot") return "--allow-all";
  return "--dangerously-skip-permissions";
}

/** Codex 卡自己带路由表（第三方地址），终端能只对这一次用 `-c` 换成它 */
function codexHasOwnRoute(provider: Provider): boolean {
  if (provider.category === "official") return false;
  if (providerNeedsRouting("codex", provider)) return false;
  const config = (provider.settingsConfig as { config?: unknown } | undefined)
    ?.config;
  return typeof config === "string" && /^\s*base_url\s*=/m.test(config);
}

/**
 * 卡片上显示不显示「打开终端」。Codex 的官方卡、没有路由的卡跟着 Codex 自己的登录走，
 * 只有是当前供应商时才能打开（直接跑 `codex`）。
 * Grok Build 没有只对一个进程换配置的办法（没有 `-c`，换 `GROK_HOME` 会连会话和登录一起换掉），
 * 只有当前供应商能打开，直接跑 `grok` 读 live 的 config.toml。
 * 要经本地路由的卡照样显示，但置灰（见 [`terminalNeedsRoute`]）。
 */
export function terminalAvailable(
  provider: Provider,
  appId: AppId,
  isCurrent: boolean,
): boolean {
  if (appId === "grokbuild") return isCurrent;
  if (appId !== "codex") return true;
  if (terminalNeedsRoute(provider, appId)) return true;
  return isCurrent || codexHasOwnRoute(provider);
}

/**
 * 这张卡只能经本地路由用，卡片终端打不通，按钮置灰并说明原因。终端直连卡上的地址：托管账号卡
 * （Copilot、Codex OAuth、xAI OAuth）没有 Key，凭据只能由路由注入；非原生格式的卡要路由做
 * 格式转换。Claude Code 的临时 settings 还会把卡上没有的凭据键置空，Claude Code 便退回
 * claude.ai 登录、提示 /login。与当前模式无关，直连、路由、聚合下一样置灰。
 */
export function terminalNeedsRoute(provider: Provider, appId: AppId): boolean {
  return (
    (appId === "claude" || appId === "codex") &&
    providerNeedsRouting(appId, provider)
  );
}

/**
 * Claude Code：终端经 `claude --settings <临时文件>` 启动，临时文件只放这张卡的 env，没写的
 * 键仍从 ~/.claude/settings.json 读。卡上同时有地址和凭据才压得住全局配置。官方卡绑了授权
 * 中心的账号时，终端用这个账号的 `CLAUDE_CONFIG_DIR` 启动（后端 `claude_official::
 * terminal_account`），也固定在这个号上；没绑的官方卡 env 为空，跟着全局登录走，不能说它隔离。
 *
 * Codex：带路由表的第三方卡经 `codex -c` 只对这个进程换成它，Key 经环境变量传，不写
 * config.toml（后端 `codex_terminal`）；代理模式下当前官方卡的终端也单独覆盖成 OpenAI
 * 官方端点和模型目录，沿用 Codex 原生登录。
 *
 * Antigravity：带 Key 的卡用自己的私有 `--gemini_dir` 启动，Key 只给这个 agy 进程；聚合模式
 * 下官方卡也用私有配置绕过网关，沿用 agy 的 Google 登录。
 *
 * Grok Build：只能打开当前供应商，跑的就是 live 配置，谈不上隔离。
 *
 * Copilot CLI：自带模型卡写在 providers.json 里，终端以 `--model=<卡片 id>/<模型>` 选中它，
 * 只对这次会话生效；官方卡跟着 Copilot 自己的 GitHub 登录走。
 */
export function terminalIsIsolated(
  provider: Provider,
  appId: AppId = "claude",
): boolean {
  if (appId === "grokbuild") return false;
  if (appId === "codex") {
    return isOfficialAccount(appId, provider) || codexHasOwnRoute(provider);
  }
  // Claude 官方卡在代理模式下也会以临时 settings 文件单独启动，保留 Claude Code 原生登录。
  if (
    (appId === "claude" || appId === "agy") &&
    isOfficialAccount(appId, provider)
  ) {
    return true;
  }
  // Copilot CLI：自带模型卡以 --model=<卡片 id>/<模型> 启动，清掉进程环境里的 BYOK 变量，
  // 只对这个 copilot 会话生效
  if (appId === "copilot") {
    return !isCopilotOfficialCard(provider);
  }
  const env = (provider.settingsConfig as { env?: unknown } | undefined)?.env;
  if (!env || typeof env !== "object") return false;
  const filled = (key: string) => {
    const value = (env as Record<string, unknown>)[key];
    return typeof value === "string" && value.trim() !== "";
  };
  if (appId === "agy") {
    return provider.category !== "official" && filled("GEMINI_API_KEY");
  }
  if (provider.category === "official") {
    return Boolean(
      resolveManagedAccountId(provider.meta, "claude_official")?.trim(),
    );
  }
  return (
    filled("ANTHROPIC_BASE_URL") &&
    (filled("ANTHROPIC_AUTH_TOKEN") || filled("ANTHROPIC_API_KEY"))
  );
}

interface OpenTerminalDialogProps {
  /** 有值即打开 */
  provider: Provider | null;
  appId: AppId;
  onClose: () => void;
}

/**
 * 「打开终端」：先说明要选的是启动 CLI 的目录，再让用户选。
 * 默认填上次成功打开的目录，最近用过的几个点一下就能换，不必每次都走系统选文件夹窗口。
 */
export function OpenTerminalDialog({
  provider,
  appId,
  onClose,
}: OpenTerminalDialogProps) {
  const { t } = useTranslation();
  const [recent, setRecent] = useState<string[]>([]);
  const [dir, setDir] = useState<string | null>(null);
  const [opening, setOpening] = useState(false);
  const [skipPermissions, setSkipPermissions] = useState(false);
  const [extraArgs, setExtraArgs] = useState("");
  const [agyUseCurrentLogin, setAgyUseCurrentLogin] = useState(false);
  const queryClient = useQueryClient();

  // Antigravity 官方卡绑了账号：打开前会把 agy 的全局登录切过去，先说清楚
  const boundAgyAccount =
    appId === "agy" &&
    provider &&
    isOfficialAccount(appId, provider) &&
    canSwitchAgyAccount()
      ? resolveManagedAccountId(provider.meta, "agy_oauth")
      : null;
  const { data: agyStatus } = useQuery({
    ...agyAuthStatusQuery,
    enabled: boundAgyAccount !== null,
  });
  const canUseCurrentAgyLogin = boundAgyAccount !== null && isLinux();
  const useCurrentAgyLogin = canUseCurrentAgyLogin && agyUseCurrentLogin;
  const agyTargetAccount = agyStatus?.accounts.find(
    (account) => account.id === boundAgyAccount,
  );
  const agyBindingMissing =
    canUseCurrentAgyLogin && agyStatus !== undefined && !agyTargetAccount;
  const agyWillSwitch =
    boundAgyAccount !== null &&
    agyStatus !== undefined &&
    !useCurrentAgyLogin &&
    !agyBindingMissing &&
    agyStatus.default_account_id !== boundAgyAccount;
  useEffect(() => {
    if (!provider) return;
    const stored = readRecent();
    setRecent(stored);
    setDir(stored[0] ?? null);
    setSkipPermissions(readSkipPermissions(appId));
    setExtraArgs(readExtraArgs(appId));
    setAgyUseCurrentLogin(false);
    setOpening(false);
  }, [provider, appId]);

  const handleChoose = async () => {
    try {
      const picked = await settingsApi.pickDirectory(dir ?? undefined);
      if (picked) setDir(picked);
    } catch (error) {
      const message = extractErrorMessage(error);
      toast.error(
        t("provider.terminalOpenFailed") + (message ? `: ${message}` : ""),
      );
    }
  };

  const handleForget = (target: string) => {
    const next = recent.filter((item) => item !== target);
    setRecent(next);
    writeRecent(next);
  };

  const handleOpen = async () => {
    if (!provider || !dir || opening) return;
    setOpening(true);
    const args = extraArgs.trim();
    try {
      await providersApi.openTerminal(provider.id, appId, {
        cwd: dir,
        skipPermissions,
        ...(args ? { extraArgs: args } : {}),
        ...(useCurrentAgyLogin ? { agyUseCurrentLogin: true } : {}),
      });
      writeRecent(
        [dir, ...recent.filter((item) => item !== dir)].slice(0, MAX_RECENT),
      );
      writeSkipPermissions(appId, skipPermissions);
      writeExtraArgs(appId, args);
      toast.success(t("provider.terminalOpened"));
      onClose();
    } catch (error) {
      console.error("[OpenTerminalDialog] Failed to open terminal", error);
      const message = extractErrorMessage(error);
      toast.error(
        t("provider.terminalOpenFailed") + (message ? `: ${message}` : ""),
      );
      setOpening(false);
    } finally {
      if (boundAgyAccount && !useCurrentAgyLogin) {
        void invalidateAgyLoginCaches(queryClient);
      }
    }
  };

  const otherRecent = recent.filter((item) => item !== dir);

  return (
    <Dialog
      open={provider !== null}
      onOpenChange={(open) => {
        if (!open && !opening) onClose();
      }}
    >
      <DialogContent className="max-w-md" zIndex="alert">
        <DialogHeader>
          <DialogTitle>{t("provider.openTerminalDialog.title")}</DialogTitle>
          <DialogDescription>
            {t("provider.openTerminalDialog.description", {
              name: provider?.name ?? "",
              app: TERMINAL_APP_NAMES[appId] ?? "Claude Code",
            })}
          </DialogDescription>
        </DialogHeader>

        {/* 正文单独滚动，确认按钮固定在底部：窗口矮、提示多、最近目录多时也点得到（#9478） */}
        <div className="min-h-0 flex-auto space-y-4 overflow-y-auto px-6 py-3">
          {provider && terminalIsIsolated(provider, appId) && (
            <Notice
              title={t(
                isOfficialAccount(appId, provider)
                  ? appId === "claude"
                    ? "provider.openTerminalDialog.claudeOfficialTitle"
                    : appId === "codex"
                      ? "provider.openTerminalDialog.codexOfficialTitle"
                      : appId === "agy"
                        ? "provider.openTerminalDialog.agyOfficialTitle"
                        : "provider.openTerminalDialog.isolationTitle"
                  : "provider.openTerminalDialog.isolationTitle",
              )}
            >
              {t(
                isOfficialAccount(appId, provider)
                  ? appId === "claude"
                    ? "provider.openTerminalDialog.claudeOfficialBody"
                    : appId === "codex"
                      ? "provider.openTerminalDialog.codexOfficialBody"
                      : appId === "agy"
                        ? "provider.openTerminalDialog.agyOfficialBody"
                        : "provider.openTerminalDialog.isolationBody"
                  : appId === "copilot"
                    ? "provider.openTerminalDialog.isolationBodyCopilot"
                    : "provider.openTerminalDialog.isolationBody",
                { name: provider.name },
              )}
            </Notice>
          )}

          {agyWillSwitch && (
            <Notice
              tone="neutral"
              title={t("provider.openTerminalDialog.agySwitchTitle", {
                defaultValue: "会切换 agy 的登录",
              })}
            >
              {t("provider.openTerminalDialog.agySwitchBody", {
                defaultValue:
                  "打开前把 agy 的登录切换到 {{account}}，之后新开的 agy 都用这个号。",
                account:
                  agyTargetAccount?.login ??
                  t("provider.form.agy.accountMissing", {
                    defaultValue: "不在这台电脑上的账号",
                  }),
              })}
            </Notice>
          )}

          {agyBindingMissing && !useCurrentAgyLogin && (
            <Notice
              tone="warning"
              title={t("provider.openTerminalDialog.agyBindingMissing")}
            />
          )}

          {canUseCurrentAgyLogin && (
            <label className="flex cursor-pointer select-none items-start gap-2">
              <Checkbox
                checked={useCurrentAgyLogin}
                disabled={opening}
                onCheckedChange={(value) =>
                  setAgyUseCurrentLogin(value === true)
                }
                className="mt-0.5"
              />
              <span className="min-w-0 text-body text-fg-1">
                {t("provider.openTerminalDialog.agyUseCurrentLogin")}
              </span>
            </label>
          )}

          <div className="flex items-center gap-2">
            <div className="flex min-w-0 flex-1 items-center gap-2.5 rounded-control border border-border bg-subtle px-3 py-2">
              <Folder
                className="h-4 w-4 shrink-0 text-fg-3"
                strokeWidth={1.5}
              />
              {dir ? (
                <DirLabel dir={dir} />
              ) : (
                <span className="text-body text-fg-3">
                  {t("provider.openTerminalDialog.noDir")}
                </span>
              )}
            </div>
            <Button
              type="button"
              variant="neutral"
              size="compact"
              disabled={opening}
              onClick={() => void handleChoose()}
            >
              {dir
                ? t("provider.openTerminalDialog.change")
                : t("provider.openTerminalDialog.choose")}
            </Button>
          </div>

          {otherRecent.length > 0 && (
            <div className="space-y-1">
              <div className="text-caption text-fg-3">
                {t("provider.openTerminalDialog.recent")}
              </div>
              <ul className="space-y-0.5">
                {otherRecent.map((item) => (
                  <li key={item} className="group flex items-center gap-1">
                    <button
                      type="button"
                      disabled={opening}
                      onClick={() => setDir(item)}
                      className={cn(
                        "flex min-w-0 flex-1 items-center rounded-control px-2 py-1.5 hover:bg-subtle",
                        "disabled:pointer-events-none",
                      )}
                    >
                      <DirLabel dir={item} />
                    </button>
                    <Button
                      type="button"
                      variant="quiet"
                      size="icon-compact"
                      disabled={opening}
                      aria-label={t("provider.openTerminalDialog.forget")}
                      title={t("provider.openTerminalDialog.forget")}
                      onClick={() => handleForget(item)}
                      className="opacity-0 focus-visible:opacity-100 group-hover:opacity-100"
                    >
                      <X className="h-3.5 w-3.5" strokeWidth={1.5} />
                    </Button>
                  </li>
                ))}
              </ul>
            </div>
          )}

          <label className="flex cursor-pointer select-none items-start gap-2">
            <Checkbox
              checked={skipPermissions}
              disabled={opening}
              onCheckedChange={(value) => setSkipPermissions(value === true)}
              className="mt-0.5"
            />
            <span className="min-w-0 text-body text-fg-1">
              {t("provider.openTerminalDialog.skipPermissions")}
              <code className="ms-1.5 break-all font-mono text-caption text-fg-3">
                {skipPermissionsFlag(appId)}
              </code>
            </span>
          </label>

          <div className="space-y-1">
            <label
              htmlFor="open-terminal-extra-args"
              className="text-caption text-fg-3"
            >
              {t("provider.openTerminalDialog.extraArgs")}
            </label>
            <Input
              id="open-terminal-extra-args"
              value={extraArgs}
              disabled={opening}
              onChange={(event) => setExtraArgs(event.target.value)}
              onKeyDown={(event) => {
                if (event.key !== "Enter") return;
                // WebKit 输入法回车确认候选词时 isComposing 已是 false，只剩 keyCode 229 可辨认
                if (
                  event.nativeEvent.isComposing ||
                  event.nativeEvent.keyCode === 229
                )
                  return;
                event.preventDefault();
                void handleOpen();
              }}
              placeholder={t(
                "provider.openTerminalDialog.extraArgsPlaceholder",
              )}
              spellCheck={false}
              autoCapitalize="off"
              autoCorrect="off"
              className="font-mono"
            />
            <p className="text-caption text-fg-3">
              {t("provider.openTerminalDialog.extraArgsHint")}
            </p>
          </div>
        </div>

        <DialogFooter>
          <Button
            type="button"
            variant="outline"
            disabled={opening}
            onClick={onClose}
          >
            {t("common.cancel")}
          </Button>
          <Button
            type="button"
            disabled={!dir || opening}
            onClick={() => void handleOpen()}
          >
            {opening && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
            {t("provider.openTerminalDialog.confirm")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
