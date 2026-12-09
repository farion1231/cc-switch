import type { ReactNode } from "react";
import type { TFunction } from "i18next";
import { QueryClientProvider } from "@tanstack/react-query";
import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { createTestQueryClient } from "../utils/testQueryClient";

const getSourceQuotaView = vi.hoisted(() => vi.fn());

vi.mock("@/lib/api/subscription", () => ({
  subscriptionApi: { getSourceQuotaView },
}));

import { copilotPresentationView } from "@/components/quota/presentationViews";
import type {
  QuotaRow,
  QuotaSurface,
  QuotaView,
  QuotaViewContext,
} from "@/components/quota/quotaView";
import type { QuotaPresentation } from "@/lib/api/subscription";
import { quotaViewQueryKey, useSourceQuotaView } from "@/lib/query/quotaView";
import type { QuotaFailureKind } from "@/types/subscription";
import { quotaViewOfRaw } from "../utils/quotaRawCases";
import { quotaViewScenario } from "../utils/quotaView";

// GitHub 回的原始用量怎么读成三项额度（哪项不限量不出行、Free 的 Credits 写「不含」、套餐名
// 怎么认）是后端算的（`view.rs` 的 `copilot_lines` / `copilot_plan_label`，那边有测试）。
// 这里照旧写 GitHub 回了什么，看界面拿着后端给的模型画成什么、查询怎么发。

const detail = (
  entitlement: number,
  remaining: number,
  unlimited = false,
  has_quota = true,
) => ({
  entitlement,
  remaining,
  percent_remaining: entitlement ? (remaining / entitlement) * 100 : 100,
  unlimited,
  has_quota,
});

const t = ((key: string, params?: Record<string, unknown>) =>
  params ? `${key} ${JSON.stringify(params)}` : key) as unknown as TFunction;

const ctx = (surface: QuotaSurface): QuotaViewContext => ({
  t,
  locale: "en-US",
  display: "left",
  surface,
});

/** 后端取数处给的 `CopilotQuota`：查到了带着 GitHub 的原始用量。 */
const fetched = (usage: unknown) => ({ usage, error: null, queriedAt: 1 });
/** 后端替这份用量算出的展示模型 */
const viewOf = (usage: unknown) => quotaViewOfRaw("copilot", fetched(usage));

const rowsOf = (view: QuotaView): QuotaRow[] =>
  view?.kind === "rows" ? view.rows : [];

const ACCOUNT = {
  kind: "account",
  service: "copilot",
  accountId: "acc",
} as const;

function wrapper({ children }: { children: ReactNode }) {
  const client = createTestQueryClient();
  return <QueryClientProvider client={client}>{children}</QueryClientProvider>;
}

describe("Copilot quota rows", () => {
  it("marks Free's Credits as not included and keeps its capped quotas", () => {
    // 真实 Free 号的响应：Credits 总额 0、has_quota=false；补全 2000、聊天 200
    const view = viewOf({
      copilot_plan: "individual",
      access_type_sku: "free_limited_copilot",
      quota_reset_date: "2099-01-01",
      quota_snapshots: {
        premium_interactions: detail(0, 0, false, false),
        completions: detail(2000, 500),
        chat: detail(200, 200),
      },
    });
    expect(view.planName).toBe("Free");

    // 授权中心的账号行照列三项，计划不含的写「不含」
    const rows = rowsOf(copilotPresentationView(ctx("account"), view));
    expect(rows.map((row) => [row.line.key, row.line.caption])).toEqual([
      ["premium", "subscription.copilotNotIncluded"],
      ["completions", undefined],
      ["chat", undefined],
    ]);
    expect(rows[1].line).toMatchObject({
      left: 25,
      detail: 'subscription.copilotCount {"remaining":"500","total":"2,000"}',
    });
    // 卡片上位置紧：计划不含的项不占一行
    expect(
      rowsOf(copilotPresentationView(ctx("card"), view)).map(
        (row) => row.line.key,
      ),
    ).toEqual(["completions", "chat"]);
  });

  it("drops a zero-entitlement quota when the response has no has_quota", () => {
    const view = viewOf({
      copilot_plan: "individual",
      quota_reset_date: "2099-01-01",
      quota_snapshots: {
        premium_interactions: {
          entitlement: 0,
          remaining: 0,
          percent_remaining: 0,
          unlimited: false,
        },
        completions: detail(2000, 2000),
        chat: detail(0, 0, true),
      },
    });
    expect(
      rowsOf(copilotPresentationView(ctx("account"), view)).map(
        (row) => row.line.key,
      ),
    ).toEqual(["completions"]);
  });

  it("only keeps premium requests on paid plans", () => {
    const view = viewOf({
      copilot_plan: "individual_max",
      quota_reset_date: "2099-01-01",
      quota_snapshots: {
        premium_interactions: detail(20000, 20000),
        completions: detail(0, 0, true),
        chat: detail(0, 0, true),
      },
    });
    expect(
      rowsOf(copilotPresentationView(ctx("account"), view)).map(
        (row) => row.line.key,
      ),
    ).toEqual(["premium"]);
  });

  it("puts remaining and total counts in the hover detail", () => {
    const rows = rowsOf(
      copilotPresentationView(
        ctx("account"),
        viewOf({
          copilot_plan: "individual_max",
          quota_reset_date: "2099-01-01",
          quota_snapshots: {
            premium_interactions: detail(20000, 19500),
            completions: detail(2000, 500),
            chat: detail(0, 0, true),
          },
        }),
      ),
    );

    expect(rows.map((row) => row.label)).toEqual([
      "subscription.copilotPremium",
      "subscription.copilotCompletions",
    ]);
    expect(rows[0].line.detail).toBe(
      'subscription.copilotCount {"remaining":"19,500","total":"20,000"}',
    );
    expect(rows[1].line.detail).toBe(
      'subscription.copilotCount {"remaining":"500","total":"2,000"}',
    );
    // 三项共用一个重置日期
    expect(rows.map((row) => row.line.resetsAt)).toEqual([
      "2099-01-01",
      "2099-01-01",
    ]);
  });

  it("writes a not-included tier as a caption with an empty value", () => {
    const [row] = rowsOf(
      copilotPresentationView(ctx("account"), quotaViewScenario("copilotFree")),
    );

    expect(row.label).toBe("subscription.copilotPremium");
    expect(row.line).toMatchObject({
      caption: "subscription.copilotNotIncluded",
      value: "",
      tone: "normal",
    });
  });

  // 卡片 / 展开时套餐名排在次数前面；授权中心把套餐放在账号第二行，悬停说明里不重复
  it("puts the plan name before the counts except on an account row", () => {
    const view = quotaViewScenario("copilotPro");
    const detailOn = (surface: QuotaSurface) =>
      rowsOf(copilotPresentationView(ctx(surface), view))[0].line.detail;
    expect(detailOn("card")).toBe(
      'Pro · subscription.copilotCount {"remaining":"30","total":"300"}',
    );
    expect(detailOn("account")).toBe(
      'subscription.copilotCount {"remaining":"30","total":"300"}',
    );
    expect(copilotPresentationView(ctx("expanded"), view)).toMatchObject({
      title: "Pro",
    });
  });
});

