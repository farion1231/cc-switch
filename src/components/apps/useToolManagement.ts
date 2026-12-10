import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import { useTranslation } from "react-i18next";
import { listen } from "@tauri-apps/api/event";
import { toast } from "@/lib/toast";
import { settingsApi } from "@/lib/api";
import { queryClient } from "@/lib/query/queryClient";
import { AUTH_CENTER_INSTALL_STATUS_KEY } from "@/lib/query/queries";
import type {
  NodeRequirementGap,
  ToolInstallation,
  ToolInstallationOverview,
  ToolInstallationReport,
  ToolUninstallPlan,
} from "@/lib/api/settings";
import type { AppId } from "@/lib/api/types";
import { extractErrorMessage } from "@/utils/errorUtils";
import { isWindows } from "@/lib/platform";
import { isUpdateAvailable } from "@/lib/version";

/**
 * 「应用」页的安装 / 升级 / 卸载逻辑。任务、确认队列和版本结果放在模块级的
 * store 里：离开页面也不中断，回来立刻恢复进度。
 */

export interface ToolVersion {
  name: string;
  version: string | null;
  latest_version: string | null;
  error: string | null;
  // 后端已定位到可执行文件但 --version 报错（装了却跑不起来）。直接读此字段，
  // 不要靠匹配 error 文案反推——避免前端与后端字符串硬耦合。
  installed_but_broken: boolean;
  env_type: "windows" | "wsl" | "macos" | "linux" | "unknown";
  wsl_distro: string | null;
  // 有新版本、但这处安装用的 Node 达不到新版本的要求：不给升级，提示先升级 Node。
  update_blocked_by_node: NodeRequirementGap | null;
}

export const TOOL_NAMES = [
  "claude",
  "codex",
  "gemini",
  "grok",
  "opencode",
  "openclaw",
  "hermes",
  "pi",
  "mcode",
  "kimi",
  "dsh",
  "agy",
  "omp",
  "copilot",
  "codebuddy",
  // Qoder CLI 的国际版 / 国内版：应用页只显示设置里选的那一个
  "qoder",
  "qodercn",
] as const;
export type ToolName = (typeof TOOL_NAMES)[number];
export type ToolLifecycleAction = "install" | "update" | "uninstall";

export function hermesUninstallMayLeaveFiles(plan: ToolUninstallPlan) {
  return isWindows() && plan.tool === "hermes" && !plan.wsl_distro;
}

/**
 * npm 全局安装在链接可执行文件时撞到不归它管的同名文件会以 EEXIST 退出（#9173），
 * 原样输出的结尾却是 npm 建议的 `--force`，照做会覆盖用户另一种安装方式的启动脚本。
 * 认出这类失败并取出冲突路径，交给调用方换成可操作的提示。
 */
export function npmBinCollisionPath(detail: string): string | null {
  if (!detail.includes("EEXIST")) return null;
  const match = detail.match(/File exists:\s*(.+?)\s*$/m);
  return match?.[1] ?? null;
}

interface PendingUpgrade {
  toolNames: ToolName[];
  plans: ToolInstallationReport[];
  fromBatchEntry: boolean;
  wslShellByTool: Record<string, WslShellPreference>;
}

export type WslShellPreference = {
  wslShell?: string | null;
  wslShellFlag?: string | null;
};

export const WSL_SHELL_OPTIONS = ["sh", "bash", "zsh", "fish", "dash"] as const;
// UI-friendly order: login shell first.
export const WSL_SHELL_FLAG_OPTIONS = ["-lic", "-lc", "-c"] as const;

export const ENV_BADGE_CONFIG: Record<
  string,
  { labelKey: string; className: string }
> = {
  wsl: {
    labelKey: "settings.envBadge.wsl",
    className:
      "bg-orange-500/10 text-orange-600 dark:text-orange-400 border-orange-500/20",
  },
  windows: {
    labelKey: "settings.envBadge.windows",
    className:
      "bg-blue-500/10 text-blue-600 dark:text-blue-400 border-blue-500/20",
  },
  macos: {
    labelKey: "settings.envBadge.macos",
    className:
      "bg-gray-500/10 text-gray-600 dark:text-gray-400 border-gray-500/20",
  },
  linux: {
    labelKey: "settings.envBadge.linux",
    className:
      "bg-green-500/10 text-green-600 dark:text-green-400 border-green-500/20",
  },
};

const posixScriptInstallCommand = (url: string) =>
  `bash -c 'tmp=$(mktemp) && curl -fsSL ${url} -o $tmp && bash $tmp; status=$?; rm -f $tmp; exit $status'`;

const HERMES_WINDOWS_INSTALL_SCRIPT =
  "irm https://raw.githubusercontent.com/NousResearch/hermes-agent/main/scripts/install.ps1 | iex";

const powershellEncodedCommand = (script: string): string => {
  let binary = "";
  for (let i = 0; i < script.length; i += 1) {
    const code = script.charCodeAt(i);
    binary += String.fromCharCode(code & 0xff, code >> 8);
  }
  return btoa(binary);
};

const HERMES_WINDOWS_INSTALL_COMMAND = `powershell -NoProfile -ExecutionPolicy Bypass -EncodedCommand ${powershellEncodedCommand(
  HERMES_WINDOWS_INSTALL_SCRIPT,
)}`;

const MCODE_WINDOWS_INSTALL_COMMAND = `powershell -NoProfile -ExecutionPolicy Bypass -EncodedCommand ${powershellEncodedCommand(
  "irm https://filecdn.minimax.chat/public/install.ps1 | iex",
)}`;

const KIMI_WINDOWS_INSTALL_COMMAND = `powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand ${powershellEncodedCommand(
  "irm https://code.kimi.com/kimi-code/install.ps1 | iex",
)}`;

const AGY_WINDOWS_INSTALL_COMMAND = `powershell -NoProfile -ExecutionPolicy Bypass -EncodedCommand ${powershellEncodedCommand(
  "irm https://antigravity.google/cli/install.ps1 | iex",
)}`;

// 与后端 npm_install_command_for("claude") 保持一致：原生依赖和 postinstall 缺一不可，
// 否则 bin/claude.exe 会保留文本占位文件，在 Windows 上报兼容性错误。
const CLAUDE_NPM_INSTALL_COMMAND =
  "npm i -g @anthropic-ai/claude-code@latest --ignore-scripts=false --include=optional --allow-scripts=@anthropic-ai/claude-code";

// 与后端 npm_install_command_for("mcode") 保持一致：npm 12 默认拦截依赖的 install
// 脚本，不放行 better-sqlite3 时 SQLite 不可用。
const MCODE_NPM_INSTALL_COMMAND =
  'npm i -g @minimax-ai/code@latest --ignore-scripts=false --include=optional "--allow-scripts=@minimax-ai/code,better-sqlite3"';

// 与后端 npm_install_command_for("opencode") 保持一致：postinstall 负责把平台二进制
// 铺到 bin/opencode.exe，npm 12 拦截后只剩文本占位文件。
const OPENCODE_NPM_INSTALL_COMMAND =
  "npm i -g opencode-ai@latest --ignore-scripts=false --include=optional --allow-scripts=opencode-ai";

