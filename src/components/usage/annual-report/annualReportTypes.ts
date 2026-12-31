// 年度报告模型对界面的输出。只有数字、标识和文案 key，不含任何语言的句子。
import type { UsageSummary } from "@/types/usage";

/** 界面怎么格式化这个数：ratio 是 0..1，usd 是美元（显示时按货币设置换算） */
export type AnnualValueUnit =
  | "tokens"
  | "count"
  | "days"
  | "weeks"
  | "ratio"
  | "times"
  | "usd";

/** 徽章条件、画像依据里出现的指标 */
export type AnnualMetricId =
  | "totalTokens"
  | "outputTokens"
  | "peakDayTokens"
  | "activeDays"
  | "longestStreak"
  | "activeWeeks"
  | "cacheHitRate"
  | "regularModels"
  | "usedModels"
  | "regularTools"
  | "multiToolDays"
  | "lightModelShare"
  | "topModelShare"
  | "weekendShare"
  | "nightShare"
  | "morningShare"
  | "commands"
  | "commandFailures"
  | "commandSuccessRate"
  | "commits"
  | "buildTests"
  | "buildTestPassRate"
  | "subagents"
  | "skills"
  | "skillCalls"
  | "rarelyUsedSkills"
  | "mcpServers"
  | "mcpCalls"
  | "mcpSuccessRate"
  | "peakToAverage"
  | "cost";

/** 带单位的指标值。文案 key：`usage.annualReport.metrics.<metric>`，参数 value */
export interface AnnualMetricValue {
  metric: AnnualMetricId;
  unit: AnnualValueUnit;
  value: number;
}

export interface AnnualCopy {
  key: string;
  params: Record<string, AnnualMetricValue>;
}

// ── 01 封面、03 年历、海报：全年热力图 ────────────────────────────

/** 0 = 没有用量，1–4 对应 --heat-1…4 */
export type AnnualHeatLevel = 0 | 1 | 2 | 3 | 4;

export interface AnnualDayCell {
  dateKey: string; // YYYY-MM-DD
  monthIndex: number; // 0..11
  weekIndex: number; // 第几列，从 0 开始
  weekdayIndex: number; // 第几行，0 = 周一 .. 6 = 周日
  tokens: number;
  requests: number;
  level: AnnualHeatLevel;
  /** 当年还没到的日子 */
  future: boolean;
}

export interface AnnualHeatmap {
  /** 1 月 1 日到 12 月 31 日，每天一格，共 365 或 366 项 */
  days: AnnualDayCell[];
  /** 列数：53 或 54 */
  weekCount: number;
  /** 每月 1 日所在的列，固定 12 项 */
  monthStarts: { monthIndex: number; weekIndex: number }[];
}

// ── 02 总量 ──────────────────────────────────────────────────────

export type AnnualTokenPartId = "cacheRead" | "cacheWrite" | "input" | "output";

/** 四项构成，固定按 cacheRead、cacheWrite、input、output 排 */
export interface AnnualTokenPart {
  id: AnnualTokenPartId;
  tokens: number;
  share: number; // 0..1
}

// ── 03 年历 ──────────────────────────────────────────────────────

export interface AnnualMonthPoint {
  monthIndex: number; // 0..11
  tokens: number;
  requests: number;
  costUsd: number;
  activeDays: number;
  ratio: number; // 0..1 relative to peak month
  /** 占全年的比例，0..1；画柱子、判断「不到 0.1%」用 */
  share: number;
  /** 占全年的百分比，一位小数；12 项相加正好 100（全年没有 Token 时都是 0） */
  sharePercent: number;
}

export interface AnnualStreakRange {
  days: number;
  startKey: string; // YYYY-MM-DD
  endKey: string; // YYYY-MM-DD
}

// ── 04 作息 ──────────────────────────────────────────────────────

export interface AnnualWeekdayPoint {
  weekdayIndex: number; // 0 = Monday .. 6 = Sunday
  tokens: number;
  requests: number;
  activeDays: number;
  ratio: number; // 0..1 relative to peak weekday
  share: number; // 0..1，占全年 Token 的比例
}

export interface AnnualHourPoint {
  hour: number; // 0..23
  tokens: number;
  requests: number;
  share: number; // 0..1，占各小时合计的比例
}

/** 从 from 那天起累计；周末占比和最忙的星期几是全年口径，在 AnnualReportData 上 */
export interface AnnualHours {
  from: string; // YYYY-MM-DD
  points: AnnualHourPoint[]; // 固定 24 项
  busiest: AnnualHourPoint;
  nightShare: number; // 0–5 点（不含 5 点）
  morningShare: number; // 5–9 点（不含 9 点）
}

// ── 05 阵容 ──────────────────────────────────────────────────────

