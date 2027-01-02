import { invoke } from "@tauri-apps/api/core";
import type {
  Settings,
  WebDavSyncSettings,
  S3SyncSettings,
  RemoteSnapshotInfo,
} from "@/types";
import type { AppId } from "./types";
import type { AutoUpdateStatus, ReadyUpdate } from "@/lib/updater";
import type { QoderEdition } from "@/config/qoder";
import type { WorkBuddyEdition } from "@/config/workbuddy";

export interface ConfigTransferResult {
  success: boolean;
  message: string;
  filePath?: string;
  backupId?: string;
  warning?: string;
}

export interface WebDavTestResult {
  success: boolean;
  message?: string;
}

export interface CodexUnifyHistoryRestoreResult {
  restoredJsonlFiles: number;
  restoredStateRows: number;
  /** 还原被跳过的原因（如当前目录没有账本）；存在时不应报成功 */
  skippedReason?: string;
}

export interface WebDavSyncResult {
  status: string;
}

export type InstallMethod =
  | "curl"
  | "homebrew"
  | "powershell"
  | "cmd"
  | "npm"
  | "npm-legacy"
  | "npm-modern"
  | "pnpm"
  | "pnpm-build"
  | "yarn"
  | "bun";

export interface DesktopAppStatus {
  supported: boolean;
  installed: boolean;
  version: string | null;
  installPath: string | null;
}

export interface GrokBuildDesktopStatus {
  supported: boolean;
  installed: boolean;
  version: string | null;
  installPath: string | null;
  dataDirExists: boolean;
}

