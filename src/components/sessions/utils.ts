import type { ReactNode } from "react";
import { createElement } from "react";
import type { AppId } from "@/lib/api";
import { isWindows } from "@/lib/platform";
import type { SessionMeta, SessionTextRange } from "@/types";

export const UNKNOWN_PROJECT_DIR_KEY = "__unknown_project_dir__";

/** 会话来源：19 个应用（Claude Desktop 没有自己的会话记录，用 Claude Code 的）。 */
export const SESSION_APP_IDS = [
  "claude",
  "codex",
  "opencode",
  "hermes",
  "gemini",
  "pi",
  "omp",
  "grokbuild",
  "openclaw",
  "mcode",
  "kimi",
  "codebuddy",
  "dsh",
  "agy",
  "copilot",
  "workbuddy",
  "zcode",
  "qoder",
  "stepcode",
] as const satisfies readonly AppId[];

export type SessionAppId = (typeof SESSION_APP_IDS)[number];

export const isSessionAppId = (value: string): value is SessionAppId =>
  (SESSION_APP_IDS as readonly string[]).includes(value);

/** 「会话记录在哪里」对话框：各来源的默认位置（改过配置目录的按改过的读）。 */
export const SESSION_SOURCE_PATHS: Record<SessionAppId, string[]> = {
  claude: ["~/.claude/projects"],
  codex: ["~/.codex/sessions", "~/.codex/archived_sessions"],
  gemini: ["~/.gemini/tmp/<project>/chats"],
  grokbuild: [
    "~/.grok/sessions",
    "~/.grok/archived_sessions",
    "~/.grok/agent-host/sessions",
    "~/.grok/agent-host-daemon/sessions",
  ],
  opencode: ["~/.local/share/opencode"],
  openclaw: [
    "~/.openclaw/agents/<agent>/agent/openclaw-agent.sqlite",
    "~/.openclaw/agents/<agent>/sessions",
  ],
  hermes: ["~/.hermes/state.db", "~/.hermes/sessions"],
  pi: ["~/.pi/agent/sessions"],
  omp: ["~/.omp/agent/sessions"],
  mcode: ["~/.minimax"],
  kimi: ["~/.kimi-code/sessions"],
  codebuddy: ["~/.codebuddy/projects"],
  dsh: ["~/.dsh/sessions/<project>/<session>/session.v*.jsonl[.zstd]"],
  workbuddy: ["~/.workbuddy/projects"],
  zcode: ["~/.zcode/cli/db/db.sqlite"],
  // 国际版和国内版的会话都列出来
  qoder: ["~/.qoder/projects", "~/.qoder-cn/projects"],
  agy: [
    "~/.gemini/antigravity-cli/brain/<conversation>/.system_generated/logs",
    "~/.gemini/antigravity/brain/<conversation>/.system_generated/logs",
    "~/.gemini/antigravity-ide/brain/<conversation>/.system_generated/logs",
    "~/.gemini/antigravity-acp/brain/<conversation>/.system_generated/logs",
    "~/.t3/userdata/providers/antigravity/<instance>/antigravity-acp/brain/<conversation>/.system_generated/logs",
    "<app data>/orca/agy-sessions/<chat>/brain/<conversation>/.system_generated/logs",
  ],
  copilot: ["~/.copilot/session-state"],
  stepcode: ["~/.stepcode/agent/sessions"],
};

/** 这些应用的会话只能在原软件里删（后端也会拒绝）：只删文件会让它们自己的索引失效。 */
const NATIVE_DELETE_HINT_KEYS: Record<string, string> = {
  mcode: "sessionManager.mcodeDeleteHint",
  dsh: "dsh.deleteSessionHint",
  copilot: "sessionManager.copilotDeleteHint",
  workbuddy: "workbuddy.deleteSessionHint",
  codebuddy: "sessionManager.codebuddyDeleteHint",
  zcode: "sessionManager.zcodeDeleteHint",
  qoder: "qoder.deleteSessionHint",
};

