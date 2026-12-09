import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  Provider,
  ProviderMeta,
  UniversalProvider,
  UniversalProvidersMap,
  UnreadableEntry,
} from "@/types";
import type { AppId } from "./types";
import type { RouteSwitchResult } from "@/types/proxy";
import type { ProviderQuotaSource, QuotaAccountService } from "./subscription";

export interface ProviderSortUpdate {
  id: string;
  sortIndex: number;
}

export interface ProviderSwitchEvent {
  appType: AppId;
  providerId: string;
}

/**
 * Codex 切换让新会话换了组（openai ↔ custom），统一会话历史又关着：
 * 新版 Codex 只能继续当前组的会话，切换前那组从此只读。
 */
export interface CodexHistorySplitHint {
  /** 切换前新会话记的 provider id（"openai" 或 "custom"） */
  previousBucket: string;
  currentBucket: string;
  /** 记在切换前那组、现在只能查看的会话数 */
  lockedThreads: number;
}

export interface SwitchResult {
  warnings: string[];
  route?: RouteSwitchResult;
  codexHistorySplit?: CodexHistorySplitHint;
}

export interface OpenTerminalOptions {
  cwd?: string;
  /** 启动时跳过权限确认：Claude Code 与 agy 加 `--dangerously-skip-permissions`，Codex 加 `--dangerously-bypass-approvals-and-sandbox` */
  skipPermissions?: boolean;
  /** 追加在生成的参数后面，后端按空白拆分、引号括起的算一个 */
  extraArgs?: string;
  /** Linux 上本次启动使用 agy 当前登录。 */
  agyUseCurrentLogin?: boolean;
}

export interface ClaudeDesktopStatus {
  supported: boolean;
  /** 本机装了 Claude Desktop（按它的数据目录或 macOS 应用包推断；接入了也算） */
  installed: boolean;
  configured: boolean;
  appliedId?: string | null;
  profilePath?: string | null;
  configLibraryPath?: string | null;
  mode?: "direct" | "proxy" | null;
  expectedBaseUrl?: string | null;
  actualBaseUrl?: string | null;
  proxyRunning: boolean;
  staleRawModels: boolean;
  missingRouteMappings: boolean;
  gatewayTokenConfigured: boolean;
}

/** 编辑器保存时，live 里的键在编辑期间被别的程序改过怎么办。 */
export type EditorConflictPolicy = "refuse" | "keepMine" | "keepTheirs";

/** 编辑器保存随供应商一起提交：打开时显示的完整配置，用来三方比较。 */
export interface ProviderEditorSave {
  base: Record<string, unknown>;
  /** 新增对话框：投影成 `base` 的那份草稿（预设或模板）。后端按它区分预设带的和从 live 带进来的字段。 */
  draft?: Record<string, unknown>;
  onConflict?: EditorConflictPolicy;
}

/** 行里保存着、但不随切换生效的字段。 */
export interface ProviderEditorInactiveField {
  path: string[];
  value: unknown;
}

/** 编辑器底部 JSON 的显示内容：切到这个供应商之后配置文件会是什么样。 */
export interface ProviderEditorView {
  settings: Record<string, unknown>;
  inactive: ProviderEditorInactiveField[];
}

export interface ClaudeDesktopDefaultRoute {
  routeId: string;
  envKey: string;
  supports1m: boolean;
}

/** WorkBuddy models.json 里的一个模型 id 及归属（CC Switch 供应商 id；null 是用户自己加的）。 */
export interface WorkBuddyModelOwner {
  id: string;
  owner: string | null;
}

/**
 * 界面按哪种卡画（同后端 `CardKind`）。取值和后端的对不上时
 * `tests/config/backendConstants.test.ts` 会失败。
 */
export const CARD_KINDS = [
  "plain",
  "copilotCliOfficial",
  "copilotProxy",
  "codexNativeLogin",
  "codexAccount",
  "codexOAuth",
  "grokAccount",
  "xaiOAuth",
  "workbuddyOfficial",
  "codebuddyOfficial",
  "kimiOfficial",
  "claudeAccount",
  "agyOfficial",
] as const;