export const settingsApi = {
  async get(): Promise<Settings> {
    return await invoke("get_settings");
  },

  async save(settings: Settings): Promise<boolean> {
    return await invoke("save_settings", { settings });
  },

  /**
   * 启用或停用一个应用（应用页的开关）。停用后它从界面和托盘消失，CC Switch 不再读写它的
   * 客户端文件；在路由模式的会先切回直连（`exitedRouteMode`）。名单没变时 `changed` 为 false。
   */
  async setAppManaged(
    app: string,
    managed: boolean,
  ): Promise<{ changed: boolean; exitedRouteMode: boolean }> {
    return await invoke("set_app_managed", { app, managed });
  },

  /**
   * 打开或关掉一项功能（设置 → 通用的功能开关）。关掉后入口从界面消失，CC Switch 不再为它
   * 读写各应用的文件；重新打开时后端补上关着那段时间错过的同步。返回名单有没有变。
   */
  async setFeatureEnabled(feature: string, enabled: boolean): Promise<boolean> {
    return await invoke("set_feature_enabled", { feature, enabled });
  },

  /**
   * 首启的初始设置：写下要管的应用（null＝全部）和关掉的功能，再按这个范围导入。
   * 不是全新安装时什么都不做，返回 false；教程里保存统一走 `saveSetupChoices`。
   */
  async completeInitialSetup(
    apps: string[] | null,
    disabledFeatures: string[],
  ): Promise<boolean> {
    return await invoke("complete_initial_setup", { apps, disabledFeatures });
  },

  /** 正在用的应用（在路由模式、有当前供应商，或添加过供应商）；教程默认把它们也勾上 */
  async getAppsInUse(): Promise<AppId[]> {
    return await invoke("get_apps_in_use");
  },

  /** 是否存在统一 Codex 会话历史的迁移备份（关闭弹窗据此显示"恢复备份"勾选） */
  async hasCodexUnifyHistoryBackup(): Promise<boolean> {
    return await invoke("has_codex_unify_history_backup");
  },

  /** Codex 的 config.toml 是否用 [features] multi_agent_v2 强制了新版子 agent 工具 */
  async codexForcesMultiAgentV2(): Promise<boolean> {
    return await invoke("codex_forces_multi_agent_v2");
  },

  /** Codex 会话压缩开关（config.toml 的 [features] local_thread_store_compression） */
  async getCodexSessionCompression(): Promise<boolean> {
    return await invoke("get_codex_session_compression");
  },

  /** 开关 Codex 会话压缩，返回写入后的状态 */
  async setCodexSessionCompression(enabled: boolean): Promise<boolean> {
    return await invoke("set_codex_session_compression", { enabled });
  },

  /** Codex 会话目录当前占用的字节数 */
  async getCodexSessionsDiskUsage(): Promise<number> {
    return await invoke("get_codex_sessions_disk_usage");
  },

  /** 按迁移备份账本把当时迁入共享桶的官方会话还原回 openai 桶（幂等） */
  async restoreCodexUnifiedHistory(): Promise<CodexUnifyHistoryRestoreResult> {
    return await invoke("restore_codex_unified_history");
  },

  async restart(): Promise<boolean> {
    return await invoke("restart_app");
  },

  async installUpdateAndRestart(): Promise<boolean> {
    return await invoke("install_update_and_restart");
  },

  async getAutoUpdateStatus(): Promise<AutoUpdateStatus> {
    return await invoke("get_auto_update_status");
  },

  /** 立刻在后台检查并下载最新版本（打开自动更新开关时调用） */
  async downloadAppUpdate(): Promise<ReadyUpdate | null> {
    return await invoke("download_app_update");
  },

  async checkUpdates(): Promise<void> {
    await invoke("check_for_updates");
  },

  async openPortableUpdateDownload(version: string): Promise<void> {
    await invoke("open_portable_update_download", { version });
  },

  async isPortable(): Promise<boolean> {
    return await invoke("is_portable_mode");
  },

  async getConfigDir(
    appId: AppId,
    qoderEdition?: QoderEdition,
    workbuddyEdition?: WorkBuddyEdition,
  ): Promise<string> {
    return await invoke("get_config_dir", {
      app: appId,
      ...(qoderEdition === undefined ? {} : { qoderEdition }),
      ...(workbuddyEdition === undefined ? {} : { workbuddyEdition }),
    });
  },

  async getConfigStatus(
    appId: AppId,
    workbuddyEdition?: WorkBuddyEdition,
  ): Promise<{ exists: boolean; path: string }> {
    return await invoke("get_config_status", { app: appId, workbuddyEdition });
  },

  /** 只查应用本体在不在，不看配置文件。 */
  async isDesktopAppInstalled(
    appId: "workbuddy" | "zcode",
    workbuddyEdition?: WorkBuddyEdition,
  ): Promise<boolean> {
    return await invoke("is_desktop_app_installed", {
      app: appId,
      workbuddyEdition,
    });
  },

  async getAgyDesktopStatus(): Promise<DesktopAppStatus> {
    return await invoke("get_agy_desktop_status");
  },

  async getGrokBuildDesktopStatus(): Promise<GrokBuildDesktopStatus> {
    return await invoke("get_grokbuild_desktop_status");
  },

  async getDshDesktopStatus(): Promise<DesktopAppStatus> {
    return await invoke("get_dsh_desktop_status");
  },

  async getOpencodeDesktopStatus(): Promise<DesktopAppStatus> {
    return await invoke("get_opencode_desktop_status");
  },

  /** 开着网关、会压过 CC Switch 设置的 Antigravity 系统级配置的路径；没有则为 null */
  async getAgyAdminGatewayPath(): Promise<string | null> {
    return await invoke("get_agy_admin_gateway_path");
  },

  async pickDirectory(defaultPath?: string): Promise<string | null> {
    return await invoke("pick_directory", { defaultPath });
  },

  async selectConfigDirectory(defaultPath?: string): Promise<string | null> {
    return await invoke("pick_directory", { defaultPath });
  },

  async openAppConfigFolder(): Promise<void> {
    await invoke("open_app_config_folder");
  },

  async revealAppLogFile(): Promise<void> {
    await invoke("reveal_app_log_file");
  },

  async getAppConfigDirOverride(): Promise<string | null> {
    return await invoke("get_app_config_dir_override");
  },

  async setAppConfigDirOverride(path: string | null): Promise<boolean> {
    return await invoke("set_app_config_dir_override", { path });
  },

  async applyClaudePluginConfig(options: {
    official: boolean;
  }): Promise<boolean> {
    const { official } = options;
    return await invoke("apply_claude_plugin_config", { official });
  },

  async applyClaudeOnboardingSkip(): Promise<boolean> {
    return await invoke("apply_claude_onboarding_skip");
  },

  async clearClaudeOnboardingSkip(): Promise<boolean> {
    return await invoke("clear_claude_onboarding_skip");
  },

  async saveFileDialog(defaultName: string): Promise<string | null> {
    return await invoke("save_file_dialog", { defaultName });
  },

  async openFileDialog(): Promise<string | null> {
    return await invoke("open_file_dialog");
  },

  async exportConfigToFile(filePath: string): Promise<ConfigTransferResult> {
    return await invoke("export_config_to_file", { filePath });
  },

  async importConfigFromFile(filePath: string): Promise<ConfigTransferResult> {
    return await invoke("import_config_from_file", { filePath });
  },

  // ─── WebDAV sync ──────────────────────────────────────────

  async webdavTestConnection(
    settings: WebDavSyncSettings,
    preserveEmptyPassword = true,
  ): Promise<WebDavTestResult> {
    return await invoke("webdav_test_connection", {
      settings,
      preserveEmptyPassword,
    });
  },

  async webdavSyncUpload(
    allowPlaintextOverwrite = false,
  ): Promise<WebDavSyncResult> {
    return await invoke("webdav_sync_upload", { allowPlaintextOverwrite });
  },

  async webdavSyncDownload(): Promise<WebDavSyncResult> {
    return await invoke("webdav_sync_download");
  },

  async webdavSyncSaveSettings(
    settings: WebDavSyncSettings,
    passwordTouched = false,
  ): Promise<{ success: boolean }> {
    return await invoke("webdav_sync_save_settings", {
      settings,
      passwordTouched,
    });
  },

  async webdavSyncClearSettings(): Promise<{ success: boolean }> {
    return await invoke("webdav_sync_clear_settings");
  },

  async webdavSyncFetchRemoteInfo(): Promise<
    RemoteSnapshotInfo | { empty: true }
  > {
    return await invoke("webdav_sync_fetch_remote_info");
  },

  // ===== S3 Sync API =====

  async s3TestConnection(
    settings: S3SyncSettings,
    preserveEmptyPassword = true,
  ): Promise<WebDavTestResult> {
    return await invoke("s3_test_connection", {
      settings,
      preserveEmptyPassword,
    });
  },

  async s3SyncUpload(
    allowPlaintextOverwrite = false,
  ): Promise<WebDavSyncResult> {
    return await invoke("s3_sync_upload", { allowPlaintextOverwrite });
  },

  async s3SyncDownload(): Promise<WebDavSyncResult> {
    return await invoke("s3_sync_download");
  },

  async s3SyncSaveSettings(
    settings: S3SyncSettings,
    passwordTouched: boolean,
  ): Promise<{ success: boolean }> {
    return await invoke("s3_sync_save_settings", {
      settings,
      passwordTouched,
    });
  },

  async s3SyncClearSettings(): Promise<{ success: boolean }> {
    return await invoke("s3_sync_clear_settings");
  },

  async s3SyncFetchRemoteInfo(): Promise<RemoteSnapshotInfo | { empty: true }> {
    return await invoke("s3_sync_fetch_remote_info");
  },

  async syncCurrentProvidersLive(): Promise<void> {
    const result = (await invoke("sync_current_providers_live")) as {
      success?: boolean;
      message?: string;
    };
    if (!result?.success) {
      throw new Error(result?.message || "Sync current providers failed");
    }
  },

  async openExternal(url: string): Promise<void> {
    try {
      const u = new URL(url);
      const scheme = u.protocol.replace(":", "").toLowerCase();
      if (scheme !== "http" && scheme !== "https") {
        throw new Error("Unsupported URL scheme");
      }
    } catch {
      throw new Error("Invalid URL");
    }
    await invoke("open_external", { url });
  },

  async setAutoLaunch(enabled: boolean): Promise<boolean> {
    return await invoke("set_auto_launch", { enabled });
  },

  async getOfficialClaudeDesktopInstallation() {
    return invoke<{ path: string; version: string | null } | null>(
      "get_official_claude_desktop_installation",
    );
  },

  async getOfficialWorkbuddyInstallation(edition: WorkBuddyEdition) {
    return invoke<{ path: string; version: string | null } | null>(
      "get_official_workbuddy_installation",
      { edition },
    );
  },

  async getToolVersions(
    tools?: string[],
    wslShellByTool?: Record<
      string,
      { wslShell?: string | null; wslShellFlag?: string | null }
    >,
  ): Promise<
    Array<{
      name: string;
      version: string | null;
      latest_version: string | null;
      error: string | null;
      installed_but_broken: boolean;
      desktop_installation?: DesktopToolInstallation;
      desktop_managed?: boolean;
      env_type: "windows" | "wsl" | "macos" | "linux" | "unknown";
      wsl_distro: string | null;
      update_blocked_by_node: NodeRequirementGap | null;
      manual_update_only?: boolean;
    }>
  > {
    return await invoke("get_tool_versions", { tools, wslShellByTool });
  },

  async getInstallManagerAvailability(
    methods: InstallMethod[],
  ): Promise<Record<string, boolean>> {
    return invoke("get_install_manager_availability", { methods });
  },
  async runToolLifecycleAction(
    tools: string[],
    action: "install" | "update" | "uninstall",
    wslShellByTool?: Record<
      string,
      { wslShell?: string | null; wslShellFlag?: string | null }
    >,
    uninstallPlan?: ToolUninstallPlan,
    confirmedUpdate?: string,
    installMethod?: InstallMethod,
    updatePlan?: ToolUpdatePlan,
  ): Promise<void> {
    await invoke("run_tool_lifecycle_action", {
      tools,
      action,
      wslShellByTool,
      uninstallPlan,
      confirmedUpdate,
      ...(installMethod && { installMethod }),
      ...(updatePlan && { updatePlan }),
    });
  },

  /** List every installation with its read-only uninstall preview; execution checks the chosen one is still current. */
  async prepareToolUninstall(
    tool: string,
    wslShellByTool?: Record<
      string,
      { wslShell?: string | null; wslShellFlag?: string | null }
    >,
  ): Promise<ToolUninstallCandidate[]> {
    return await invoke("prepare_tool_uninstall", { tool, wslShellByTool });
  },

  /** 探测各工具安装分布：枚举所有安装、标记冲突、生成锚定升级命令。
   *  诊断按钮、升级前确认、升级后补诊共用此命令，各取所需字段。 */
  async probeToolInstallations(
    tools: string[],
    nativeOnly?: boolean,
    installMethod?: InstallMethod,
    includeLatest?: boolean,
  ): Promise<ToolInstallationReport[]> {
    return await invoke("probe_tool_installations", {
      tools,
      ...(nativeOnly && { nativeOnly }),
      ...(installMethod && { installMethod }),
      ...(includeLatest && { includeLatest }),
    });
  },

  /** 「应用」页展示路径、来源和多处安装（和升级前的预检分开调用）。 */
  async getToolInstallationUpdates(
    tool: string,
    path?: string,
    includeLatest?: boolean,
  ): Promise<ToolInstallationUpdate[]> {
    return invoke("get_tool_installation_updates", {
      tool,
      path,
      includeLatest,
    });
  },

  async getToolInstallationReports(
    tools: string[],
  ): Promise<ToolInstallationReport[]> {
    return invoke("get_tool_installation_reports", { tools });
  },
  /** 「应用」页展示路径、来源和多处安装的本地概览：不执行命令、不做诊断，
   *  不联网（详细的执行 / 冲突判定走 probeToolInstallations）。 */
  async listToolInstallations(
    tools: string[],
  ): Promise<ToolInstallationOverview[]> {
    return await invoke("list_tool_installations", { tools });
  },

  async getPreferredToolInstallation(
    tool: string,
  ): Promise<CliInstallationPolicy> {
    return invoke("get_preferred_tool_installation", { tool });
  },

  async setPreferredToolInstallation(
    tool: string,
    path: string | null,
    enabled?: boolean,
  ): Promise<CliInstallationPolicy> {
    return invoke("set_preferred_tool_installation", { tool, path, enabled });
  },

  async getRectifierConfig(): Promise<RectifierConfig> {
    return await invoke("get_rectifier_config");
  },

  async setRectifierConfig(config: RectifierConfig): Promise<boolean> {
    return await invoke("set_rectifier_config", { config });
  },

  async getRedactionConfig(): Promise<RedactionConfig> {
    return await invoke("get_redaction_config");
  },

  async setRedactionConfig(config: RedactionConfig): Promise<boolean> {
    return await invoke("set_redaction_config", { config });
  },

  async getOptimizerConfig(): Promise<OptimizerConfig> {
    return await invoke("get_optimizer_config");
  },

  async setOptimizerConfig(config: OptimizerConfig): Promise<boolean> {
    return await invoke("set_optimizer_config", { config });
  },

  async getPrivacyFilterConfig(): Promise<PrivacyFilterConfig> {
    return await invoke("get_privacy_filter_config");
  },

  async setPrivacyFilterConfig(config: PrivacyFilterConfig): Promise<boolean> {
    return await invoke("set_privacy_filter_config", { config });
  },

  async getPrivacyFilterBuiltinRules(): Promise<PrivacyBuiltinRuleInfo[]> {
    return await invoke("get_privacy_filter_builtin_rules");
  },

  async previewPrivacyFilter(
    config: PrivacyFilterConfig,
    sampleText: string,
    language?: string,
  ): Promise<PrivacyFilterPreviewResult> {
    return await invoke("preview_privacy_filter", {
      config,
      sampleText,
      language,
    });
  },

  async getLogConfig(): Promise<LogConfig> {
    return await invoke("get_log_config");
  },

  async setLogConfig(config: LogConfig): Promise<boolean> {
    return await invoke("set_log_config", { config });
  },
};