// 与后端 npm_install_command_for("grok") 保持一致：postinstall 负责把平台二进制解到
// ~/.grok/bin 并 relink，npm 12 拦截后升级会一直跑旧版。
const GROK_NPM_INSTALL_COMMAND =
  "npm i -g @xai-official/grok@latest --ignore-scripts=false --include=optional --allow-scripts=@xai-official/grok";

const POSIX_ONE_CLICK_INSTALL_COMMANDS = `# Claude Code
${posixScriptInstallCommand("https://claude.ai/install.sh")} || ${CLAUDE_NPM_INSTALL_COMMAND}
# Codex
npm i -g @openai/codex@latest
# Gemini CLI
npm i -g @google/gemini-cli@latest
# Grok Build
${GROK_NPM_INSTALL_COMMAND}
# OpenCode
${posixScriptInstallCommand("https://opencode.ai/install")} || ${OPENCODE_NPM_INSTALL_COMMAND}
# OpenClaw
npm i -g openclaw@latest
# Hermes
${posixScriptInstallCommand("https://raw.githubusercontent.com/NousResearch/hermes-agent/main/scripts/install.sh")}
# Pi
npm i -g @earendil-works/pi-coding-agent@latest
# MiniMax Code
${posixScriptInstallCommand("https://filecdn.minimax.chat/public/install.sh")} || ${MCODE_NPM_INSTALL_COMMAND}
# DeepSeek Harness
npm i -g @deepseek-ai/dsh@latest --engine-strict
# Kimi Code
${posixScriptInstallCommand("https://code.kimi.com/kimi-code/install.sh")}
# Antigravity CLI
${posixScriptInstallCommand("https://antigravity.google/cli/install.sh")}
# Oh My Pi
bun install -g @oh-my-pi/pi-coding-agent@latest
# GitHub Copilot CLI
npm i -g @github/copilot@latest
# CodeBuddy
npm i -g @tencent-ai/codebuddy-code@latest`;

const WINDOWS_ONE_CLICK_INSTALL_COMMANDS = `# Claude Code
${CLAUDE_NPM_INSTALL_COMMAND}
# Codex
npm i -g @openai/codex@latest
# Gemini CLI
npm i -g @google/gemini-cli@latest
# Grok Build
${GROK_NPM_INSTALL_COMMAND}
# OpenCode
${OPENCODE_NPM_INSTALL_COMMAND}
# OpenClaw
npm i -g openclaw@latest
# Hermes
${HERMES_WINDOWS_INSTALL_COMMAND}
# Pi
npm i -g @earendil-works/pi-coding-agent@latest
# MiniMax Code
${MCODE_WINDOWS_INSTALL_COMMAND}
# DeepSeek Harness
npm i -g @deepseek-ai/dsh@latest --engine-strict
# Kimi Code
${KIMI_WINDOWS_INSTALL_COMMAND}
# Antigravity CLI
${AGY_WINDOWS_INSTALL_COMMAND}
# Oh My Pi
bun install -g @oh-my-pi/pi-coding-agent@latest
# GitHub Copilot CLI
npm i -g @github/copilot@latest
# CodeBuddy
npm i -g @tencent-ai/codebuddy-code@latest`;

/** 一键安装命令：Qoder CLI 只装设置里选的那个版本（和后端 `qoder_install_url` 一致）。 */
export function installCommandsFor(qoderTool: QoderTool): string {
  const base = isWindows()
    ? WINDOWS_ONE_CLICK_INSTALL_COMMANDS
    : POSIX_ONE_CLICK_INSTALL_COMMANDS;
  const url =
    qoderTool === "qodercn"
      ? "https://static.qoder.com.cn/qoder-cli-cn/install"
      : "https://qoder.com/install";
  const command = isWindows()
    ? `powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand ${powershellEncodedCommand(
        `$ErrorActionPreference = 'Stop'; $env:PSModulePath = "$PSHOME\\Modules;$env:PSModulePath"; irm ${url}.ps1 | iex`,
      )}`
    : posixScriptInstallCommand(qoderTool === "qodercn" ? `${url}.sh` : url);
  return `${base}\n# ${TOOL_DISPLAY_NAMES[qoderTool]}\n${command}`;
}

/** 国际版 qoder、国内版 qodercn */
export type QoderTool = "qoder" | "qodercn";

/** 没选中的那个 Qoder 版本 */
const isOtherQoderEdition = (tool: ToolName, qoderTool: QoderTool) =>
  (tool === "qoder" || tool === "qodercn") && tool !== qoderTool;

export const TOOL_DISPLAY_NAMES: Record<ToolName, string> = {
  claude: "Claude Code",
  codex: "Codex",
  gemini: "Gemini CLI",
  grok: "Grok Build",
  opencode: "OpenCode",
  openclaw: "OpenClaw",
  hermes: "Hermes",
  pi: "Pi",
  mcode: "MiniMax Code",
  kimi: "Kimi Code",
  dsh: "DeepSeek Harness",
  agy: "Antigravity CLI",
  omp: "Oh My Pi",
  copilot: "GitHub Copilot CLI",
  codebuddy: "CodeBuddy",
  qoder: "Qoder CLI",
  qodercn: "Qoder CLI CN",
};

// 后端返回的 tool 是 string；这里收敛唯一的 ToolName 断言与兜底，供升级确认
// 对话框按工具名展示（避免在 JSX 里内联 cast、且每次渲染都新建闭包）。
export function toolDisplayName(tool: string): string {
  return TOOL_DISPLAY_NAMES[tool as ToolName] ?? tool;
}

export const TOOL_APP_IDS: Record<ToolName, AppId> = {
  claude: "claude",
  codex: "codex",
  gemini: "gemini",
  grok: "grokbuild",
  opencode: "opencode",
  openclaw: "openclaw",
  hermes: "hermes",
  pi: "pi",
  mcode: "mcode",
  kimi: "kimi",
  dsh: "dsh",
  agy: "agy",
  omp: "omp",
  copilot: "copilot",
  codebuddy: "codebuddy",
  qoder: "qoder",
  qodercn: "qoder",
};

// 工具版本探测代价高：每个工具一次 `--version` 子进程 + 一次 npm/github/pypi 网络请求。
// 「应用」页离开就卸载，每次回来都重挂，若都全量重查纯属浪费。用「模块级」缓存（生命周期 = JS 模块 = 应用会话，不随组件卸载销毁）
// 成功结果保留 10 分钟；没拿到本地版本的结果单独计时，30 秒后可在重挂/聚焦时重查。
// at 仍是最近一次全量加载完成时刻，单工具恢复不能延长其它工具的成功缓存。
const TOOL_VERSIONS_CACHE_TTL_MS = 10 * 60 * 1000; // 10 分钟
const FAILED_TOOL_PROBE_TTL_MS = 30_000;
const TOOL_PROBE_RETRY_DELAY_MS = 2_000;
const EMPTY_TOOL_VERSIONS: ToolVersion[] = [];
let toolVersionRequestSequence = 0;
// 全量安装清单扫描的在途请求：快速重挂与启动后台检查共用一次，强制重查另起一次。
// 单工具重扫由 appliedToolInstallationRequests 按工具排序，迟到的旧报告不能覆盖新报告。
let inflightInstallations: Promise<void> | null = null;
// 是否已写入过一次覆盖全部工具的全量清单：单工具重扫只补一条，不能当成「已加载」。
let installReportsComplete = false;
const latestToolVersionRequests = new Map<string, number>();
let toolInstallationRequestSequence = 0;
const appliedToolInstallationRequests = new Map<string, number>();

