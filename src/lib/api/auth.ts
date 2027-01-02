import { invoke } from "@tauri-apps/api/core";
import type { WorkBuddyEdition } from "@/config/workbuddy";

export type { WorkBuddyEdition };
import type { CredentialStatus } from "@/types/subscription";

export type ManagedAuthProvider =
  | "github_copilot"
  | "codex_oauth"
  | "xai_oauth"
  | "agy_oauth"
  | "grokbuild_desktop_account"
  | "workbuddy_account"
  | "codebuddy_oauth"
  | "claude_official"
  | "stepcode_oauth";

export type CodexLoginMethod = "browser" | "device_code";
/**
 * 传给 `auth_start_login` 的登录方式（不传＝各服务的默认方式）。`copy_link` 只给 Claude 官方账号：
 * 授权中心关了「自动打开浏览器」时，让 Windows 上的 Claude Code 也别自己开浏览器。
 */
export type ManagedLoginMethod = CodexLoginMethod | "copy_link";
export type AuthCenterTarget =
  | ManagedAuthProvider
  | "kimi_oauth"
  | "dsh_account"
  | "qoder_oauth";

export const CODEX_OAUTH_DUPLICATE_ACCOUNT_ERROR =
  "codex_oauth_duplicate_account";
/** agy 登录失败的错误码，与后端 `agy_account/acp_login.rs` 的常量一致；后一个后面跟脱敏过的 agy 报错 */
export const AGY_LOGIN_VERIFICATION_REQUIRED_ERROR =
  "agy_login_verification_required";
export const AGY_LOGIN_FAILED_ERROR_PREFIX = "agy_login_failed:";

export interface ManagedAuthAccount {
  id: string;
  provider: ManagedAuthProvider;
  login: string;
  avatar_url: string | null;
  authenticated_at: number;
  is_default: boolean;
  github_domain: string;
  /** Codex-only: the account lacks identity or workspace metadata required for binding. */
  reauth_required?: boolean;
  /** Codex-only: set when several accounts share this email, to tell their workspaces apart. */
  workspace_name?: string | null;
  /** xAI-only: the refresh credential is invalid and the account is unusable. */
  requires_reauth: boolean;
  /** WorkBuddy-only: the plaintext account type from the desktop sign-in. */
  account_kind?: string;
  /** Claude official only: when the sign-in of an account not in Claude Code's default slot expires (ms, as last recorded). */
  login_expires_at?: number | null;
  /** Claude official only: plan (`pro` / `max` / `team` / `enterprise`) from the account's sign-in. */
  plan?: string | null;
  /** Claude official only: `rateLimitTier` (e.g. `default_claude_max_20x`), tells Max from Ultra (formerly Max 5x / 20x). */
  rate_limit_tier?: string | null;
}

export interface ManagedAuthStatus {
  provider: ManagedAuthProvider;
  authenticated: boolean;
  default_account_id: string | null;
  migration_error?: string | null;
  accounts: ManagedAuthAccount[];
  /** agy-only：钥匙串里现在的登录还没收录进账号表，这里给出它的显示名，界面凭它提示用户点「收录当前账号」 */
  uncollected_login?: string | null;
}

export interface ManagedAuthDeviceCodeResponse {
  provider: ManagedAuthProvider;
  device_code: string;
  user_code: string;
  verification_uri: string;
  expires_in: number;
  interval: number;
  /** 后端已经把登录页交给系统浏览器了（Claude 官方账号在 Windows 上由 Claude Code 自己打开），前端不要再开一次 */
  browser_opened?: boolean;
  /** agy 专用：这次登录的入口——acp（应用内 agy acp --login）、terminal（终端里跑 agy）或 desktop（Antigravity 桌面端登录），前端按它切换提示与操作按钮 */
  login_surface?: "acp" | "terminal" | "desktop" | null;
}

export async function authStartLogin(
  authProvider: ManagedAuthProvider,
  githubDomain?: string,
  targetAccountId?: string,
  loginMethod?: ManagedLoginMethod,
): Promise<ManagedAuthDeviceCodeResponse> {
  return invoke<ManagedAuthDeviceCodeResponse>("auth_start_login", {
    authProvider,
    githubDomain: githubDomain || null,
    targetAccountId: targetAccountId || null,
    ...(loginMethod ? { loginMethod } : {}),
  });
}