export interface ToolUpdatePlan {
  target_version?: string | null;
  tool: string;
  path: string;
  real_path: string;
  version: string | null;
  source: string;
  command: string;
}

export interface CliInstallationPolicy {
  supported: boolean;
  bundled_available: boolean;
  path: string | null;
  disabled_paths: string[];
  disabled_real_paths: string[];
  selected_path: string | null;
  selected_real_path: string | null;
  selection:
    | "automatic"
    | "explicit"
    | "bundled"
    | "unavailable"
    | "disabled"
    | "ambiguous"
    | "unknown";
}

export interface ToolInstallationUpdate {
  installation: ToolInstallation;
  real_path?: string;
  package_version: string | null;
  latest_version: string | null;
  update_blocked_by_node?: NodeRequirementGap | null;
  plan: ToolUpdatePlan | null;
}

export interface ToolUninstallPlan {
  tool: string;
  path: string;
  real_path: string;
  command: string;
  native: boolean;
  wsl_distro: string | null;
}

export interface DesktopToolInstallation {
  path: string;
  version: string | null;
  bundled_cli_version: string | null;
}

/** 单处工具安装的诊断信息（多处安装冲突检测）。字段对应后端 ToolInstallation。 */
export interface ToolInstallation {
  path: string;
  real_path?: string;
  version: string | null;
  runnable: boolean;
  error: string | null;
  source: string;
  is_path_default: boolean;
}