// Copilot 额度和别的官方账号额度一样经 useQuotaQuery 发请求：每次带上是谁发起的，后端的
// 统一刷新入口据此决定要不要真的去查
describe("the Copilot quota query goes through the quota refresh entry", () => {
  const pro = () => quotaViewScenario("copilotPro");
  beforeEach(() => {
    getSourceQuotaView.mockReset();
  });

  it("tells the backend who asked: auto on its own, manual on a refresh click", async () => {
    getSourceQuotaView.mockResolvedValue({ view: pro(), plan: null });

    const bound = renderHook(() => useSourceQuotaView(ACCOUNT), { wrapper });
    await waitFor(() => expect(bound.result.current.data).toEqual(pro()));
    expect(getSourceQuotaView).toHaveBeenLastCalledWith(ACCOUNT, "auto", {
      lang: undefined,
    });
    await act(async () => {
      await bound.result.current.refetch();
    });
    expect(getSourceQuotaView).toHaveBeenLastCalledWith(ACCOUNT, "manual", {
      lang: undefined,
    });
  });

  it("shares one cache entry between a card and the Auth Center row", () => {
    expect(quotaViewQueryKey(ACCOUNT)).toEqual(["copilot", "quota", "acc"]);
    // 定不出账号（卡上没绑、授权中心里也没有 GitHub 账号）：没有查询，也没有缓存
    expect(quotaViewQueryKey({ ...ACCOUNT, accountId: "" })).toBeNull();
  });

  // 定不出账号时不查
  it("does not query without an account", async () => {
    const { result } = renderHook(() => useSourceQuotaView(null), { wrapper });
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(getSourceQuotaView).not.toHaveBeenCalled();
    expect(result.current.data).toBeUndefined();
  });
});

