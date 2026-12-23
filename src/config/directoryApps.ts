import type { AppId } from "@/lib/api";
import { qoderEdition } from "@/config/qoder";
import { workbuddyEdition } from "@/config/workbuddy";
import type { Settings } from "@/types";

/**
 * 能改配置目录的应用，一个应用一行，顺序与 `APP_SPECS` / `APP_IDS` 一致，也就是设置页里的顺序。
 * 设置字段、恢复默认用的主目录子文件夹、输入框占位文案，以及保存时目录变了
 * 要不要把当前供应商重新写进新目录（syncsLive），都只在这里写一次。
 */
export const DIRECTORY_APPS = [
  {
    app: "claude",
    field: "claudeConfigDir",
    defaultFolder: ".claude",
    placeholderKey: "settings.browsePlaceholderClaude",
    syncsLive: true,
  },
  {
    app: "claude-desktop",
    field: "claudeDesktopConfigDir",
    defaultFolder: ".config/Claude-3p/configLibrary",
    placeholderKey: "settings.browsePlaceholderClaudeDesktop",
    syncsLive: true,
  },
  {
    app: "codex",
    field: "codexConfigDir",
    defaultFolder: ".codex",
    placeholderKey: "settings.browsePlaceholderCodex",
    syncsLive: true,
  },
  {
    app: "gemini",
    field: "geminiConfigDir",
    defaultFolder: ".gemini",
    placeholderKey: "settings.browsePlaceholderGemini",
    syncsLive: true,
  },
  {
    app: "grokbuild",
    field: "grokConfigDir",
    defaultFolder: ".grok",
    placeholderKey: "settings.browsePlaceholderGrok",
    syncsLive: true,
  },
  {
    app: "opencode",
    field: "opencodeConfigDir",
    defaultFolder: ".config/opencode",
    placeholderKey: "settings.browsePlaceholderOpencode",
    syncsLive: true,
  },
  {
    app: "openclaw",
    field: "openclawConfigDir",
    defaultFolder: ".openclaw",
    placeholderKey: "settings.browsePlaceholderOpenclaw",
    syncsLive: true,
  },
  {
    app: "hermes",
    field: "hermesConfigDir",
    defaultFolder: ".hermes",
    placeholderKey: "settings.browsePlaceholderHermes",
    syncsLive: true,
  },
  {
    app: "pi",
    field: "piConfigDir",
    defaultFolder: ".pi/agent",
    placeholderKey: "settings.browsePlaceholderPi",
    syncsLive: false,
  },
  {
    app: "mcode",
    field: "mcodeConfigDir",
    defaultFolder: ".minimax",
    placeholderKey: "settings.browsePlaceholderMcode",
    syncsLive: false,
  },
  {
    app: "kimi",
    field: "kimiConfigDir",
    defaultFolder: ".kimi-code",
    placeholderKey: "settings.browsePlaceholderKimi",
    syncsLive: false,
  },
  {
    app: "dsh",
    field: "dshConfigDir",
    defaultFolder: ".dsh",
    placeholderKey: "settings.browsePlaceholderDsh",
    syncsLive: false,
  },
  {
    app: "agy",
    field: "agyConfigDir",
    defaultFolder: ".gemini",
    placeholderKey: "settings.browsePlaceholderAgy",
    syncsLive: true,
  },
  {
    app: "omp",
    field: "ompConfigDir",
    defaultFolder: ".omp/agent",
    placeholderKey: "settings.browsePlaceholderOmp",
    syncsLive: false,
  },
  {
    app: "copilot",
    field: "copilotConfigDir",
    defaultFolder: ".copilot",
    placeholderKey: "settings.browsePlaceholderCopilot",
    syncsLive: false,
  },
  {
    app: "workbuddy",
    field: "workbuddyConfigDir",
    defaultFolder: ".workbuddy",
    placeholderKey: "settings.browsePlaceholderWorkbuddy",
    syncsLive: false,
  },
  {
    app: "codebuddy",
    field: "codebuddyConfigDir",
    defaultFolder: ".codebuddy",
    placeholderKey: "settings.browsePlaceholderCodebuddy",
    syncsLive: false,
  },
  {
    app: "zcode",
    field: "zcodeConfigDir",
    defaultFolder: ".zcode",
    placeholderKey: "settings.browsePlaceholderZcode",
    syncsLive: true,
  },
  {
    app: "qoder",
    field: "qoderConfigDir",
    defaultFolder: ".qoder",
    placeholderKey: "settings.browsePlaceholderQoder",
    syncsLive: false,
  },
] as const satisfies readonly {
  app: AppId;
  field: keyof Settings;
  defaultFolder: string;
  placeholderKey: string;
  syncsLive: boolean;
}[];