/**
 * 安装 / 升级 / 卸载的进度（后端 `tool-lifecycle-progress` 事件）。所有写入在后端
 * 串行执行，前面有别的工具在跑时先是 queued；轮到它后 running，并带命令最新一行输出。
 */
export type ToolProgress =
  | { stage: "queued" }
  | { stage: "running"; startedAt: number; line?: string };

interface ToolLifecycleProgressEvent {
  tools: string[];
  stage: "queued" | "running" | "output";
  line?: string;
}

interface ToolManagementState {
  toolVersionsCache: { data: ToolVersion[]; at: number } | null;
  failedToolProbes: ReadonlyMap<string, { at: number; retried: boolean }>;
  pendingToolVersionRequests: ReadonlyMap<string, number>;
  busyTools: ReadonlyMap<ToolName, ToolLifecycleAction>;
  toolProgress: ReadonlyMap<ToolName, ToolProgress>;
  pendingUpgrades: readonly PendingUpgrade[];
  batchAction: ToolLifecycleAction | null;
  /** 每个工具的安装分布（路径、来源、多处安装），页面打开时探测一次 */
  installReports: Partial<Record<ToolName, ToolInstallationOverview>> | null;
}

// 安装/升级不会随设置页卸载而结束。将任务、确认队列与版本结果一起保留在会话中，
// 让新挂载的页面立即恢复进度，并收到原任务的完成结果。
let toolManagementState: ToolManagementState = {
  toolVersionsCache: null,
  failedToolProbes: new Map(),
  pendingToolVersionRequests: new Map(),
  busyTools: new Map(),
  toolProgress: new Map(),
  pendingUpgrades: [],
  batchAction: null,
  installReports: null,
};
const toolManagementListeners = new Set<() => void>();
const getToolManagementState = () => toolManagementState;
function subscribeToolManagement(listener: () => void) {
  toolManagementListeners.add(listener);
  return () => {
    toolManagementListeners.delete(listener);
  };
}
function updateToolManagementState(update: Partial<ToolManagementState>) {
  toolManagementState = { ...toolManagementState, ...update };
  toolManagementListeners.forEach((listener) => listener());
}

function beginToolVersionRequests(names: string[]): number {
  const requestId = ++toolVersionRequestSequence;
  const pending = new Map(toolManagementState.pendingToolVersionRequests);
  for (const name of names) {
    latestToolVersionRequests.set(name, requestId);
    pending.set(name, requestId);
  }
  updateToolManagementState({ pendingToolVersionRequests: pending });
  return requestId;
}

function finishToolVersionRequests(names: string[], requestId: number) {
  const pending = new Map(toolManagementState.pendingToolVersionRequests);
  let changed = false;
  for (const name of names) {
    if (pending.get(name) === requestId) {
      pending.delete(name);
      changed = true;
    }
  }
  // 后台请求没有页面局部 loading 更新，必须通知重试逻辑重新检查资格。
  if (changed)
    updateToolManagementState({ pendingToolVersionRequests: pending });
}

// 进度只记给仍在忙的工具：任务结束后迟到的输出不会让卡片重新出现进度。
function applyToolProgressEvent(event: ToolLifecycleProgressEvent) {
  const next = new Map(toolManagementState.toolProgress);
  let changed = false;
  for (const name of event.tools) {
    const tool = name as ToolName;
    if (!toolManagementState.busyTools.has(tool)) continue;
    const current = next.get(tool);
    if (event.stage === "queued") {
      next.set(tool, { stage: "queued" });
    } else if (event.stage === "running" || current?.stage !== "running") {
      next.set(tool, {
        stage: "running",
        startedAt: Date.now(),
        line: event.line,
      });
    } else if (event.line) {
      next.set(tool, { ...current, line: event.line });
    } else {
      continue;
    }
    changed = true;
  }
  if (changed) updateToolManagementState({ toolProgress: next });
}

// 与任务一样跟随应用会话：离开「应用」页时任务还在跑，监听也不能停。
let toolProgressListener: Promise<unknown> | null = null;
function ensureToolProgressListener() {
  toolProgressListener ??= listen<ToolLifecycleProgressEvent>(
    "tool-lifecycle-progress",
    ({ payload }) => applyToolProgressEvent(payload),
  ).catch((error) => {
    toolProgressListener = null;
    console.error("[useToolManagement] Failed to listen for progress", error);
  });
}

// 把探测结果按 name 合并进已有列表：替换同名项、追加新项；空列表时直接采用新结果。
// 组件 state 与模块缓存共用同一套合并语义（单工具与全量探测都经此函数）。
function mergeToolVersions(
  prev: ToolVersion[],
  updated: ToolVersion[],
): ToolVersion[] {
  if (prev.length === 0) return updated;
  const byName = new Map(updated.map((t) => [t.name, t]));
  const merged = prev.map((t) => byName.get(t.name) ?? t);
  const existing = new Set(prev.map((t) => t.name));
  for (const u of updated) {
    if (!existing.has(u.name)) merged.push(u);
  }
  return merged;
}

function staleToolNames(force = false): ToolName[] {
  const {
    toolVersionsCache: cache,
    failedToolProbes,
    busyTools,
  } = toolManagementState;
  const now = Date.now();
  return TOOL_NAMES.filter((name) => {
    if (busyTools.has(name)) return false;
    if (force || !cache || !cache.data.some((tool) => tool.name === name)) {
      return true;
    }
    const failure = failedToolProbes.get(name);
    return failure
      ? now - failure.at >= FAILED_TOOL_PROBE_TTL_MS
      : now - cache.at >= TOOL_VERSIONS_CACHE_TTL_MS;
  });
}

function commitInstallReports(
  reports: ToolInstallationOverview[],
  requestId: number,
) {
  const next = { ...toolManagementState.installReports };
  let changed = false;
  for (const report of reports) {
    // 独立排序且仅在提交时登记，避免迟到扫描覆盖新报告或失败请求阻断有效旧报告。
    if (requestId > (appliedToolInstallationRequests.get(report.tool) ?? 0)) {
      appliedToolInstallationRequests.set(report.tool, requestId);
      next[report.tool as ToolName] = report;
      changed = true;
    }
  }
  if (changed) updateToolManagementState({ installReports: next });
}

async function refreshToolInstallations(names: string[]) {
  if (names.length === 0) return;
  const requestId = ++toolInstallationRequestSequence;
  try {
    const reports = await settingsApi.listToolInstallations([
      ...new Set(names),
    ]);
    commitInstallReports(reports, requestId);
  } catch (error) {
    console.error("[useToolManagement] Installation check failed", error);
  }
}