/** 安装概览（list_tool_installations）里的一处安装：只有本机路径与来源，
 *  不执行命令、不带 runnable / version 等探测结果。 */
export interface ToolInstallationPath {
  path: string;
  source: string;
  is_path_default: boolean;
}

/** 本机安装概览；执行探测和冲突判定仍由 probe_tool_installations 提供。 */
export interface ToolInstallationOverview {
  tool: string;
  installs: ToolInstallationPath[];
  is_wsl?: boolean;
  desktop_installed?: boolean;
  /** Incomplete scan: an empty list does not establish that the tool is absent. */
  error?: string | null;
}

/** 卸载对话框里的一处安装：能自动卸载就带 plan，否则给出原因。对应后端 ToolUninstallCandidate。 */
/** 新版本要求的 Node（`engines.node` 原文）与这处安装用的 Node 版本。 */
export interface NodeRequirementGap {
  required: string;
  current: string;
}

export interface ToolUninstallCandidate extends ToolInstallation {
  plan: ToolUninstallPlan | null;
  unavailable_reason: string | null;
  /** 工具自己的更新程序会把这份装回来（Grok 的 npm 模式），单独删掉只是暂时的。 */
  reinstalled_by_updater: boolean;
}

/** 一次"探测工具安装分布"的结果。字段对应后端 ToolInstallationReport。 */
export interface ToolInstallationReport {
  tool: string;
  installs: ToolInstallation[];
  is_conflict: boolean;
  needs_confirmation: boolean;
  confirmation_token?: string | null;
  command: string;
  anchored: boolean;
  /** 默认那处是认不出安装渠道的原生可执行文件：不执行升级，command 为空。 */
  unmanaged: boolean;
  package_version?: string;
  update_plan?: ToolUpdatePlan;
}