export async function authPollForAccount(
  authProvider: ManagedAuthProvider,
  deviceCode: string,
  githubDomain?: string,
): Promise<ManagedAuthAccount | null> {
  return invoke<ManagedAuthAccount | null>("auth_poll_for_account", {
    authProvider,
    deviceCode,
    githubDomain: githubDomain || null,
  });
}

export async function authCancelLogin(
  authProvider: ManagedAuthProvider,
  deviceCode: string,
): Promise<boolean> {
  return invoke<boolean>("auth_cancel_login", {
    authProvider,
    deviceCode,
  });
}

export async function authGetStatus(
  authProvider: ManagedAuthProvider,
): Promise<ManagedAuthStatus> {
  return invoke<ManagedAuthStatus>("auth_get_status", {
    authProvider,
  });
}

export async function authRemoveAccount(
  authProvider: ManagedAuthProvider,
  accountId: string,
): Promise<void> {
  return invoke("auth_remove_account", {
    authProvider,
    accountId,
  });
}

export async function authSetDefaultAccount(
  authProvider: ManagedAuthProvider,
  accountId: string,
): Promise<void> {
  return invoke("auth_set_default_account", {
    authProvider,
    accountId,
  });
}

export async function authLogout(
  authProvider: ManagedAuthProvider,
): Promise<void> {
  return invoke("auth_logout", {
    authProvider,
  });
}

/** 「添加账号」等待中再开一个跑 `agy` 的终端（不重置这次登录）。 */
export async function agyAccountOpenLoginTerminal(): Promise<void> {
  return invoke("agy_account_open_login_terminal");
}

/** 「添加账号」桌面端登录等待中打开 Antigravity 桌面端（不重置这次登录）。 */
export async function agyAccountOpenDesktop(): Promise<void> {
  return invoke("agy_account_open_desktop");
}

/** Antigravity ACP 登录：把用户粘贴的授权码或回调地址交给正在等待的 `agy acp --login`。 */
export async function agyAccountSubmitPaste(
  flowId: string,
  value: string,
): Promise<void> {
  return invoke("agy_account_submit_paste", { flowId, value });
}

/** 收录 Antigravity 当前登录的账号（已收录的就更新副本）。 */
export async function agyAccountImportCurrent(): Promise<ManagedAuthAccount> {
  return invoke<ManagedAuthAccount>("agy_account_import_current");
}

/** WorkBuddy / WorkBuddy AI 当前选中版本桌面端这边的登录情况：在不在运行、有没有登录、认不认得出、收录过没有。 */
export interface WorkBuddyLiveState {
  edition?: WorkBuddyEdition;
  installed?: boolean;
  running: boolean;
  signedIn: boolean;
  recognized: boolean;
  imported: boolean;
  /** 当前登录还没收录时给出它的显示名；状态读取不自动收录，界面凭它提示用户点「收录」 */
  uncollectedLogin?: string | null;
  /** 最近一次「重新登录」的结果（后端会留一会儿，按 id 只提示一次） */
  reauth?: WorkBuddyReauthOutcome | null;
}

/** 「重新登录」的结果：登回了原来的号（替换了它的快照），或登进了别的号（按普通收录处理）。 */
export interface WorkBuddyReauthOutcome {
  /** 这次结果的标识（完成时刻，毫秒） */
  id: number;
  edition?: WorkBuddyEdition;
  targetId: string;
  targetLogin: string;
  accountId: string;
  login: string;
  /** 登回的就是发起重新登录的那个号 */
  sameAccount: boolean;
  /** 登进了别的号，而且是新收录的 */
  created: boolean;
}

export interface WorkBuddyImportResult {
  account: ManagedAuthAccount;
  /** 新收录的；false 表示这个号已在列表里，只更新了副本 */
  created: boolean;
}

export async function workbuddyAccountLiveState(): Promise<WorkBuddyLiveState> {
  return invoke<WorkBuddyLiveState>("workbuddy_account_live_state");
}