type DirectoryApp = (typeof DIRECTORY_APPS)[number];
export type DirectoryAppId = DirectoryApp["app"];
export type DirectoryField =
  | DirectoryApp["field"]
  | "qoderCnConfigDir"
  | "workbuddyAiConfigDir";
export type DirectoryFields = Pick<Settings, DirectoryField>;

/** 含按版本拆分的全部目录覆盖字段（Qoder 额外带国内版 `qoderCnConfigDir`，WorkBuddy 额外带国际版 `workbuddyAiConfigDir`）。 */
export const ALL_DIRECTORY_FIELDS: readonly DirectoryField[] = [
  ...DIRECTORY_APPS.map(({ field }) => field),
  "qoderCnConfigDir",
  "workbuddyAiConfigDir",
];

/** 按当前激活版本解析应用在设置中对应的目录覆盖字段。 */
export const directoryFieldForApp = (
  app: DirectoryAppId,
  settings?: Pick<
    Settings,
    "qoderEdition" | "workbuddyEdition" | "language"
  > | null,
  language?: string,
): DirectoryField => {
  if (app === "qoder" && qoderEdition(settings, language) === "cn") {
    return "qoderCnConfigDir";
  }
  if (
    app === "workbuddy" &&
    workbuddyEdition(settings, language) === "global"
  ) {
    return "workbuddyAiConfigDir";
  }
  return DIRECTORY_APP[app].field;
};

/**
 * 没有可改配置目录的应用：LiveAgent 的数据目录由 K-brain 自己按 `LIVEAGENT_HOME` /
 * `K_BRAIN_HOME` / `~/.liveagent/data-dir.json` 决定，CC Switch 只跟随，不提供覆盖。
 */
const APPS_WITHOUT_DIRECTORY = [
  "liveagent",
] as const satisfies readonly AppId[];

// 编译期保证除上面列出的应用外，每个 AppId 都在 DIRECTORY_APPS 中有对应条目。
type _AssertAllAppsCovered =
  Exclude<
    AppId,
    DirectoryAppId | (typeof APPS_WITHOUT_DIRECTORY)[number]
  > extends never
    ? true
    : never;
const _ALL_APPS_COVERED: _AssertAllAppsCovered = true;
void _ALL_APPS_COVERED;

export const isDirectoryAppId = (app: AppId): app is DirectoryAppId =>
  !(APPS_WITHOUT_DIRECTORY as readonly AppId[]).includes(app);

export const DIRECTORY_APP = Object.fromEntries(
  DIRECTORY_APPS.map((entry) => [entry.app, entry]),
) as Record<DirectoryAppId, DirectoryApp>;

export const sanitizeDir = (value?: string | null): string | undefined => {
  if (!value) return undefined;
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : undefined;
};

/** 每个目录字段去掉首尾空白，空的变成 undefined；键按表的顺序 */
export const sanitizeDirectoryFields = (
  source: Partial<DirectoryFields> | null | undefined,
): DirectoryFields =>
  Object.fromEntries(
    ALL_DIRECTORY_FIELDS.map((field) => [field, sanitizeDir(source?.[field])]),
  ) as DirectoryFields;