export interface RectifierConfig {
  enabled: boolean;
  requestThinkingSignature: boolean;
  requestThinkingBudget: boolean;
  requestMediaFallback: boolean;
  requestMediaHeuristic: boolean;
}

export interface OptimizerConfig {
  enabled: boolean;
  thinkingOptimizer: boolean;
  cacheInjection: boolean;
}

export type PrivacyRuleMatchType = "keyword" | "regex";

export interface PrivacyCustomRule {
  id: string;
  name: string;
  enabled: boolean;
  matchType: PrivacyRuleMatchType;
  pattern: string;
  caseInsensitive: boolean;
  replacement: string;
}

export interface PrivacyBuiltinOverride {
  enabled?: boolean;
  replacement?: string;
}

export type PrivacyBuiltinCategory = "pii" | "secret" | "gitleaks";

export interface PrivacyBuiltinRuleInfo {
  id: string;
  category: PrivacyBuiltinCategory;
  name: string;
  description: string;
  defaultPattern: string;
  keywords: string[];
  placeholderKind: string;
}

export type PrivacyRuleErrorCode =
  | "emptyPattern"
  | "regexMatchesEmpty"
  | "invalidRegex"
  | "unknownBuiltinRule";

export interface PrivacyRuleValidationError {
  ruleId: string;
  isBuiltin: boolean;
  code: PrivacyRuleErrorCode;
  message: string;
}

