import type { QuotaFailureKind } from "@/types/subscription";
import { http, HttpResponse } from "msw";
import type {
  QuotaLineSubject,
  QuotaPresentation,
  QuotaSourceKey,
  QuotaSourceView,
  QuotaViewLine,
} from "@/lib/api/subscription";
import backend from "../config/backendConstants.json";

/**
 * 额度展示模型的测试夹具。「原始结果 → 模型」是后端算的：
 *
 * - {@link quotaViewScenario} 直接取后端生成的整份模型（`backendConstants.json` 的
 *   `quotaViewScenarios`），渲染测试优先用它；
 * - {@link tierViewLine} / {@link quotaPresentation} 拼一份小模型：档位在模型里是什么
 *   （分组、卡片分组、窗口次序）取自后端生成的 `quotaTiers`，这里只填数值。它填的那几项
 *   （剩余取整、快用完、已用完）由 `tests/utils/quotaView.test.ts` 对着后端的样本核对。
 *
 * 不要在测试里再写一遍分组、合并、失败归类这些规则——要新的形状就加进
 * `frontend_parity_tests.rs` 的 `view_scenarios()`。
 */

type Scenarios = typeof backend.quotaViewScenarios;
export type QuotaViewScenarioName = keyof Scenarios;

/** 后端替一份有代表性的原始结果算出的展示模型（每次给一份新的拷贝）。 */
export function quotaViewScenario(
  name: QuotaViewScenarioName,
): QuotaPresentation {
  return structuredClone(
    backend.quotaViewScenarios[name].view,
  ) as QuotaPresentation;
}

const TIERS = backend.quotaTiers as Record<string, QuotaLineSubject>;

/** 一档额度的模型行。`usedPercent` 是已用百分比；其余按 `overrides` 改。 */
export function tierViewLine(
  tier: string,
  usedPercent: number,
  overrides: Partial<QuotaViewLine> = {},
): QuotaViewLine {
  const subject = TIERS[tier];
  if (!subject) {
    throw new Error(
      `"${tier}" is not a tier the backend knows (see quotaTiers in backendConstants.json)`,
    );
  }
  const leftPercent = Math.max(0, Math.round(100 - usedPercent));
  return {
    subject: structuredClone(subject),
    value: {
      kind: "percent",
      usedPercent,
      leftPercent,
      used: null,
      remaining: null,
      total: null,
      unit: null,
    },
    resetsAt: null,
    almostOut: leftPercent > 0 && leftPercent < 20,
    usedUp: leftPercent <= 0,
    groupWorst: true,
    position: 0,
    cardShown: true,
    compactOnly: false,
    approxUsd: null,
    ...overrides,
  };
}

/**
 * 一份查到了的订阅额度模型：`lines` 按给的顺序编上 `position`（已经给了的不动）。
 * 没给行时是「查成功但没有可画的」。
 */
/**
 * 后端刚查完、经额度命令 / 事件给界面的模型：带着这个来源的间隔（`refreshMinutes`），上一次
 * 尝试就是现在。界面按这两项排下一次什么时候问——样本模型本身不带间隔（只读仓库算出来的
 * 模型没有）。
 */
export function justQueried<T extends QuotaPresentation | null>(
  view: T,
  refreshMinutes = 5,
): T {
  return view && { ...view, refreshMinutes, lastAttemptAt: Date.now() };
}

export function quotaPresentation(
  lines: QuotaViewLine[] = [],
  overrides: Partial<QuotaPresentation> = {},
): QuotaPresentation {
  return {
    status: lines.length > 0 ? "lines" : "hidden",
    shape: "subscription",
    lines: lines.map((line, index) => ({
      ...line,
      position: line.position || index,
    })),
    failure: null,
    planName: null,
    resetCredits: null,
    queriedAt: 1_000,
    lastSuccessAt: 1_000,
    lastAttemptAt: 1_000,
    stale: false,
    shownUntil: null,
    empty: lines.length === 0,
    resetCreditExpiries: null,
    unavailable: null,
    currentLogin: null,
    plans: [],
    resetDate: null,
    // 没查成、或拼的不是订阅额度时由 overrides 改
    reportedTiers: lines.flatMap((line) =>
      line.subject.kind === "tier" && line.value.kind === "percent"
        ? [{ tier: line.subject.tier, usedPercent: line.value.usedPercent }]
        : [],
    ),
    ...overrides,
  };
}

/** 一份没查到的模型：没登录 / 读不到凭据不显示，其余按失败。 */
export function failedQuotaPresentation(
  kind: QuotaFailureKind,
  message: string | null = null,
  overrides: Partial<QuotaPresentation> = {},
): QuotaPresentation {
  return quotaPresentation([], {
    status: kind === "noCredentials" ? "hidden" : "failed",
    failure: { kind, message },
    queriedAt: null,
    lastSuccessAt: null,
    empty: false,
    ...overrides,
  });
}

/** `get_source_quota_view` 的一次调用（命令的参数） */
export interface SourceViewCall {
  key: Exclude<QuotaSourceKey, { kind: "provider" }>;
  trigger: "auto" | "manual";
  readOnly: boolean;
  lang?: string;
}

/**
 * `get_source_quota_view` 的 msw 处理：记下每次调用的参数，按 `reply` 给这个来源的展示模型
 * （null：仓库里还没有它的快照；抛错就是命令的 Err，也就是瞬时的传输层失败）。
 * `plan` 是 Claude 账号顺带读到的套餐。
 */
export function sourceViewHandler(
  reply: (
    call: SourceViewCall,
  ) => QuotaPresentation | null | Promise<QuotaPresentation | null>,
  plan: (call: SourceViewCall) => QuotaSourceView["plan"] = () => null,
) {
  const calls: SourceViewCall[] = [];
  const handler = http.post(
    "http://tauri.local/get_source_quota_view",
    async ({ request }) => {
      const call = (await request.json()) as SourceViewCall;
      calls.push(call);
      try {
        return HttpResponse.json({ view: await reply(call), plan: plan(call) });
      } catch (error) {
        return HttpResponse.json(
          error instanceof Error ? error.message : String(error),
          { status: 500 },
        );
      }
    },
  );
  return { handler, calls };
}