/** 最多 4 行：工具超过 4 个时前 3 行是工具，第 4 行是合并的「其他」 */
export interface AnnualToolRow {
  /** null = 「其他」 */
  appType: string | null;
  /** 这一行合并了几个工具，单个工具是 1 */
  toolCount: number;
  tokens: number;
  requests: number;
  share: number; // 0..1
}

// ── 06 手艺 ──────────────────────────────────────────────────────

export interface AnnualActivityCount {
  total: number;
  succeeded: number;
  failed: number;
  /** 成功 ÷（成功 + 失败）；没有一次知道结果时为 null */
  successRate: number | null;
}

export interface AnnualActivity {
  from: string; // YYYY-MM-DD
  commands: AnnualActivityCount;
  /** 屏上的「git 提交」用 succeeded */
  commits: AnnualActivityCount;
  buildTests: AnnualActivityCount;
  mcp: AnnualActivityCount;
  mcpServers: number;
  /** Skill 调用次数在 total */
  skill: AnnualActivityCount;
  skills: number;
  skillsUsedOnceOrTwice: number;
  subagents: AnnualActivityCount;
}

// ── 07 徽章 ──────────────────────────────────────────────────────

export type AnnualBadgeId =
  | "token_whale"
  | "active_days"
  | "daily_streak"
  | "week_regular"
  | "output_master"
  | "cache_master"
  | "peak_day"
  | "model_sommelier"
  | "model_taster"
  | "tool_hopper"
  | "multi_tool_day"
  | "frugal_mix"
  | "weekend_warrior"
  | "night_owl"
  | "early_bird"
  | "terminal_ninja"
  | "commit_crafter"
  | "test_runner"
  | "steady_hand"
  | "green_build"
  | "hive_mind"
  | "skill_collector"
  | "mcp_conductor";

/** 炫彩是 prismatic；locked = 待点亮 */
export type AnnualBadgeTier =
  | "locked"
  | "bronze"
  | "silver"
  | "gold"
  | "prismatic";

export interface AnnualBadgeCondition extends AnnualMetricValue {
  /** 下一档的目标；ratio 单位时差值按百分点写 */
  target: number;
  /** 还差多少，已满足时是 0 */
  gap: number;
}

/** 名称的文案 key：`usage.annualReport.badges.<id>` */
export interface AnnualBadge {
  id: AnnualBadgeId;
  tier: AnnualBadgeTier;
  /** 0 = 待点亮 .. 4 = 炫彩；四段进度条填满前几段 */
  tierIndex: 0 | 1 | 2 | 3 | 4;
  xp: number;
  /** false = 数据还没开始累计：写「暂无数据」，不要显示 0；此时 current 为空、next 为 null */
  available: boolean;
  /** 当前值，1–3 项，用「 · 」连接 */
  current: AnnualMetricValue[];
  /** 已达最高档或没有数据时为 null */
  next: {
    tier: Exclude<AnnualBadgeTier, "locked">;
    /** 第 tierIndex + 1 段画到哪里，0..0.95 */
    progress: number;
    /** 升下一档的全部条件 */
    conditions: AnnualBadgeCondition[];
    /** 最差的那个条件，「还差多少」写它 */
    worst: AnnualBadgeCondition;
  } | null;
}

export type AnnualLevelTitleId =
  | "trainee"
  | "apprentice"
  | "artisan"
  | "expert"
  | "master"
  | "grandmaster"
  | "legend";

/** 07 徽章底部、08 画像大字、海报 */
export interface AnnualLevel {
  level: number;
  titleId: AnnualLevelTitleId;
  xp: number;
  /** 升到下一级还要多少 XP */
  xpToNext: number;
  /** 下一级的称号 */
  nextTitleId: AnnualLevelTitleId;
  /** 本级内的进度，0..1 */
  progress: number;
}

export interface AnnualBadges {
  /** 屏上展示的 12 枚，已排好序 */
  showcase: AnnualBadge[];
  /** 内置徽章总数 */
  total: number;
  /** 点亮了几枚 */
  lit: number;
  tierCounts: Record<AnnualBadgeTier, number>;
  level: AnnualLevel;
}

// ── 08 画像、海报 ────────────────────────────────────────────────

export type AnnualTone = "neutral" | "roast";

/** 前 5 个说习惯，中间 3 个说节奏，都不沾边时只用 daysLogged */
export type AnnualPersonaClauseId =
  | "cacheSaver"
  | "longStreak"
  | "steadyCommands"
  | "manyModels"
  | "manyTools"
  | "nightShift"
  | "earlyBird"
  | "weekendWorker"
  | "daysLogged";