export type CardKind = (typeof CARD_KINDS)[number];

/** 卡上的账号是怎么定的（同后端 `AccountBinding`）。 */
export const ACCOUNT_BINDINGS = [
  "explicit",
  "followsDefault",
  "followsClientLogin",
] as const;

export type AccountBinding = (typeof ACCOUNT_BINDINGS)[number];

/** 定不出账号的原因（同后端 `AccountUnresolved`）。 */
export const ACCOUNT_UNRESOLVED_REASONS = [
  "notBound",
  "noDefaultAccount",
  "clientNotSignedIn",
  "clientAccountNotInAuthCenter",
  "clientLoginUnknown",
] as const;

export type AccountUnresolved =
  | {
      reason: Exclude<
        (typeof ACCOUNT_UNRESOLVED_REASONS)[number],
        "clientAccountNotInAuthCenter"
      >;
    }
  /** 客户端登着的号不在授权中心；`login` 是它的用户名 */
  | { reason: "clientAccountNotInAuthCenter"; login: string };

/** 一张卡用的授权中心账号（同后端 `CardAccount`）。 */
export interface CardAccount {
  service: QuotaAccountService;
  /** 定下来的账号：卡上绑的，或者它跟着的默认账号 / 客户端登录；定不出时为 null */
  accountId: string | null;
  binding: AccountBinding;
  unresolved: AccountUnresolved | null;
}

/** 用量配置弹窗给这张卡哪些模板（同后端 `UsageTemplates`）。 */
export const USAGE_TEMPLATE_SETS = [
  "copilot",
  "officialSubscription",
  "script",
] as const;

export type UsageTemplateSet = (typeof USAGE_TEMPLATE_SETS)[number];

/**
 * 一张供应商卡的身份，由后端 `provider_identity::identify` 算出（同后端 `CardIdentity`）。
 * 卡片副标题、「配置用量查询」入口、用量配置弹窗都读它，不读卡上的 meta / settingsConfig /
 * category 自己判断。
 */
export interface CardIdentity {
  /** 官方卡：直连官方、用客户端自己的登录或授权中心的官方账号 */
  official: boolean;
  kind: CardKind;
  /** 这张卡用的授权中心账号；不用授权中心账号的卡为 null */
  account: CardAccount | null;
  /** 副标题上 `account` 读不到（且不是卡上绑的号）时改写的账号 */
  subtitleFallback: CardAccount | null;
  usage: {
    /** 卡片上有没有「配置用量查询」入口 */
    configurable: boolean;
    /** 卡上没存过用量开关时默认查不查 */
    defaultEnabled: boolean;
    templates: UsageTemplateSet;
  };
}

/** 后端对一张卡的判断：身份和额度来源出自同一次解析。 */
export interface ProviderCardInfo {
  identity: CardIdentity;
  /** 额度来源；null 表示这张卡不查额度 */
  quotaSource: ProviderQuotaSource | null;
  /**
   * 用量配置弹窗的「测试」查的来源：把额度查询打开后这张卡会查的那份；「测试」拿表单里的值
   * 试查的卡为 null
   */
  quotaTestSource: ProviderQuotaSource | null;
}

/** 供应商列表里的一张卡：卡片本身连同后端对它的判断（同后端 `ProviderCard`）。 */
export interface ProviderCardEntry extends ProviderCardInfo {
  provider: Provider;
}