/** Antigravity 只有 CLI 的会话（`antigravity-cli/brain`）能在这里删（后端连索引一起清）；
 *  桌面版（`antigravity/brain`）、独立 IDE（`antigravity-ide/brain`）和 ACP 客户端
 *  （`antigravity-acp/brain`，如 T3 Code；Orca 是 `agy-sessions/<hash>/brain`）的会话索引由原软件维护，
 *  没有导出记录的会话也没有可删的来源。 */
const agyDeleteBlocked = (session: SessionMeta) =>
  !session.sourcePath ||
  !/[\\/]antigravity-cli[\\/]brain[\\/]/.test(session.sourcePath);

/** 不能在 CC Switch 里删除时，提示去哪里删的文案 key。 */
export const nativeDeleteHintKey = (
  session: SessionMeta,
): string | undefined => {
  if (session.providerId === "agy") {
    return agyDeleteBlocked(session)
      ? "sessionManager.agyDeleteHint"
      : undefined;
  }
  // OpenClaw 数据库里的会话由它的 Gateway 管理；旧版的 JSONL 会话仍可在这里删
  if (session.providerId === "openclaw") {
    return session.sourcePath?.startsWith("openclaw-sqlite:")
      ? "sessionManager.openclawDeleteHint"
      : undefined;
  }
  // Grok Build 2.x：CLI（agent-host）会话可以在 CC Switch 中删除（后端会探活并级联删除子代理）；
  // 桌面版（agent-host-daemon）的 SQLite 会话由桌面应用维护，只能在 Grok Build 里删。
  if (session.providerId === "grokbuild") {
    const sourcePath = session.sourcePath;
    if (!sourcePath?.startsWith("grokbuild-sqlite:")) {
      return undefined;
    }
    const isCliHost =
      /[\\/]agent-host[\\/]sessions[\\/]/.test(sourcePath) &&
      !/[\\/]agent-host-daemon[\\/]sessions[\\/]/.test(sourcePath);
    return isCliHost ? undefined : "sessionManager.grokBuildHostDeleteHint";
  }
  return NATIVE_DELETE_HINT_KEYS[session.providerId];
};

export const canDeleteSession = (session: SessionMeta) =>
  Boolean(session.sourcePath) && !nativeDeleteHintKey(session);

export interface SessionProjectGroup {
  key: string;
  projectDir: string | null;
  label: string;
  sessions: SessionMeta[];
  latest: number;
}

export type SessionTimeBucket = "today" | "yesterday" | "thisWeek" | "earlier";

export interface SessionTimeGroup {
  bucket: SessionTimeBucket;
  sessions: SessionMeta[];
}

export const getSessionKey = (session: SessionMeta) =>
  `${session.providerId}:${session.sessionId}:${session.sourcePath ?? ""}`;

export const getSessionTime = (session: SessionMeta) =>
  session.lastActiveAt ?? session.createdAt ?? 0;

export const sortSessionsByTime = (sessions: SessionMeta[]) =>
  [...sessions].sort((a, b) => getSessionTime(b) - getSessionTime(a));

/** Codex / Grok Build 把归档的会话放在 archived_sessions 目录下。 */
export const isArchivedSession = (session: SessionMeta) =>
  (session.providerId === "codex" || session.providerId === "grokbuild") &&
  /[\\/]archived_sessions[\\/]/.test(session.sourcePath ?? "");

export const getBaseName = (value?: string | null) => {
  if (!value) return "";
  const trimmed = value.trim();
  if (!trimmed) return "";
  const normalized = trimmed.replace(/[\\/]+$/, "");
  const parts = normalized.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] || trimmed;
};

/** 家目录写成 ~，路径短一些。 */
export const shortenHomePath = (value: string) =>
  value
    .replace(/^\/Users\/[^/]+(?=\/|$)/, "~")
    .replace(/^\/home\/[^/]+(?=\/|$)/, "~")
    .replace(/^[A-Za-z]:\\Users\\[^\\]+(?=\\|$)/, "~");