export type AnnualAdviceId =
  // 宜
  | "minimalTestCommand"
  | "lightModelForSmallTasks"
  | "nightIdeasToTodo"
  | "reuseSession"
  | "commitSmallSteps"
  | "splitToSubagents"
  // 忌
  | "retryWithoutReading"
  | "hoardSkills"
  | "keepFlakyMcp"
  | "cramIntoOneDay"
  | "fillWeekends"
  | "oneModelForAll";

/** 文案 key：`usage.annualReport.persona.clauses.<id>.<语气>.headline` / `.detail`，参数 value、cost */
export interface AnnualPersonaClause {
  id: AnnualPersonaClauseId;
  /** 大标题的一句，不带句末标点；两句由界面连接，海报上各占一行 */
  headline: Record<AnnualTone, AnnualCopy>;
  /** 标题下的说明，一句完整的话 */
  detail: Record<AnnualTone, AnnualCopy>;
}

/** 文案 key：`usage.annualReport.persona.advice.<id>`，没有参数 */
export interface AnnualAdvice {
  id: AnnualAdviceId;
  /** 两种语气共用 */
  text: AnnualCopy;
  /** 依据的数字，1–2 项 */
  evidence: AnnualMetricValue[];
}

export interface AnnualPersona {
  /** 1–2 句 */
  clauses: AnnualPersonaClause[];
  /** 锐评下面的依据标签 */
  evidence: AnnualMetricValue[];
  /** 宜，0–3 条 */
  dos: AnnualAdvice[];
  /** 忌，0–2 条 */
  donts: AnnualAdvice[];
}

// ── 旧界面仍在用，T04、T06 换掉后删 ───────────────────────────────

export type AnnualPersonaId =
  | "cacheAlchemist"
  | "polyglotConductor"
  | "marathonBuilder"
  | "weekendMaverick"
  | "hyperscaleArchitect"
  | "sparkExplorer";

export type AnnualPosterThemeId = "ember" | "acid" | "aurora";

export interface AnnualPersonaTrait {
  key:
    | "cacheHit"
    | "modelVariety"
    | "streak"
    | "weekend"
    | "scale"
    | "activeDays"
    | "topApp";
  value: string;
}

// ── 汇总 ─────────────────────────────────────────────────────────

export interface AnnualPeakDay {
  dateKey: string; // YYYY-MM-DD
  dateLabel: string; // YYYY.MM.DD
  shortDateLabel: string; // MM.DD
  tokens: number;
  requests: number;
}

export interface AnnualTopModel {
  model: string;
  tokens: number;
  requests: number;
  share: number; // 0..1 share of total model tokens
  barRatio: number; // 0..1 relative to #1 model
  tps: string | null;
}

export interface AnnualTopApp {
  appType: string;
  tokens: number;
  requests: number;
  share: number; // 0..1 share of total app tokens
}

export interface AnnualReportData {
  year: number;
  isEmpty: boolean;
  summary: UsageSummary;
  prevSummary: UsageSummary;
  yoyTokensPercent: number | null;
  equivalentBooks: number;
  firstActiveDate: string | null; // YYYY.MM.DD
  activeDays: number;
  longestStreak: number;
  currentStreak: number;
  monthly: AnnualMonthPoint[];
  peakMonth: AnnualMonthPoint | null;
  peakDay: AnnualPeakDay | null;
  weekdays: AnnualWeekdayPoint[];
  peakWeekday: AnnualWeekdayPoint | null;
  weekendShare: number; // 0..1
  topModels: AnnualTopModel[];
  distinctModelCount: number;
  topApps: AnnualTopApp[];
  distinctProviderCount: number;
  topProviderName: string | null;
  personaId: AnnualPersonaId;
  personaTraits: AnnualPersonaTrait[];

  /** 01、03、海报 */
  heatmap: AnnualHeatmap;
  /** 02：这一年到现在过了几天（往年是全年），日均输出的分母 */
  elapsedDays: number;
  /** 02 */
  outputPerDay: number;
  /** 02、08 */
  totalCostUsd: number;
  /** 02 */
  tokenParts: AnnualTokenPart[];
  /** 03 */
  longestStreakRange: AnnualStreakRange | null;
  /** 03：从首次使用的月份起、已经过完的月份里用量最少的；不足两个月时为 null。activeDays 可能是 0 */
  quietestMonth: AnnualMonthPoint | null;
  /** 04：没有数据时为 null，整屏不出现 */
  hours: AnnualHours | null;
  /** 05 */
  toolRows: AnnualToolRow[];
  /** 05：轻量模型占比 */
  lightModelShare: number;
  /** 06：没有数据时为 null，整屏不出现 */
  activity: AnnualActivity | null;
  /** 07；level 也给 08 和海报 */
  badges: AnnualBadges;
  /** 08、海报 */
  persona: AnnualPersona;
}