/** 收录 WorkBuddy / WorkBuddy AI 当前登录的账号（已收录的就更新副本）。 */
export async function workbuddyAccountImportCurrent(
  edition?: WorkBuddyEdition,
): Promise<WorkBuddyImportResult> {
  return invoke<WorkBuddyImportResult>("workbuddy_account_import_current", {
    edition: edition ?? null,
  });
}

/**
 * 先收录当前账号，再在本机写登出标记，让客户端下次打开停在登录页
 * （不调用服务端登出）。要求对应版本已退出。
 *
 * 传 `reauthAccountId` 是「重新登录」这个账号：之后登回它时替换它的旧快照，结果经
 * `workbuddyAccountLiveState` 的 `reauth` 告诉界面。运行中时照样报错，但目标已记下。
 */
export async function workbuddyAccountPrepareNewLogin(
  reauthAccountId?: string,
  edition?: WorkBuddyEdition,
): Promise<ManagedAuthAccount | null> {
  return invoke<ManagedAuthAccount | null>(
    "workbuddy_account_prepare_new_login",
    {
      reauthAccountId: reauthAccountId ?? null,
      edition: edition ?? null,
    },
  );
}

export async function workbuddyAccountOpenApp(
  edition?: WorkBuddyEdition,
): Promise<void> {
  return invoke("workbuddy_account_open_app", {
    edition: edition ?? null,
  });
}

export interface GrokBuildDesktopLiveState {
  running: boolean;
  signedIn: boolean;
  recognized: boolean;
  imported: boolean;
  currentAccountId?: string | null;
  uncollectedLogin?: string | null;
  plan?: string | null;
}

export interface GrokBuildDesktopImportResult {
  account: ManagedAuthAccount;
  created: boolean;
}

export async function grokbuildDesktopAccountLiveState(): Promise<GrokBuildDesktopLiveState> {
  return invoke<GrokBuildDesktopLiveState>(
    "grokbuild_desktop_account_live_state",
  );
}

export async function grokbuildDesktopAccountImportCurrent(): Promise<GrokBuildDesktopImportResult> {
  return invoke<GrokBuildDesktopImportResult>(
    "grokbuild_desktop_account_import_current",
  );
}

export async function grokbuildDesktopAccountPrepareNewLogin(): Promise<ManagedAuthAccount | null> {
  return invoke<ManagedAuthAccount | null>(
    "grokbuild_desktop_account_prepare_new_login",
  );
}

export async function grokbuildDesktopAccountOpenApp(): Promise<void> {
  return invoke("grokbuild_desktop_account_open_app");
}

/** 一次经 WorkBuddy 查到的套餐与积分（缓存在 CC Switch 的账号表里）。 */
export interface WorkBuddyQuotaSnapshot {
  /** 套餐名（后端给的，如「体验版」）；没有时缺省 */
  planName?: string | null;
  isPaid: boolean;
  /** 本周期积分：总量 / 剩余 / 已用 */
  total: number;
  remaining: number;
  used: number;
  /** 企业号限额为「不限」：这时 total / remaining 没有意义，只看 used */
  unlimited?: boolean;
  /** 查询时刻（毫秒） */
  queriedAt: number;
  /** 还有剩余的各个资源包各自什么时候到期，按到期先后排；缺省表示这次没查到明细 */
  expiries?: WorkBuddyCreditExpiry[] | null;
}

export interface WorkBuddyCreditExpiry {
  credits: number;
  /** 到期时刻（毫秒）；不会过期时为 null */
  expiresAt: number | null;
}

/** 这次没刷新成的原因：WorkBuddy 没运行 / 不是它当前登着的号 / 它没登录 / 其他失败 */
export type WorkBuddyQuotaUnavailable =
  | "not_running"
  | "not_current"
  | "not_signed_in"
  | "failed";

export interface WorkBuddyQuota {
  /** 最近一次成功的结果（这次刚查的或上次缓存的） */
  snapshot: WorkBuddyQuotaSnapshot | null;
  /** 是 WorkBuddy 当前登着的号 */
  current: boolean;
  /** null 表示 snapshot 是新鲜的 */
  unavailable: WorkBuddyQuotaUnavailable | null;
  error: string | null;
}