export const providersApi = {
  async getAll(appId: AppId): Promise<Record<string, Provider>> {
    return await invoke("get_providers", { app: appId });
  },

  /** 供应商列表，每张卡带着后端算好的身份和额度来源。 */
  async getCards(appId: AppId): Promise<Record<string, ProviderCardEntry>> {
    return await invoke("get_provider_cards", { app: appId });
  },

  async getCurrent(appId: AppId): Promise<string> {
    return await invoke("get_current_provider", { app: appId });
  },

  async add(
    provider: Provider,
    appId: AppId,
    addToLive?: boolean,
    editorSave?: ProviderEditorSave,
  ): Promise<boolean> {
    return await invoke("add_provider", {
      provider,
      app: appId,
      addToLive,
      ...(editorSave ? { editorSave } : {}),
    });
  },

  async update(
    provider: Provider,
    appId: AppId,
    originalId?: string,
    editorSave?: ProviderEditorSave,
  ): Promise<boolean> {
    return await invoke("update_provider", {
      provider,
      app: appId,
      originalId,
      ...(editorSave ? { editorSave } : {}),
    });
  },

  /**
   * 切换式应用的编辑器显示内容。编辑已有供应商时传 `providerId`：后端按库里那一行认
   * 官方卡。`meta` 保留 Codex Copilot 等供应商的认证和协议身份，新增时取当前预设。
   */
  async getEditorView(
    appId: AppId,
    settingsConfig: Record<string, unknown>,
    category?: string,
    providerId?: string,
    meta?: ProviderMeta,
  ): Promise<ProviderEditorView> {
    return await invoke("get_provider_editor_view", {
      app: appId,
      settingsConfig,
      ...(category ? { category } : {}),
      ...(providerId ? { providerId } : {}),
      ...(meta ? { meta } : {}),
    });
  },

  async delete(id: string, appId: AppId): Promise<boolean> {
    return await invoke("delete_provider", { id, app: appId });
  },

  /** 库里读不出来的供应商：不在 getAll 里，只能删除 */
  async getUnreadable(appId: AppId): Promise<UnreadableEntry[]> {
    return await invoke("get_unreadable_providers", { app: appId });
  },

  /** Kimi「添加」：写进 config.toml 但不改默认模型（「切换」才改） */
  async addToLiveConfig(id: string, appId: AppId): Promise<boolean> {
    return await invoke("add_provider_to_live_config", { id, app: appId });
  },

  /**
   * Remove provider from live config only (for additive mode apps like OpenCode)
   * Does NOT delete from database - provider remains in the list
   */
  async removeFromLiveConfig(id: string, appId: AppId): Promise<boolean> {
    return await invoke("remove_provider_from_live_config", { id, app: appId });
  },

  async switch(id: string, appId: AppId): Promise<SwitchResult> {
    return await invoke("switch_provider", { id, app: appId });
  },

  async importDefault(appId: AppId): Promise<boolean> {
    return await invoke("import_default_config", { app: appId });
  },

  async importClaudeDesktopFromClaude(): Promise<number> {
    return await invoke("import_claude_desktop_providers_from_claude");
  },

  async ensureClaudeDesktopOfficialProvider(): Promise<boolean> {
    return await invoke("ensure_claude_desktop_official_provider");
  },

  async ensureGrokBuildOfficialProvider(): Promise<boolean> {
    return await invoke("ensure_grokbuild_official_provider");
  },

  async getClaudeDesktopStatus(): Promise<ClaudeDesktopStatus> {
    return await invoke("get_claude_desktop_status");
  },

  async getClaudeDesktopDefaultRoutes(): Promise<ClaudeDesktopDefaultRoute[]> {
    return await invoke("get_claude_desktop_default_routes");
  },

  async updateTrayMenu(): Promise<boolean> {
    return await invoke("update_tray_menu");
  },

  async updateSortOrder(
    updates: ProviderSortUpdate[],
    appId: AppId,
  ): Promise<boolean> {
    return await invoke("update_providers_sort_order", { updates, app: appId });
  },

  async onSwitched(
    handler: (event: ProviderSwitchEvent) => void,
  ): Promise<UnlistenFn> {
    return await listen("provider-switched", (event) => {
      const payload = event.payload as ProviderSwitchEvent;
      handler(payload);
    });
  },

  /**
   * 打开指定提供商的终端
   * 任何提供商都可以打开终端，不受是否为当前激活提供商的限制
   * 终端会使用该提供商特定的 API 配置，不影响全局设置
   */
  async openTerminal(
    providerId: string,
    appId: AppId,
    options?: OpenTerminalOptions,
  ): Promise<boolean> {
    const { cwd, skipPermissions, extraArgs, agyUseCurrentLogin } =
      options ?? {};
    return await invoke("open_provider_terminal", {
      providerId,
      app: appId,
      cwd,
      skipPermissions,
      extraArgs,
      agyUseCurrentLogin,
    });
  },

  /**
   * 从 OpenCode live 配置导入供应商到数据库
   * OpenCode 特有功能：由于累加模式，用户可能已在 opencode.json 中配置供应商
   */
  async importOpenCodeFromLive(): Promise<number> {
    return await invoke("import_opencode_providers_from_live");
  },

  /**
   * 获取 OpenCode live 配置中的供应商 ID 列表
   * 用于前端判断供应商是否已添加到 opencode.json
   */
  async getOpenCodeLiveProviderIds(): Promise<string[]> {
    return await invoke("get_opencode_live_provider_ids");
  },

  /**
   * 从 ZCode live 配置导入供应商到数据库
   */
  async importZCodeFromLive(): Promise<number> {
    return await invoke("import_zcode_providers_from_live");
  },

  /**
   * 获取 ZCode live 配置中的供应商 ID 列表
   */
  async getZCodeLiveProviderIds(): Promise<string[]> {
    return await invoke("get_zcode_live_provider_ids");
  },

  /** OpenCode 顶层 model（`<provider>/<model>`），没写时为 null */
  async getOpenCodeDefaultModel(): Promise<string | null> {
    return await invoke("get_opencode_default_model");
  },

  async setOpenCodeDefaultModel(model: string): Promise<void> {
    await invoke("set_opencode_default_model", { model });
  },

  /**
   * 获取 OpenClaw live 配置中的供应商 ID 列表
   * 用于前端判断供应商是否已添加到 openclaw.json
   */
  async getOpenClawLiveProviderIds(): Promise<string[]> {
    return await invoke("get_openclaw_live_provider_ids");
  },

  /**
   * 获取 Hermes live 配置中的供应商 ID 列表
   * 用于前端判断供应商是否已添加到 Hermes 配置
   */
  async getHermesLiveProviderIds(): Promise<string[]> {
    return await invoke("get_hermes_live_provider_ids");
  },

  /**
   * 从 OpenClaw live 配置导入供应商到数据库
   * OpenClaw 特有功能：由于累加模式，用户可能已在 openclaw.json 中配置供应商
   */
  async importOpenClawFromLive(): Promise<number> {
    return await invoke("import_openclaw_providers_from_live");
  },

  /**
   * 从 Hermes live 配置导入供应商到数据库
   * Hermes 特有功能：由于累加模式，用户可能已在 Hermes 配置中配置供应商
   */
  async importHermesFromLive(): Promise<number> {
    return await invoke("import_hermes_providers_from_live");
  },

  /**
   * WorkBuddy models.json 里已有的模型 id 及归属。WorkBuddy 里一个模型 id 只能属于一张卡
   * （id 既是唯一键又是发给上游的模型名），表单据此跳过或标出被占用的 id。
   */
  async getWorkBuddyModelOwners(): Promise<WorkBuddyModelOwner[]> {
    return await invoke("workbuddy_model_owners");
  },
};

// ============================================================================
// 统一供应商（Universal Provider）API
// ============================================================================

export const universalProvidersApi = {
  /**
   * 获取所有统一供应商
   */
  async getAll(): Promise<UniversalProvidersMap> {
    return await invoke("get_universal_providers");
  },

  /**
   * 添加或更新统一供应商
   */
  async upsert(provider: UniversalProvider): Promise<boolean> {
    return await invoke("upsert_universal_provider", { provider });
  },

  /**
   * 删除统一供应商
   */
  async delete(id: string): Promise<boolean> {
    return await invoke("delete_universal_provider", { id });
  },

  /**
   * 手动同步统一供应商到各应用
   */
  async sync(id: string): Promise<boolean> {
    return await invoke("sync_universal_provider", { id });
  },
};