// Copilot 的失败和别的官方账号额度同一套规则：确定性的失败（登录过期、没有账号、配置错误）
// 以带类别的模型返回、立即透出；只有瞬时的失败是命令的 Err，这时界面读后端仓库里留着的
// 那份——上一次的结果在展示窗口内照常画（由后端算在模型里），过了窗口按失败
describe("Copilot quota failures follow the common quota rule", () => {
  const pro = () => quotaViewScenario("copilotPro");
  // 每个用例一份查询缓存，重渲染时不换
  const stableWrapper = () => {
    const client = createTestQueryClient();
    return ({ children }: { children: ReactNode }) => (
      <QueryClientProvider client={client}>{children}</QueryClientProvider>
    );
  };
  /** 命令以 Err 告终（瞬时失败），只读时给后端仓库里留着的那份 */
  const rejectsKeeping = (kept: QuotaPresentation | null) =>
    getSourceQuotaView.mockImplementation(
      async (
        _key: unknown,
        _trigger: unknown,
        options: { readOnly?: boolean },
      ) => {
        if (options.readOnly) return { view: kept, plan: null };
        throw "network down";
      },
    );
  const useQuota = () => useSourceQuotaView(ACCOUNT, { retries: 0 });

  beforeEach(() => {
    getSourceQuotaView.mockReset();
  });

  it("shows an expired login at once instead of the last good numbers", async () => {
    getSourceQuotaView.mockResolvedValue({ view: pro(), plan: null });
    const { result } = renderHook(useQuota, { wrapper: stableWrapper() });
    await waitFor(() => expect(result.current.data?.status).toBe("lines"));

    const expired = quotaViewScenario("copilotLoginExpired");
    getSourceQuotaView.mockResolvedValue({ view: expired, plan: null });
    await act(async () => {
      await result.current.refetch();
    });
    await waitFor(() => expect(result.current.data).toEqual(expired));
    expect(copilotPresentationView(ctx("card"), expired)).toMatchObject({
      kind: "failed",
      reason: "quota.reason.loginExpired",
    });

    // 确定性失败之后一次瞬时失败不把旧数字带回来：后端仓库里留着的还是那次失败
    rejectsKeeping(expired);
    await act(async () => {
      await result.current.refetch();
    });
    expect(result.current.data).toEqual(expired);
  });

  it("keeps the last good quota through a transient failure", async () => {
    getSourceQuotaView.mockResolvedValue({ view: pro(), plan: null });
    const { result } = renderHook(useQuota, { wrapper: stableWrapper() });
    await waitFor(() => expect(result.current.data?.status).toBe("lines"));

    // 后端留着上一次查到的，标着是上一次的结果、展示到什么时候为止
    const kept: QuotaPresentation = {
      ...pro(),
      stale: true,
      failure: { kind: "transient", message: "network down" },
      shownUntil: Date.now() + 60_000,
    };
    rejectsKeeping(kept);
    await act(async () => {
      await result.current.refetch();
    });
    await waitFor(() => expect(result.current.data).toEqual(kept));
    expect(result.current.isError).toBe(false);
    expect(
      rowsOf(copilotPresentationView(ctx("card"), kept)).map(
        (row) => row.line.key,
      ),
    ).toEqual(["premium"]);
  });

  it("drops the last good quota once it is past the keep-last-good window", () => {
    const kept: QuotaPresentation = {
      ...pro(),
      stale: true,
      failure: { kind: "transient", message: "network down" },
      shownUntil: 10_000,
    };
    const at = (now: number) => copilotPresentationView(ctx("card"), kept, now);
    expect(at(9_999)?.kind).toBe("rows");
    expect(at(10_000)).toEqual({
      kind: "failed",
      reason: "network down",
      expandedReason: undefined,
    });
  });

  it("draws the backend's failure placeholder when the very first query is rejected", async () => {
    // 这个号从没查到过：后端仓库里只有这次失败的占位
    const never = quotaViewScenario("copilotTransportError");
    rejectsKeeping(never);
    const { result } = renderHook(useQuota, { wrapper: stableWrapper() });
    await waitFor(() => expect(result.current.data).toEqual(never));
    expect(copilotPresentationView(ctx("card"), never)).toEqual({
      kind: "failed",
      reason: "offline",
      expandedReason: undefined,
    });
    // 没有结果，也就不写「xx 前查询」
    expect(never.queriedAt).toBeNull();
  });

  it("rejects only when the backend has nothing at all for the account", async () => {
    rejectsKeeping(null);
    const { result } = renderHook(useQuota, { wrapper: stableWrapper() });
    await waitFor(() => expect(result.current.isError).toBe(true));
    expect(result.current.data).toBeUndefined();
  });
});

// 没查到时卡片、授权中心账号行写什么：和订阅额度同一套
describe("Copilot quota failures on a card and an account row", () => {
  /** 后端取数处给的失败结果 → 后端替它算出的模型 */
  const failed = (failureKind: QuotaFailureKind, error: string | null = null) =>
    quotaViewOfRaw("copilot", {
      usage: null,
      failureKind,
      error,
      queriedAt: null,
    });

  it.each(["card", "account"] as const)(
    "writes the shared wording on the %s surface",
    (surface) => {
      expect(
        copilotPresentationView(ctx(surface), failed("loginExpired", "401")),
      ).toEqual({
        kind: "failed",
        reason: "quota.reason.loginExpired",
        expandedReason: "subscription.expiredHintAccounts",
      });
      expect(
        copilotPresentationView(
          ctx(surface),
          failed("configError", "HTTP 403"),
        ),
      ).toEqual({
        kind: "failed",
        reason: "HTTP 403",
        expandedReason: undefined,
      });
      expect(
        copilotPresentationView(ctx(surface), failed("transient")),
      ).toEqual({
        kind: "failed",
        reason: "subscription.queryFailed",
        expandedReason: undefined,
      });
      // 没有账号 / 读不到凭据：不显示
      expect(
        copilotPresentationView(ctx(surface), failed("noCredentials", "x")),
      ).toBeNull();
    },
  );

  // 展开的额度条下面不写 Copilot 的失败（卡片右侧已经写了）
  it("draws nothing for a failure when expanded", () => {
    expect(
      copilotPresentationView(ctx("expanded"), failed("loginExpired", "401")),
    ).toBeNull();
  });
});