function commitToolVersionResults(
  results: ToolVersion[],
  requestId: number,
): { committed: ToolVersion[]; installationsToRefresh: string[] } {
  const current = results.filter(
    (tool) => latestToolVersionRequests.get(tool.name) === requestId,
  );
  if (current.length === 0)
    return { committed: [], installationsToRefresh: [] };
  const {
    toolVersionsCache: cache,
    failedToolProbes,
    installReports,
  } = toolManagementState;
  const failures = new Map(failedToolProbes);
  const installationsToRefresh: string[] = [];
  for (const tool of current) {
    const previous = failures.get(tool.name);
    if (tool.version) {
      // 上一轮失败过、这次恢复了：安装信息可能也变了，顺手重扫。
      if (previous) installationsToRefresh.push(tool.name);
      failures.delete(tool.name);
    } else {
      // 版本消失时重验缓存路径，外部卸载后不能一直用旧路径挡住安装入口。
      if (installReports?.[tool.name as ToolName]?.installs.length) {
        installationsToRefresh.push(tool.name);
      }
      failures.set(tool.name, {
        at: Date.now(),
        retried: previous?.retried ?? false,
      });
    }
  }
  // 同步进模块缓存，供切 Tab 重挂时复用。时间戳沿用上次「全量加载」的（单工具
  // 刷新与进行中的并发探测不算全量完成、不重置 TTL）；缓存为空时以 at=0 起步——
  // 0 是「尚未完成全量加载」的过期哨兵，确保探测中途切走/切回时，残缺缓存被判
  // 过期而触发重查，而非把半套数据当成完整结果复用。真实时间戳只由全量结束时盖上。
  updateToolManagementState({
    toolVersionsCache: {
      data: mergeToolVersions(cache?.data ?? [], current),
      at: cache?.at ?? 0,
    },
    failedToolProbes: failures,
  });
  return { committed: current, installationsToRefresh };
}

// 安装分布：路径、来源（npm / 原生 / Homebrew…）、有没有多处安装。只在本机定位，不跑命令、
// 不联网。快速重挂、启动时的后台检查和页面共用在途请求；「检查更新」强制重查。
function loadInstallReports(options?: { force?: boolean }): Promise<void> {
  if (!options?.force && installReportsComplete) return Promise.resolve();
  if (!options?.force && inflightInstallations) return inflightInstallations;
  const requestId = ++toolInstallationRequestSequence;
  let load!: Promise<void>;
  load = (async () => {
    try {
      const reports = await settingsApi.listToolInstallations([...TOOL_NAMES]);
      commitInstallReports(reports, requestId);
      installReportsComplete = true;
    } catch (error) {
      console.error("[useToolManagement] listToolInstallations failed", error);
    } finally {
      if (inflightInstallations === load) {
        inflightInstallations = null;
      }
    }
  })();
  inflightInstallations = load;
  return load;
}

/**
 * OpenCode 命令行实际用的那处是 OpenCode Desktop 自带的：它随 Desktop 应用更新，
 * CC Switch 不给它升级（npm 升级只会另装一份），也不算进「全部更新」和侧栏圆点。
 */
export function isDesktopManagedTool(
  toolName: string,
  reports: Partial<Record<ToolName, ToolInstallationOverview>> | null,
): boolean {
  if (toolName !== "opencode") return false;
  const installs = reports?.opencode?.installs ?? [];
  const defaultInstall =
    installs.find((install) => install.is_path_default) ?? installs[0];
  return defaultInstall?.source === "desktop";
}

// 进行中的后台检查或全量探测：同时或快速重挂打开「应用」页直接复用，不再重复起全量探测。
let backgroundToolCheck: Promise<void> | null = null;
let inflightToolVersionsLoad: Promise<void> | null = null;
/**
 * 设置里打开了「启动时检查应用更新」时，启动后在后台查一次（结果进同一个模块缓存）。
 * 不弹任何提示，只让侧栏「应用」上出现圆点。
 */
export function checkToolUpdatesInBackground(): Promise<void> {
  backgroundToolCheck ??= runBackgroundToolCheck().finally(() => {
    backgroundToolCheck = null;
  });
  return backgroundToolCheck;
}

async function runBackgroundToolCheck(): Promise<void> {
  const cache = toolManagementState.toolVersionsCache;
  const refreshCacheTime =
    !cache || Date.now() - cache.at >= TOOL_VERSIONS_CACHE_TTL_MS;
  const names = staleToolNames();
  if (names.length === 0) return;
  const requestId = beginToolVersionRequests(names);
  let anyCommitted = false;
  try {
    // 与 loadAllToolVersions 一致按工具并发探测：先完成的卡片立即写入缓存并呈现，
    // 不因单个远端源超时（如 Cloud Run / GitHub+PyPI）阻塞其余工具与侧栏更新红点。
    await Promise.all(
      names.map(async (toolName) => {
        try {
          const updated = await settingsApi.getToolVersions([toolName]);
          const { committed, installationsToRefresh } =
            commitToolVersionResults(updated, requestId);
          if (committed.length === 0) return;
          anyCommitted = true;
          // OpenCode 有新版时先弄清它是不是 Desktop 自带的，免得侧栏为一个这里升不了的
          // 版本亮圆点。只定位、不跑命令，结果页面打开时直接复用。
          if (
            committed.some(
              (tool) =>
                tool.name === "opencode" &&
                isUpdateAvailable(tool.version, tool.latest_version),
            )
          ) {
            installationsToRefresh.push("opencode");
          }
          await refreshToolInstallations(installationsToRefresh);
        } catch (error) {
          console.error(
            `[useToolManagement] Background update check failed for ${toolName}`,
            error,
          );
        }
      }),
    );
  } finally {
    finishToolVersionRequests(names, requestId);
  }
  // 只有这次后台检查覆盖了整个过期缓存时才重置 TTL：失败项恢复不延长其它工具的缓存。
  if (anyCommitted && refreshCacheTime) {
    const latest = toolManagementState.toolVersionsCache;
    if (latest) {
      updateToolManagementState({
        toolVersionsCache: { ...latest, at: Date.now() },
      });
    }
  }
}

/** 只读模块缓存里的安装分布与版本探测结果（不触发版本命令检查）。 */
export function useToolInstallState() {
  const { installReports, toolVersionsCache } = useSyncExternalStore(
    subscribeToolManagement,
    getToolManagementState,
  );
  return { installReports, toolVersionsCache };
}

/** 仅在本机定位 CLI 安装分布（不跑命令、不联网），供侧栏与应用配置页复用。 */
export function ensureInstallReportsLoaded(): Promise<void> {
  if (typeof settingsApi.listToolInstallations !== "function") {
    return Promise.resolve();
  }
  return loadInstallReports();
}

/** 已检查过的命令行应用里有没有可升级的（不触发检查，只读缓存）。 */
export function useToolUpdatesAvailable(): boolean {
  const { toolVersionsCache, installReports } = useSyncExternalStore(
    subscribeToolManagement,
    getToolManagementState,
  );
  return (
    toolVersionsCache?.data.some(
      (tool) =>
        !isDesktopManagedTool(tool.name, installReports) &&
        isUpdateAvailable(tool.version, tool.latest_version),
    ) ?? false
  );
}