/**
 * WorkBuddy 账号的套餐与积分。只有 WorkBuddy 正在运行、且就是它当前登着的号时才经它的本地接口
 * 只读查询（5 分钟内走缓存，`force` 跳过）；其余情况给上次缓存的结果和原因。
 */
export async function workbuddyAccountQuota(
  accountId: string,
  force = false,
): Promise<WorkBuddyQuota> {
  return invoke<WorkBuddyQuota>("workbuddy_account_quota", {
    accountId,
    force,
  });
}
/** CodeBuddy 凭据文件现在的状态（授权中心顶部的「收录当前账号」提示用）。 */
export interface CodebuddyLiveSummary {
  state: "none" | "logged_out" | "collected" | "uncollected" | "unrecognized";
  account_id: string | null;
  label: string | null;
  domain: string | null;
}

export async function codebuddyAccountLive(): Promise<CodebuddyLiveSummary> {
  return invoke<CodebuddyLiveSummary>("codebuddy_account_live");
}

/** 收录 CodeBuddy 当前登录的账号（已收录就更新副本）。 */
export async function codebuddyAccountImportCurrent(): Promise<ManagedAuthAccount> {
  return invoke<ManagedAuthAccount>("codebuddy_account_import_current");
}

/** 登录等待中再开一个跑 `codebuddy` 的终端（不重置这次登录）。 */
export async function codebuddyAccountOpenLoginTerminal(): Promise<void> {
  return invoke("codebuddy_account_open_login_terminal");
}

/** CodeBuddy 账号的套餐与积分（用该账号副本里的令牌只读查询，不切号、不续期）。 */
export interface CodebuddyQuota {
  credentialStatus: CredentialStatus;
  success: boolean;
  /** 套餐名（后端按语言给的）；企业账号为 null */
  planName: string | null;
  isPaid: boolean;
  enterprise: boolean;
  /** 企业额度不限量 */
  unlimited: boolean;
  /** 本周期积分：总量 / 剩余 / 已用 */
  total: number;
  remaining: number;
  used: number;
  /** 还有剩余的各资源包各自什么时候到期，按到期先后排；null 表示这次没查到套餐明细 */
  expiries: WorkBuddyCreditExpiry[] | null;
  error: string | null;
  queriedAt: number | null;
}

/** 5 分钟内重复查询走后端缓存；`force` 跳过缓存（手动刷新）。 */
export async function codebuddyAccountQuota(
  accountId: string,
  lang: string,
  force = false,
): Promise<CodebuddyQuota> {
  return invoke<CodebuddyQuota>("codebuddy_account_quota", {
    accountId,
    lang,
    force,
  });
}

/** 供应商列表里 CodeBuddy 官方登录卡的「切换」：把 CodeBuddy 的登录换成卡片绑定的账号，返回账号 ID。 */
export async function codebuddyAccountSwitchProvider(
  providerId: string,
): Promise<string> {
  return invoke<string>("codebuddy_account_switch_provider", { providerId });
}

/** Claude 官方账号登录：浏览器回不到本机时，把落地页地址或页面上的代码交给正在等待的登录。 */
export async function claudeAccountSubmitPaste(
  flowId: string,
  pasted: string,
): Promise<void> {
  return invoke("claude_account_submit_paste", { flowId, pasted });
}

/** 切卡时切换 Claude Code 登录的状态。 */
export interface ClaudeLoginSwitchStatus {
  /** 切到选了账号的官方卡时会切换登录（没被挡住） */
  active: boolean;
  /** 不切换登录的原因：配置目录在 WSL 里（账号功能不可用）；设了别的 Claude 配置目录覆盖 */
  blocked: "wsl" | "overrideDir" | null;
  /** Claude Code 现在登录的账号 key */
  live: string | null;
}

export async function getClaudeLoginSwitch(): Promise<ClaudeLoginSwitchStatus> {
  return invoke<ClaudeLoginSwitchStatus>("get_claude_login_switch");
}