/** 「10月1日 08:12」这类短格式，跟随系统语言。 */
export const formatShortDateTime = (value?: number) => {
  if (!value) return "";
  return new Date(value).toLocaleString(undefined, {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
};

/** 阅读页里单条消息的时间：月日 + 时分，不是今年的再带上年份（如「10月1日 16:29」） */
export const formatMessageTime = (value?: number) => {
  if (!value) return "";
  const date = new Date(value);
  return date.toLocaleString(undefined, {
    ...(date.getFullYear() !== new Date().getFullYear()
      ? { year: "numeric" as const }
      : {}),
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
};

export const formatClock = (value?: number) => {
  if (!value) return "";
  return new Date(value).toLocaleTimeString(undefined, {
    hour: "2-digit",
    minute: "2-digit",
  });
};

export const formatRelativeTime = (
  value: number | undefined,
  t: (key: string, options?: Record<string, unknown>) => string,
) => {
  if (!value) return "";
  const now = Date.now();
  const diff = now - value;
  const minutes = Math.floor(diff / 60000);
  const hours = Math.floor(diff / 3600000);
  const days = Math.floor(diff / 86400000);

  if (minutes < 1) return t("sessionManager.justNow");
  if (minutes < 60) return t("sessionManager.minutesAgo", { count: minutes });
  if (hours < 24) return t("sessionManager.hoursAgo", { count: hours });
  if (days < 7) return t("sessionManager.daysAgo", { count: days });
  return new Date(value).toLocaleDateString(undefined, {
    month: "short",
    day: "numeric",
  });
};

export const formatSessionTitle = (session: SessionMeta) => {
  return (
    session.title ||
    getBaseName(session.projectDir) ||
    session.sessionId.slice(0, 8)
  );
};

/** 第二行的「最后：…」：summary 和标题相同时不写。 */
export const getSessionLastText = (session: SessionMeta) => {
  const summary = session.summary?.trim();
  if (!summary) return "";
  if (summary === formatSessionTitle(session).trim()) return "";
  return summary;
};

/**
 * 分组用的目录 key：去掉末尾分隔符；Windows 路径（盘符或 UNC 开头）不分大小写、
 * `/` 统一成 `\`，`D:\demo` 和 `d:/demo/` 归为同一组。只用来比较，显示仍用原路径。
 */
const getProjectDirKey = (projectDir: string) => {
  const isWindowsPath = /^(?:[A-Za-z]:[\\/]|\\\\[^\\])/.test(projectDir);
  if (!isWindowsPath) return projectDir.replace(/(.)\/+$/, "$1");
  return projectDir
    .replace(/\//g, "\\")
    .replace(/(.)\\+$/, "$1")
    .toLowerCase();
};

/**
 * Codex 桌面版不带项目的聊天，工作目录建在 `<Documents>/Codex/<YYYY-MM-DD>/<slug>`，
 * 一次一个目录；桌面端侧栏把它们统一放在「最近」里。捕获组是 `<Documents>/Codex`。
 */
const CODEX_CHAT_DIR_RE =
  /^(.*[\\/]Documents[\\/]Codex)[\\/]\d{4}-\d{2}-\d{2}[\\/][^\\/]+[\\/]*$/i;

const CODEX_CHATS_KEY_PREFIX = "__codex_chats__:";

/**
 * 按项目目录分组（选了「全部应用」时跨应用合并）。组按组内最近一条排序，未知目录排最后；
 * 组内保持传入顺序。Codex 桌面版不带项目的聊天合成一组（和桌面端一致），组目录显示
 * `<Documents>/Codex`。
 */
export const groupSessionsByProject = (
  sessions: SessionMeta[],
  unknownDirectoryLabel: string,
  codexChatsLabel: string,
): SessionProjectGroup[] => {
  const groups = new Map<string, SessionProjectGroup>();

  sessions.forEach((session) => {
    const rawDir = session.projectDir?.trim() || null;
    const codexChatsRoot = rawDir?.match(CODEX_CHAT_DIR_RE)?.[1] ?? null;
    const projectDir = codexChatsRoot ?? rawDir;
    const key = codexChatsRoot
      ? CODEX_CHATS_KEY_PREFIX + getProjectDirKey(codexChatsRoot)
      : projectDir
        ? getProjectDirKey(projectDir)
        : UNKNOWN_PROJECT_DIR_KEY;
    let group = groups.get(key);
    if (!group) {
      group = {
        key,
        projectDir,
        label: codexChatsRoot
          ? codexChatsLabel
          : projectDir
            ? getBaseName(projectDir) || projectDir
            : unknownDirectoryLabel,
        sessions: [],
        latest: 0,
      };
      groups.set(key, group);
    }
    group.sessions.push(session);
    group.latest = Math.max(group.latest, getSessionTime(session));
  });

  return Array.from(groups.values()).sort((a, b) => {
    if (a.projectDir === null) return 1;
    if (b.projectDir === null) return -1;
    return b.latest - a.latest;
  });
};

const startOfDay = (value: number) => {
  const date = new Date(value);
  date.setHours(0, 0, 0, 0);
  return date.getTime();
};

/** 本周从周一算起。 */
export const getSessionTimeBucket = (
  value: number,
  now = Date.now(),
): SessionTimeBucket => {
  const today = startOfDay(now);
  const day = startOfDay(value);
  if (day >= today) return "today";
  const yesterday = startOfDay(today - 12 * 3600000);
  if (day >= yesterday) return "yesterday";
  const weekday = (new Date(today).getDay() + 6) % 7; // 周一 = 0
  const weekStart = startOfDay(today - weekday * 86400000 + 12 * 3600000);
  return day >= weekStart ? "thisWeek" : "earlier";
};

/** 按时间平铺：今天 / 昨天 / 本周 / 更早（传入的会话已按时间倒序）。 */
export const groupSessionsByTime = (
  sessions: SessionMeta[],
  now = Date.now(),
): SessionTimeGroup[] => {
  const order: SessionTimeBucket[] = [
    "today",
    "yesterday",
    "thisWeek",
    "earlier",
  ];
  const buckets = new Map<SessionTimeBucket, SessionMeta[]>();
  sessions.forEach((session) => {
    const bucket = getSessionTimeBucket(getSessionTime(session), now);
    const list = buckets.get(bucket) ?? [];
    list.push(session);
    buckets.set(bucket, list);
  });
  return order
    .filter((bucket) => buckets.has(bucket))
    .map((bucket) => ({ bucket, sessions: buckets.get(bucket)! }));
};

/** 恢复命令前面加上进入项目目录：macOS/Linux 用 POSIX 的 `cd '...' && ...`；
 *  Windows 的恢复命令是 PowerShell 语法（`&&` 在 Windows PowerShell 5.1 里是语法错误），
 *  改用 `Set-Location '...'` 串接，路径里的单引号按 PowerShell 规则双写。 */
export const buildCdResumeCommand = (projectDir: string, command: string) =>
  isWindows()
    ? `Set-Location '${projectDir.replace(/'/g, "''")}'; ${command}`
    : `cd '${projectDir.replace(/'/g, `'\\''`)}' && ${command}`;

/** A list search can match separate terms. A reader Find string is literal. */
export type SessionQuery = string | readonly string[];

export const sessionSearchTerms = (query: string) => [
  ...new Set(query.trim().toLowerCase().split(/\s+/).filter(Boolean)),
];

/** 非重叠的小写字符串匹配，位置映射回原文的 UTF-16 偏移。 */
export function* findTextMatches(text: string, query: string) {
  const needle = query.trim().toLowerCase();
  if (!needle) return;
  const haystack = text.toLowerCase();
  let at = haystack.indexOf(needle);
  if (at < 0) return;

  // ASCII 小写长度不变；大段日志不需要逐码点构建偏移数组。
  if (!/[^\x00-\x7f]/.test(text)) {
    while (at >= 0) {
      yield { start: at, end: at + needle.length };
      at = haystack.indexOf(needle, at + needle.length);
    }
    return;
  }

  // 内容必须整串小写以保留词尾 Σ → ς；逐码点小写只用于计算偏移长度。
  // 默认 Unicode 小写的上下文规则不会改变长度，İ → i + ◌̇ 则映射回同一码点。
  const offsets: number[] = [];
  let originalAt = 0;
  for (const point of text) {
    const length = point.toLowerCase().length;
    for (let i = 0; i < length; i += 1) {
      offsets.push(originalAt);
    }
    originalAt += point.length;
  }

  while (at >= 0) {
    const last = offsets[at + needle.length - 1];
    yield {
      start: offsets[at],
      end: last + (text.codePointAt(last)! > 0xffff ? 2 : 1),
    };
    at = haystack.indexOf(needle, at + needle.length);
  }
}

/** 只渲染纯文本和已验证的原文范围，不重新匹配截断后的上下文。 */
export const highlightTextRanges = (
  text: string,
  ranges: readonly SessionTextRange[],
): ReactNode => {
  if (!Array.isArray(ranges)) return text;
  const valid = ranges
    .filter(
      (range) =>
        range &&
        Number.isInteger(range.start) &&
        Number.isInteger(range.end) &&
        range.start >= 0 &&
        range.start < range.end &&
        range.end <= text.length &&
        !(range.start > 0 && text.codePointAt(range.start - 1)! > 0xffff) &&
        !(text.codePointAt(range.end - 1)! > 0xffff),
    )
    .map(({ start, end }) => ({ start, end }))
    .sort((a, b) => a.start - b.start || a.end - b.end);
  const matches: SessionTextRange[] = [];
  for (const match of valid) {
    const previous = matches[matches.length - 1];
    // 小写扩展中的不同匹配可能覆盖同一原文码点；合并，避免重复显示原文。
    if (previous && match.start < previous.end) {
      previous.end = Math.max(previous.end, match.end);
    } else {
      matches.push(match);
    }
  }
  if (!matches.length) return text;

  const parts: ReactNode[] = [];
  let cursor = 0;
  for (const { start, end } of matches) {
    parts.push(
      text.slice(cursor, start),
      createElement(
        "mark",
        {
          key: start,
          className: "rounded-sm bg-warning-soft px-0.5 text-inherit",
        },
        text.slice(start, end),
      ),
    );
    cursor = end;
  }
  parts.push(text.slice(cursor));
  return parts;
};

export const highlightText = (text: string, query: SessionQuery): ReactNode => {
  const terms = typeof query === "string" ? [query] : query;
  return highlightTextRanges(
    text,
    terms.flatMap((term) => [...findTextMatches(text, term)]),
  );
};

/** 截取并压缩空白，把完整原文的命中范围映射到最终摘录的 UTF-16 坐标。 */
export const createHighlightedSnippet = (
  text: string,
  matches: readonly SessionTextRange[],
  start = 0,
  end = text.length,
): { text: string; highlights: SessionTextRange[] } => {
  const source = text.slice(start, end);
  const starts: number[] = [];
  const ends: number[] = [];
  let snippet = start > 0 ? "…" : "";
  for (const part of source.matchAll(/\s+|\S+/g)) {
    const value = part[0];
    const whitespace = /^\s/.test(value);
    const offset = snippet.length;
    snippet += whitespace ? " " : value;
    for (let i = 0; i < value.length; i += 1) {
      starts[part.index + i] = offset + (whitespace ? 0 : i);
      ends[part.index + i] = offset + (whitespace ? 1 : i + 1);
    }
  }
  const highlights = matches.flatMap((match) => {
    const left = Math.max(start, match.start);
    const right = Math.min(end, match.end);
    return left < right
      ? [{ start: starts[left - start], end: ends[right - start - 1] }]
      : [];
  });
  return {
    text: snippet + (end < text.length ? "…" : ""),
    highlights,
  };
};

export const countMatches = (text: string, query: SessionQuery) => {
  const terms =
    typeof query === "string" ? [query.trim().toLowerCase()] : query;
  const haystack = text.toLowerCase();
  let count = 0;
  for (const needle of terms) {
    if (!needle) continue;
    let at = haystack.indexOf(needle);
    while (at >= 0) {
      count += 1;
      at = haystack.indexOf(needle, at + needle.length);
    }
  }
  return count;
};