/**
 * `qoderTool`：设置里选的 Qoder 版本对应的工具。另一个版本不在应用页显示，
 * 批量升级和一键安装也不算它。
 */
export function useToolManagement(qoderTool: QoderTool = "qoder") {
  const { t } = useTranslation();
  const {
    toolVersionsCache,
    failedToolProbes,
    pendingToolVersionRequests,
    busyTools,
    toolProgress,
    pendingUpgrades,
    batchAction,
    installReports,
  } = useSyncExternalStore(subscribeToolManagement, getToolManagementState);
  useEffect(ensureToolProgressListener, []);
  const toolVersions = toolVersionsCache?.data ?? EMPTY_TOOL_VERSIONS;
  const pendingUpgrade = pendingUpgrades[0] ?? null;
  // 有缓存（哪怕已超期）就先展示旧值、初始不 loading；超期时由挂载副作用触发后台
  // 重查（stale-while-revalidate）。无缓存（首次）才从 loading 起步。
  const [isLoadingTools, setIsLoadingTools] = useState(
    () => toolVersionsCache === null,
  );
  const pendingVersionLoads = useRef(0);

  const [wslShellByTool, setWslShellByTool] = useState<
    Record<string, WslShellPreference>
  >({});
  const [loadingTools, setLoadingTools] = useState<Record<string, boolean>>({});
  // 多处安装冲突诊断结果：按工具存储，有冲突的工具会在其卡片下方展示。
  // 来源两路：顶部「诊断安装冲突」按钮一次性扫全部，或升级后版本未变时自动补诊。
  const [toolDiagnostics, setToolDiagnostics] = useState<
    Partial<Record<ToolName, ToolInstallation[]>>
  >({});
  const [isDiagnosingAll, setIsDiagnosingAll] = useState(false);
  // 每个工具独立锁定，覆盖预检、等待确认、执行与版本刷新。
  // 共享状态同步加锁，避免重复点击或重挂后的页面重复提交同一工具。
  const releaseTools = useCallback((toolNames: ToolName[]) => {
    if (toolNames.length === 0) return;
    const next = new Map(toolManagementState.busyTools);
    const progress = new Map(toolManagementState.toolProgress);
    toolNames.forEach((name) => {
      next.delete(name);
      progress.delete(name);
    });
    updateToolManagementState({ busyTools: next, toolProgress: progress });
  }, []);

  const toolVersionByName = useMemo(() => {
    return new Map(toolVersions.map((tool) => [tool.name, tool]));
  }, [toolVersions]);

  const updatableToolNames = useMemo(
    () =>
      TOOL_NAMES.filter((toolName) => {
        if (isOtherQoderEdition(toolName, qoderTool)) return false;
        const tool = toolVersionByName.get(toolName);
        return (
          !busyTools.has(toolName) &&
          !loadingTools[toolName] &&
          !tool?.update_blocked_by_node &&
          !isDesktopManagedTool(toolName, installReports) &&
          isUpdateAvailable(tool?.version, tool?.latest_version)
        );
      }),
    [toolVersionByName, busyTools, loadingTools, installReports, qoderTool],
  );

  const refreshToolVersions = useCallback(
    async (
      toolNames: ToolName[],
      wslOverrides?: Record<string, WslShellPreference>,
      options?: { refreshInstallations?: boolean },
    ): Promise<ToolVersion[]> => {
      if (toolNames.length === 0) return [];

      // 请求顺序跨组件挂载保留，旧页面的迟到响应不能覆盖后续刷新或升级结果。
      const requestId = beginToolVersionRequests(toolNames);

      // 单工具刷新使用统一后端入口（get_tool_versions）并带工具过滤。
      setLoadingTools((prev) => {
        const next = { ...prev };
        for (const name of toolNames) next[name] = true;
        return next;
      });

      try {
        const updated = await settingsApi.getToolVersions(
          toolNames,
          wslOverrides,
        );
        const { committed, installationsToRefresh } = commitToolVersionResults(
          updated,
          requestId,
        );
        if (committed.length === 0) return [];
        // 手动重试也校验尚未返回的初始报告，避免它迟到后写回过期路径。
        if (options?.refreshInstallations) {
          for (const tool of committed) installationsToRefresh.push(tool.name);
        }
        await refreshToolInstallations(installationsToRefresh);
        // 返回刷新结果，调用方可据此判断版本是否真的探到（避免读 state 撞 stale closure）。
        return committed;
      } catch (error) {
        console.error("[useToolManagement] Failed to refresh tools", error);
        return [];
      } finally {
        finishToolVersionRequests(toolNames, requestId);
        setLoadingTools((prev) => {
          const next = { ...prev };
          for (const name of toolNames) {
            if (latestToolVersionRequests.get(name) === requestId) {
              next[name] = false;
            }
          }
          return next;
        });
      }
    },
    [],
  );

  const loadAllToolVersions = useCallback(
    async (options?: { force?: boolean }) => {
      const force = options?.force ?? false;
      const runTracked = async (work: () => Promise<void>) => {
        pendingVersionLoads.current += 1;
        setIsLoadingTools(true);
        try {
          await work();
        } finally {
          pendingVersionLoads.current -= 1;
          setIsLoadingTools(pendingVersionLoads.current > 0);
        }
      };

      if (!force && backgroundToolCheck) {
        await runTracked(() => backgroundToolCheck!);
      }

      const cache = toolManagementState.toolVersionsCache;
      const refreshCacheTime =
        force || !cache || Date.now() - cache.at >= TOOL_VERSIONS_CACHE_TTL_MS;
      const stale = staleToolNames(force);
      if (stale.length === 0) {
        if (pendingVersionLoads.current === 0) setIsLoadingTools(false);
        return;
      }

      const names = force
        ? stale
        : stale.filter(
            (name) => !toolManagementState.pendingToolVersionRequests.has(name),
          );
      if (names.length === 0) {
        // 快速重挂（含 StrictMode）复用已在途的全量探测，避免重复触发。
        if (!force && inflightToolVersionsLoad) {
          await runTracked(() => inflightToolVersionsLoad!);
        } else if (pendingVersionLoads.current === 0) {
          setIsLoadingTools(false);
        }
        return;
      }

      await runTracked(async () => {
        let load!: Promise<void>;
        load = (async () => {
          try {
            await Promise.all(
              names.map((toolName) =>
                refreshToolVersions([toolName], wslShellByTool),
              ),
            );
          } finally {
            const latestCache = toolManagementState.toolVersionsCache;
            if (latestCache && refreshCacheTime) {
              updateToolManagementState({
                toolVersionsCache: { ...latestCache, at: Date.now() },
              });
            }
          }
        })();
        inflightToolVersionsLoad ??= load;
        try {
          await load;
        } finally {
          if (inflightToolVersionsLoad === load) {
            inflightToolVersionsLoad = null;
          }
        }
      });
    },
    [wslShellByTool, refreshToolVersions],
  );

  const handleToolShellChange = async (toolName: ToolName, value: string) => {
    const wslShell = value === "auto" ? null : value;
    const nextPref: WslShellPreference = {
      ...(wslShellByTool[toolName] ?? {}),
      wslShell,
    };
    setWslShellByTool((prev) => ({ ...prev, [toolName]: nextPref }));
    await refreshToolVersions([toolName], { [toolName]: nextPref });
  };

  const handleToolShellFlagChange = async (
    toolName: ToolName,
    value: string,
  ) => {
    const wslShellFlag = value === "auto" ? null : value;
    const nextPref: WslShellPreference = {
      ...(wslShellByTool[toolName] ?? {}),
      wslShellFlag,
    };
    setWslShellByTool((prev) => ({ ...prev, [toolName]: nextPref }));
    await refreshToolVersions([toolName], { [toolName]: nextPref });
  };

  const loadInstallations = useCallback(
    (options?: { force?: boolean }) => loadInstallReports(options),
    [],
  );

  useEffect(() => {
    void loadAllToolVersions();
    void loadInstallations();
    // Mount-only: loadAllToolVersions is intentionally excluded to avoid
    // re-fetching all tools whenever wslShellByTool changes. Single-tool
    // refreshes are handled by refreshToolVersions in the shell/flag handlers.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    const recheck = () => {
      if (!document.hidden) void loadAllToolVersions();
    };
    window.addEventListener("focus", recheck);
    document.addEventListener("visibilitychange", recheck);
    return () => {
      window.removeEventListener("focus", recheck);
      document.removeEventListener("visibilitychange", recheck);
    };
  }, [loadAllToolVersions]);

  useEffect(() => {
    // 每次失败只做一次短延迟重试，避免对真正未安装的工具持续轮询。
    const names = TOOL_NAMES.filter((name) => {
      const failure = failedToolProbes.get(name);
      return (
        failure &&
        !failure.retried &&
        !busyTools.has(name) &&
        !pendingToolVersionRequests.has(name)
      );
    });
    if (names.length === 0) return;
    const due = Math.min(
      ...names.map(
        (name) => failedToolProbes.get(name)!.at + TOOL_PROBE_RETRY_DELAY_MS,
      ),
    );
    let timer: number | undefined;
    const scheduleRetry = () => {
      window.clearTimeout(timer);
      if (document.hidden) return;
      timer = window.setTimeout(
        () => {
          if (document.hidden) return;
          const failures = new Map(toolManagementState.failedToolProbes);
          const retry = names.filter((name) => {
            const failure = failures.get(name);
            if (
              !failure ||
              failure.retried ||
              toolManagementState.pendingToolVersionRequests.has(name) ||
              toolManagementState.busyTools.has(name) ||
              Date.now() - failure.at < TOOL_PROBE_RETRY_DELAY_MS
            ) {
              return false;
            }
            failures.set(name, { ...failure, retried: true });
            return true;
          });
          if (retry.length === 0) return;
          updateToolManagementState({ failedToolProbes: failures });
          void Promise.all(
            retry.map((name) => refreshToolVersions([name], wslShellByTool)),
          );
        },
        Math.max(0, due - Date.now()),
      );
    };
    scheduleRetry();
    document.addEventListener("visibilitychange", scheduleRetry);
    return () => {
      window.clearTimeout(timer);
      document.removeEventListener("visibilitychange", scheduleRetry);
    };
  }, [
    failedToolProbes,
    pendingToolVersionRequests,
    busyTools,
    refreshToolVersions,
    wslShellByTool,
  ]);

  const checkForUpdates = useCallback(async () => {
    await Promise.all([
      loadAllToolVersions({ force: true }),
      loadInstallations({ force: true }),
      queryClient.invalidateQueries({
        queryKey: AUTH_CENTER_INSTALL_STATUS_KEY,
      }),
    ]);
  }, [loadAllToolVersions, loadInstallations]);

  const handleCopyInstallCommands = useCallback(async () => {
    try {
      await navigator.clipboard.writeText(installCommandsFor(qoderTool));
      toast.success(t("settings.installCommandsCopied"), { closeButton: true });
    } catch (error) {
      console.error(
        "[useToolManagement] Failed to copy install commands",
        error,
      );
      toast.error(t("settings.installCommandsCopyFailed"));
    }
  }, [t, qoderTool]);

  // 升级后自动补诊单个工具：静默后台执行。有冲突写入结果；无冲突则清掉该工具可能残留
  // 的过期冲突展示（外部卸载/修复后冲突可能已消失，不清会一直显示旧列表）。不弹 toast、
  // 不报错打扰——与用户主动点的全量诊断区别对待。
  const diagnoseToolSilently = useCallback(async (toolName: ToolName) => {
    const requestId = ++toolInstallationRequestSequence;
    try {
      const [report] = await settingsApi.probeToolInstallations([toolName]);
      // 没拿到报告代表状态未知，不能把它当成「没有其他安装」。
      if (!report) return false;
      // 同一份报告也是行上的路径 / 来源 / 「另有 N 处安装」：装完、升级完就刷新，
      // 不用等手动「检查更新」
      commitInstallReports([report], requestId);
      setToolDiagnostics((prev) => {
        if (report.is_conflict) {
          return { ...prev, [toolName]: report.installs };
        }
        // 无冲突：清掉残留;无旧结果则返回同引用，避免无谓 re-render。
        if (!(toolName in prev)) return prev;
        const next = { ...prev };
        delete next[toolName];
        return next;
      });
      return true;
    } catch (error) {
      console.error(
        `[useToolManagement] Auto-diagnose failed for ${toolName}`,
        error,
      );
      return false;
    }
  }, []);

  // 顶部按钮：一次性诊断全部 6 个工具，有冲突的写入各自卡片，
  // 全部无冲突时给一条 info toast。后端逐工具枚举所有安装并判定分歧。
  const handleDiagnoseAll = useCallback(async () => {
    setIsDiagnosingAll(true);
    const requestId = ++toolInstallationRequestSequence;
    try {
      const reports = await settingsApi.probeToolInstallations([...TOOL_NAMES]);
      const next: Partial<Record<ToolName, ToolInstallation[]>> = {};
      let conflicts = 0;
      for (const report of reports) {
        if (report.is_conflict) {
          next[report.tool as ToolName] = report.installs;
          conflicts += 1;
        }
      }
      commitInstallReports(reports, requestId);
      setToolDiagnostics(next);
      if (conflicts === 0) {
        toast.info(t("settings.toolDiagnoseNoConflict"), { closeButton: true });
      } else {
        // 冲突列表在对应行里展开（AppsPage 看 toolDiagnostics 自动展开），这里只说一句
        toast.warning(
          t("settings.toolDiagnoseConflicts", { count: conflicts }),
          {
            closeButton: true,
          },
        );
      }
    } catch (error) {
      console.error("[useToolManagement] Diagnose all failed", error);
      toast.error(t("settings.toolDiagnoseFailed"), {
        description: extractErrorMessage(error) || undefined,
        closeButton: true,
      });
    } finally {
      setIsDiagnosingAll(false);
    }
  }, [t]);

  // 已通过必要的确认后，各工具独立提交、刷新和解锁；安装写入由后端串行调度。
  const executeRun = useCallback(
    async (
      toolNames: ToolName[],
      action: ToolLifecycleAction,
      wslOverrides: Record<string, WslShellPreference>,
      uninstallPlan?: ToolUninstallPlan,
    ) => {
      const isBatch = toolNames.length > 1;

      // 每个工具独立调用后端，一个失败不会中断其它工具。
      // soft=true 表示"命令成功执行但结果仍需用户介入"（版本没变/无法运行/卸载待核实），
      // 与命令本身报错（soft=false）区别对待：前者不算硬失败，toast 降级为 warning。
      const failures: {
        toolName: ToolName;
        detail: string;
        soft: boolean;
        kind?: "notRunnable" | "versionUnchanged";
      }[] = [];
      let succeeded = 0;

      await Promise.all(
        toolNames.map(async (toolName) => {
          try {
            const previousTool = toolVersionByName.get(toolName);
            const previousVersion = previousTool?.version ?? null;
            const previousLatestVersion = previousTool?.latest_version ?? null;

            if (action === "uninstall") {
              await settingsApi.runToolLifecycleAction(
                [toolName],
                action,
                wslOverrides,
                uninstallPlan,
              );
            } else {
              await settingsApi.runToolLifecycleAction(
                [toolName],
                action,
                wslOverrides,
              );
            }
            if (action === "uninstall") {
              appliedToolInstallationRequests.set(
                toolName,
                ++toolInstallationRequestSequence,
              );
              const nextReports = { ...toolManagementState.installReports };
              delete nextReports[toolName];
              updateToolManagementState({ installReports: nextReports });
              setToolDiagnostics((prev) => {
                const next = { ...prev };
                delete next[toolName];
                return next;
              });
            }
            // 静默执行真正结束后刷新该工具版本，卡片立即反映结果。
            const refreshed = await refreshToolVersions(
              [toolName],
              wslOverrides,
            );
            const tool = refreshed.find((t) => t.name === toolName);
            if (action === "uninstall") {
              const diagnosed = await diagnoseToolSilently(toolName);
              const warnings: string[] = [];
              if (!tool || !diagnosed) {
                warnings.push(t("settings.toolUninstallCheckFailed"));
              }
              if (
                uninstallPlan &&
                hermesUninstallMayLeaveFiles(uninstallPlan)
              ) {
                warnings.push(t("settings.toolUninstallHermesWindowsHint"));
              }
              if (tool?.version || tool?.installed_but_broken) {
                toast.info(t("settings.toolUninstallRemaining"), {
                  description: TOOL_DISPLAY_NAMES[toolName],
                  closeButton: true,
                });
              }
              if (warnings.length > 0) {
                failures.push({
                  toolName,
                  detail: warnings.join("\n"),
                  soft: true,
                });
                return;
              }
              succeeded += 1;
              return;
            }
            if (tool?.version) {
              const latestVersion =
                tool.latest_version ?? previousLatestVersion;
              const versionUnchangedAfterUpdate =
                action === "update" &&
                Boolean(previousVersion) &&
                tool.version === previousVersion &&
                isUpdateAvailable(tool.version, latestVersion);

              if (versionUnchangedAfterUpdate) {
                // 有些上游 updater 会在未实际改动版本时仍返回 0。这里用刷新后的
                // 当前版本 + latest_version 再确认一次，避免给用户误报升级成功。
                failures.push({
                  toolName,
                  detail: t("settings.toolActionVersionUnchanged", {
                    version: tool.version,
                    latest: latestVersion ?? t("common.unknown"),
                  }),
                  soft: true,
                  kind: "versionUnchanged",
                });
                void diagnoseToolSilently(toolName);
              } else {
                succeeded += 1;
                // 升级成功后无条件补诊：版本没变多半被另一处遮蔽，版本变了另一处也可能仍在，
                // 两种都要刷新冲突展示（diagnoseToolSilently 无冲突时会自动清旧）。
                if (action === "update") {
                  void diagnoseToolSilently(toolName);
                }
              }
            } else {
              // 命令退出码为 0、但刷新后仍探不到版本：多半是"装上了却跑不起来"
              // （如 openclaw 要求更高的 Node 版本）。refreshToolVersions 的 merge 已把
              // version 置空并写入后端 error，这里只需归类为软失败并展示原因。
              const detail =
                tool?.error?.trim() || t("settings.toolNotRunnable");
              failures.push({
                toolName,
                detail,
                soft: true,
                kind: "notRunnable",
              });
              // 装了却跑不起来同样可能源于多处安装，自动诊断帮用户定位。
              void diagnoseToolSilently(toolName);
            }
          } catch (error) {
            const detail = extractErrorMessage(error) || String(error);
            if (detail === "TOOL_ACTION_IN_PROGRESS") {
              toast.info(t("settings.toolActionInProgress"), {
                description: t("settings.toolActionInProgressDetail", {
                  tool: TOOL_DISPLAY_NAMES[toolName],
                }),
                closeButton: true,
              });
              return;
            }
            console.error(
              `[useToolManagement] Failed to run tool action for ${toolName}`,
              error,
            );
            const collisionPath = npmBinCollisionPath(detail);
            failures.push({
              toolName,
              detail: collisionPath
                ? t("settings.toolActionBinCollision", { path: collisionPath })
                : detail,
              soft: false,
            });
          } finally {
            releaseTools([toolName]);
          }
        }),
      );

      if (action === "install" || action === "uninstall") {
        void queryClient.invalidateQueries({
          queryKey: AUTH_CENTER_INSTALL_STATUS_KEY,
        });
      }

      const actionLabel =
        action === "install"
          ? t("settings.toolInstall")
          : action === "uninstall"
            ? t("settings.toolUninstall")
            : t("settings.toolUpdate");

      if (failures.length === 0) {
        if (succeeded > 0) {
          toast.success(
            t("settings.toolActionDone", {
              count: succeeded,
              action: actionLabel,
            }),
            { closeButton: true },
          );
        }
        return;
      }

      // 批量场景每个失败只摘取错误末行（最相关），单工具场景给出完整详情。
      const lastLine = (text: string) => {
        const lines = text.trim().split("\n").filter(Boolean);
        return lines[lines.length - 1] ?? text;
      };
      const failureDescription = isBatch
        ? failures
            .map(
              (f) => `${TOOL_DISPLAY_NAMES[f.toolName]}: ${lastLine(f.detail)}`,
            )
            .join("\n")
        : failures[0]?.detail;

      const hardFailures = failures.filter((f) => !f.soft);
      const allSoftVersionUnchanged =
        failures.length > 0 &&
        failures.every((f) => f.soft && f.kind === "versionUnchanged");

      if (succeeded === 0 && hardFailures.length === 0) {
        // 命令均成功执行、但结果需要用户介入（版本没变 / 无法运行 / 卸载待核实）
        // → 降级为 warning 并解释原因。
        toast.warning(
          action === "uninstall"
            ? t("settings.toolUninstallWarningTitle")
            : allSoftVersionUnchanged
              ? t("settings.toolActionVersionUnchangedTitle")
              : t("settings.toolActionInstalledNotRunnable"),
          {
            description: failureDescription || undefined,
            closeButton: true,
          },
        );
      } else if (succeeded === 0) {
        toast.error(
          t(
            action === "uninstall"
              ? "settings.toolUninstallFailed"
              : "settings.toolActionFailed",
          ),
          {
            description: failureDescription || undefined,
            closeButton: true,
          },
        );
      } else {
        // 部分成功：用 warning 汇总成败数量，详情列出失败的工具。
        toast.warning(
          t("settings.toolActionPartial", {
            succeeded,
            failed: failures.length,
            action: actionLabel,
          }),
          { description: failureDescription || undefined, closeButton: true },
        );
      }
    },
    [
      t,
      toolVersionByName,
      refreshToolVersions,
      diagnoseToolSilently,
      releaseTools,
    ],
  );

  // 单独升级与全部升级共用按工具加锁的入口，自动跳过已在处理的工具。
  const handleRunToolAction = useCallback(
    async (
      requestedTools: ToolName[],
      action: ToolLifecycleAction,
      options?: { fromBatchEntry?: boolean; uninstallPlan?: ToolUninstallPlan },
    ) => {
      const toolNames = requestedTools.filter(
        (name) => !toolManagementState.busyTools.has(name),
      );
      if (toolNames.length === 0) return;
      // 确认可能发生在重新挂载的页面，执行与结果刷新均使用提交时的参数快照。
      const wslOverrides = Object.fromEntries(
        Object.entries(wslShellByTool).map(([name, pref]) => [
          name,
          { ...pref },
        ]),
      );
      updateToolManagementState({
        busyTools: new Map([
          ...toolManagementState.busyTools,
          ...toolNames.map((name) => [name, action] as const),
        ]),
      });
      // 锁移交给 executeRun 或确认队列后，由其负责释放；入口只释放未移交的工具。
      let toolsToRelease = toolNames;
      // 全部升级即使只剩一个工具，也在预检和执行期间显示进度。
      const fromBatchEntry = options?.fromBatchEntry ?? false;
      if (fromBatchEntry) {
        updateToolManagementState({ batchAction: action });
      }
      try {
        if (action === "install" || action === "uninstall") {
          toolsToRelease = [];
          await executeRun(
            toolNames,
            action,
            wslOverrides,
            options?.uninstallPlan,
          );
          return;
        }
        let reports: ToolInstallationReport[];
        try {
          reports = await settingsApi.probeToolInstallations(toolNames);
        } catch (error) {
          // 探测失败不应阻断升级：退回直接执行（等同旧行为）。
          console.error(
            "[useToolManagement] probeToolInstallations failed",
            error,
          );
          toolsToRelease = [];
          await executeRun(toolNames, action, wslOverrides);
          return;
        }
        // 认不出安装渠道的原生安装（winget / Scoop / 手动下载的二进制等）不执行升级：
        // 退回 npm 只会另装一份 npm 版（#7650）。跳过并提示用原安装方式升级，其余照常。
        const unmanaged = reports.filter((r) => r.unmanaged);
        if (unmanaged.length > 0) {
          toast.warning(t("settings.toolUpgradeUnmanagedTitle"), {
            description: unmanaged
              .map((r) => {
                const defaultInstall =
                  r.installs.find((i) => i.is_path_default) ?? r.installs[0];
                return defaultInstall?.source === "desktop"
                  ? t("settings.toolUpgradeDesktopManagedDetail")
                  : t("settings.toolUpgradeUnmanagedDetail", {
                      tool: toolDisplayName(r.tool),
                      path: defaultInstall?.path ?? "",
                    });
              })
              .join("\n"),
            closeButton: true,
          });
        }
        const runnableTools = toolNames.filter(
          (name) => !unmanaged.some((r) => r.tool === name),
        );
        if (runnableTools.length === 0) return;
        toolsToRelease = toolNames.filter(
          (name) => !runnableTools.includes(name),
        );
        const needConfirm = reports.filter(
          (r) => r.needs_confirmation && !r.unmanaged,
        );
        if (needConfirm.length === 0) {
          await executeRun(runnableTools, action, wslOverrides);
          return;
        }
        // 并发探测的确认按到达顺序排队，切页后也能继续确认或取消。
        updateToolManagementState({
          pendingUpgrades: [
            ...toolManagementState.pendingUpgrades,
            {
              toolNames: runnableTools,
              plans: needConfirm,
              fromBatchEntry,
              wslShellByTool: wslOverrides,
            },
          ],
        });
      } finally {
        if (fromBatchEntry) {
          updateToolManagementState({ batchAction: null });
        }
        releaseTools(toolsToRelease);
      }
    },
    [executeRun, releaseTools, t, wslShellByTool],
  );

  const handleConfirmUpgrade = useCallback(() => {
    if (
      !pendingUpgrade ||
      toolManagementState.pendingUpgrades[0] !== pendingUpgrade
    )
      return;
    updateToolManagementState({
      pendingUpgrades: toolManagementState.pendingUpgrades.slice(1),
    });
    const {
      toolNames,
      fromBatchEntry,
      wslShellByTool: wslOverrides,
    } = pendingUpgrade;
    if (fromBatchEntry) {
      updateToolManagementState({ batchAction: "update" });
    }
    void executeRun(toolNames, "update", wslOverrides).finally(() => {
      if (fromBatchEntry) {
        updateToolManagementState({ batchAction: null });
      }
    });
  }, [pendingUpgrade, executeRun]);

  const handleCancelUpgrade = useCallback(() => {
    if (
      !pendingUpgrade ||
      toolManagementState.pendingUpgrades[0] !== pendingUpgrade
    )
      return;
    updateToolManagementState({
      pendingUpgrades: toolManagementState.pendingUpgrades.slice(1),
    });
    releaseTools(pendingUpgrade.toolNames);
  }, [pendingUpgrade, releaseTools]);

  // 全量刷新和诊断仍等待升级结束；各工具的操作只受自身忙碌状态影响。
  const isAnyBusy = busyTools.size > 0;
  // 最近一次全量检查完成的时刻；0 表示还没完整查过一次
  const lastCheckedAt =
    toolVersionsCache && toolVersionsCache.at > 0 ? toolVersionsCache.at : null;

  return {
    toolVersionByName,
    installReports,
    isLoadingTools,
    loadingTools,
    busyTools,
    toolProgress,
    batchAction,
    pendingUpgrade,
    updatableToolNames,
    toolDiagnostics,
    isDiagnosingAll,
    isAnyBusy,
    lastCheckedAt,
    wslShellByTool,
    checkForUpdates,
    retryToolDetection: (toolName: ToolName) =>
      refreshToolVersions([toolName], wslShellByTool, {
        refreshInstallations: true,
      }),
    handleToolShellChange,
    handleToolShellFlagChange,
    handleDiagnoseAll,
    handleRunToolAction,
    handleConfirmUpgrade,
    handleCancelUpgrade,
    handleCopyInstallCommands,
  };
}
