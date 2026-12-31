import type { AnnualFacts } from "./annualBadges";
import type {
  AnnualAdvice,
  AnnualAdviceId,
  AnnualBadge,
  AnnualBadgeId,
  AnnualMetricId,
  AnnualMetricValue,
  AnnualPersona,
  AnnualPersonaClause,
  AnnualPersonaClauseId,
  AnnualTone,
  AnnualValueUnit,
} from "./annualReportTypes";

const PERSONA_KEY = "usage.annualReport.persona";
/** 设计稿的行数 */
const MAX_DOS = 3;
const MAX_DONTS = 2;
/** 大标题只连前两句，海报同样；说明把每一句都写上 */
export const PERSONA_HEADLINE_CLAUSES = 2;
/** 徽章到这一档（银）才拿来下结论 */
const CLAUSE_MIN_TIER = 2;

interface ClauseRule {
  id: AnnualPersonaClauseId;
  badge: AnnualBadgeId;
  metric: AnnualMetricId;
  unit: AnnualValueUnit;
}

/** 习惯、节奏、规模、手艺各一句，各取档位最高的；同档按这里的顺序 */
const HABIT_RULES: readonly ClauseRule[] = [
  {
    id: "cacheSaver",
    badge: "cache_master",
    metric: "cacheHitRate",
    unit: "ratio",
  },
  {
    id: "longStreak",
    badge: "daily_streak",
    metric: "longestStreak",
    unit: "days",
  },
  {
    id: "steadyCommands",
    badge: "steady_hand",
    metric: "commandSuccessRate",
    unit: "ratio",
  },
  {
    id: "manyModels",
    badge: "model_sommelier",
    metric: "regularModels",
    unit: "count",
  },
  {
    id: "manyTools",
    badge: "tool_hopper",
    metric: "regularTools",
    unit: "count",
  },
];

const RHYTHM_RULES: readonly ClauseRule[] = [
  {
    id: "nightShift",
    badge: "night_owl",
    metric: "nightShare",
    unit: "ratio",
  },
  {
    id: "earlyBird",
    badge: "early_bird",
    metric: "morningShare",
    unit: "ratio",
  },
  {
    id: "weekendWorker",
    badge: "weekend_warrior",
    metric: "weekendShare",
    unit: "ratio",
  },
];

const SCALE_RULES: readonly ClauseRule[] = [
  {
    id: "tokenScale",
    badge: "token_whale",
    metric: "totalTokens",
    unit: "tokens",
  },
  {
    id: "manyDays",
    badge: "active_days",
    metric: "activeDays",
    unit: "days",
  },
];

const CRAFT_RULES: readonly ClauseRule[] = [
  {
    id: "manyCommands",
    badge: "terminal_ninja",
    metric: "commands",
    unit: "count",
  },
  {
    id: "manyCommits",
    badge: "commit_crafter",
    metric: "commits",
    unit: "count",
  },
  {
    id: "manySubagents",
    badge: "hive_mind",
    metric: "subagents",
    unit: "count",
  },
];

interface PickedClause {
  id: AnnualPersonaClauseId;
  value: AnnualMetricValue;
}

function pickClause(
  rules: readonly ClauseRule[],
  facts: AnnualFacts,
  badges: AnnualBadge[],
): PickedClause[] {
  let best: { rule: ClauseRule; tier: number } | null = null;
  for (const rule of rules) {
    const tier = badges.find((b) => b.id === rule.badge)?.tierIndex ?? 0;
    if (tier >= CLAUSE_MIN_TIER && tier > (best?.tier ?? 0)) {
      best = { rule, tier };
    }
  }
  if (!best) return [];
  const { id, metric, unit } = best.rule;
  return [{ id, value: { metric, unit, value: facts[metric] ?? 0 } }];
}

function buildClause(
  { id, value }: PickedClause,
  cost: AnnualMetricValue,
): AnnualPersonaClause {
  const copy = (tone: AnnualTone, part: "headline" | "detail") => ({
    key: `${PERSONA_KEY}.clauses.${id}.${tone}.${part}`,
    params: { value, cost },
  });
  return {
    id,
    headline: {
      neutral: copy("neutral", "headline"),
      roast: copy("roast", "headline"),
    },
    detail: {
      neutral: copy("neutral", "detail"),
      roast: copy("roast", "detail"),
    },
  };
}

interface AdviceRule {
  id: AnnualAdviceId;
  /** 依据的数字，缺一项就不出这条 */
  evidence: readonly [AnnualMetricId, AnnualValueUnit][];
  when: (value: (metric: AnnualMetricId) => number) => boolean;
}