export interface PrivacyFilterPreviewResult {
  redacted: string;
  count: number;
  errors: PrivacyRuleValidationError[];
}

export interface PrivacyFilterConfig {
  enabled: boolean;
  filterToolResults: boolean;
  customRules?: PrivacyCustomRule[];
  builtinOverrides?: Record<string, PrivacyBuiltinOverride>;
}

export interface RedactionConfig {
  enabled: boolean;
  idCard: boolean;
  phone: boolean;
  bankCard: boolean;
  passport: boolean;
  apiKey: boolean;
  privateKey: boolean;
  jwt: boolean;
  secretAssignment: boolean;
  connectionString: boolean;
  customPatterns: string[];
}

export interface LogConfig {
  enabled: boolean;
  level: "error" | "warn" | "info" | "debug" | "trace";
}

export interface BackupEntry {
  filename: string;
  sizeBytes: number;
  createdAt: string;
}

export interface BackupLocation {
  id: string;
  path: string;
  sizeBytes: number;
  itemCount: number;
  lastModified?: string | null;
  deletable: boolean;
}

export const backupsApi = {
  async createDbBackup(): Promise<string> {
    return await invoke("create_db_backup");
  },

  async listDbBackups(): Promise<BackupEntry[]> {
    return await invoke("list_db_backups");
  },

  async restoreDbBackup(
    filename: string,
  ): Promise<{ backupId: string; warning: string | null }> {
    return await invoke("restore_db_backup", { filename });
  },

  async renameDbBackup(oldFilename: string, newName: string): Promise<string> {
    return await invoke("rename_db_backup", { oldFilename, newName });
  },

  async deleteDbBackup(filename: string): Promise<void> {
    await invoke("delete_db_backup", { filename });
  },

  async listBackupLocations(): Promise<BackupLocation[]> {
    return await invoke("list_backup_locations");
  },

  /** 删除一类备份，返回释放的字节数 */
  async deleteBackupLocation(id: string): Promise<number> {
    return await invoke("delete_backup_location", { id });
  },

  async revealBackupLocation(id: string): Promise<boolean> {
    return await invoke("reveal_backup_location", { id });
  },
};