const MIN_TOKENS = 200_000_000;
const MIN_COMMANDS = 2_000;

/** 按顺序取前几条；次数太少时不下判断 */
const DO_RULES: readonly AdviceRule[] = [
  {
    id: "minimalTestCommand",
    evidence: [["buildTestPassRate", "ratio"]],
    when: (v) => v("buildTests") >= 200 && v("buildTestPassRate") < 0.8,
  },
  {
    id: "lightModelForSmallTasks",
    evidence: [["lightModelShare", "ratio"]],
    when: (v) => v("totalTokens") >= MIN_TOKENS && v("lightModelShare") < 0.1,
  },
  {
    id: "nightIdeasToTodo",
    evidence: [["nightShare", "ratio"]],
    when: (v) => v("nightShare") >= 0.12,
  },
  {
    id: "reuseSession",
    evidence: [["cacheHitRate", "ratio"]],
    when: (v) => v("totalTokens") >= MIN_TOKENS && v("cacheHitRate") < 0.7,
  },
  {
    id: "commitSmallSteps",
    evidence: [
      ["commits", "count"],
      ["commands", "count"],
    ],
    when: (v) =>
      v("commands") >= MIN_COMMANDS && v("commits") / v("commands") < 0.01,
  },
  {
    id: "splitToSubagents",
    evidence: [["subagents", "count"]],
    when: (v) => v("commands") >= MIN_COMMANDS && v("subagents") < 100,
  },
];

const DONT_RULES: readonly AdviceRule[] = [
  {
    id: "retryWithoutReading",
    evidence: [
      ["commandFailures", "count"],
      ["commandSuccessRate", "ratio"],
    ],
    when: (v) => v("commands") >= MIN_COMMANDS && v("commandSuccessRate") < 0.9,
  },
  {
    id: "hoardSkills",
    evidence: [
      ["rarelyUsedSkills", "count"],
      ["skills", "count"],
    ],
    when: (v) =>
      v("skills") >= 10 && v("rarelyUsedSkills") / v("skills") >= 0.3,
  },
  {
    id: "keepFlakyMcp",
    evidence: [["mcpSuccessRate", "ratio"]],
    when: (v) => v("mcpCalls") >= 400 && v("mcpSuccessRate") < 0.92,
  },
  {
    id: "cramIntoOneDay",
    evidence: [["peakToAverage", "times"]],
    when: (v) => v("activeDays") >= 10 && v("peakToAverage") >= 5,
  },
  {
    id: "fillWeekends",
    evidence: [["weekendShare", "ratio"]],
    when: (v) => v("activeDays") >= 10 && v("weekendShare") >= 0.3,
  },
  {
    id: "oneModelForAll",
    evidence: [["topModelShare", "ratio"]],
    when: (v) => v("totalTokens") >= MIN_TOKENS && v("topModelShare") >= 0.9,
  },
];

function pickAdvice(
  rules: readonly AdviceRule[],
  facts: AnnualFacts,
  limit: number,
): AnnualAdvice[] {
  return rules
    .filter(
      (rule) =>
        rule.evidence.every(([metric]) => facts[metric] != null) &&
        rule.when((metric) => facts[metric] ?? 0),
    )
    .slice(0, limit)
    .map((rule) => ({
      id: rule.id,
      text: { key: `${PERSONA_KEY}.advice.${rule.id}`, params: {} },
      evidence: rule.evidence.map(([metric, unit]) => ({
        metric,
        unit,
        value: facts[metric] ?? 0,
      })),
    }));
}

export function buildAnnualPersona(
  facts: AnnualFacts,
  badges: AnnualBadge[],
): AnnualPersona {
  const picked = [
    ...pickClause(HABIT_RULES, facts, badges),
    ...pickClause(RHYTHM_RULES, facts, badges),
    ...pickClause(SCALE_RULES, facts, badges),
    ...pickClause(CRAFT_RULES, facts, badges),
  ];
  if (picked.length === 0) {
    picked.push({
      id: "daysLogged",
      value: {
        metric: "activeDays",
        unit: "days",
        value: facts.activeDays ?? 0,
      },
    });
  }

  const cost: AnnualMetricValue = {
    metric: "cost",
    unit: "usd",
    value: facts.cost ?? 0,
  };
  return {
    clauses: picked.map((clause) => buildClause(clause, cost)),
    evidence: [
      ...picked.map((clause) => clause.value),
      ...(cost.value > 0 ? [cost] : []),
    ],
    dos: pickAdvice(DO_RULES, facts, MAX_DOS),
    donts: pickAdvice(DONT_RULES, facts, MAX_DONTS),
  };
}
