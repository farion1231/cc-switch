import type { ReactNode } from "react";
import { describe, expect, it, vi } from "vitest";
import { act, renderHook, waitFor } from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { http, HttpResponse } from "msw";
import {
  quotaViewQueryKey,
  sourceQuotaViewQuery,
  invalidateQuotaViews,
  nextRefreshAt,
  quotaSchedule,
  useSourceQuotaView,
} from "@/lib/query/quotaView";
import { fetchQuotaManually } from "@/lib/query/quotaPolicy";
import { server } from "../msw/server";
import { createTestQueryClient } from "../utils/testQueryClient";
import {
  failedQuotaPresentation,
  justQueried as justQueriedView,
  quotaViewScenario,
} from "../utils/quotaView";
import type {
  QuotaAccountService,
  QuotaPresentation,
} from "@/lib/api/subscription";
import backend from "../config/backendConstants.json";

const TAURI = "http://tauri.local";
const KEY = { kind: "clientLogin", app: "claude" } as const;

/** 记下每次 `get_source_quota_view` 的参数，按 `reply` 给结果（抛错就是命令的 Err）。 */
function serveView(reply: (body: Record<string, unknown>) => unknown) {
  const calls: Record<string, unknown>[] = [];
  server.use(
    http.post(`${TAURI}/get_settings`, () =>
      HttpResponse.json({ officialQuotaManualOnly: false }),
    ),
    http.post(`${TAURI}/get_source_quota_view`, async ({ request }) => {
      const body = (await request.json()) as Record<string, unknown>;
      calls.push(body);
      try {
        return HttpResponse.json(reply(body) as never);
      } catch (error) {
        return HttpResponse.json(String(error), { status: 500 });
      }
    }),
  );
  return calls;
}

/** 后端刚查完给出的模型：带着这个来源的间隔（5 分钟），上一次尝试就是现在 */
const justQueried = (view: QuotaPresentation, refreshMinutes = 5) => ({
  ...view,
  refreshMinutes,
  lastAttemptAt: Date.now(),
});

function mount() {
  const client = createTestQueryClient();
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={client}>{children}</QueryClientProvider>
  );
  return {
    client,
    ...renderHook(() => useSourceQuotaView(KEY), { wrapper }),
  };
}

describe("the quota view query", () => {
  it("keeps the cache key each source had before the views moved to the backend", () => {
    expect(quotaViewQueryKey(KEY)).toEqual(["subscription", "quota", "claude"]);
    // 授权中心的账号：按账号 id 一条，绑了这个号的卡片和账号行共用
    const account = (service: QuotaAccountService, accountId = "acc") =>
      quotaViewQueryKey({ kind: "account", service, accountId });
    expect(
      Object.fromEntries(
        (backend.quotaEnums.accountServices as QuotaAccountService[]).map(
          (service) => [service, account(service)],
        ),
      ),
    ).toEqual({
      codex: ["codex_oauth", "quota", "acc"],
      claude: ["claude_official", "quota", "acc"],
      xai: ["xai_oauth", "quota", "acc"],
      agy: ["agy_oauth", "quota", "acc"],
      copilot: ["copilot", "quota", "acc"],
      kimi: ["kimi_oauth", "quota", "acc"],
      // 套餐名分语言：不知道界面语言（后端的事件）时没有键
      codebuddy: null,
      workbuddy: ["workbuddy-account-quota", "acc"],
    });
    expect(
      quotaViewQueryKey(
        { kind: "account", service: "codebuddy", accountId: "acc" },
        { lang: "zh" },
      ),
    ).toEqual(["codebuddy_oauth", "quota", "acc", "zh"]);
    // 定不出账号：没有键，也就不查
    expect(account("codex", "")).toBeNull();
    // 按供应商存的键（第三方余额 / 套餐 / 自定义脚本）：那张卡的额度缓存
    expect(
      quotaViewQueryKey({ kind: "provider", app: "claude", providerId: "p" }),
    ).toEqual(["usage", "p", "claude"]);
  });

  it("asks the backend for the source's view on mount (auto) and on refetch (manual)", async () => {
    const view = quotaViewScenario("claudeTiers");
    const calls = serveView(() => ({ view, plan: null }));
    const { result } = mount();
    await waitFor(() => expect(result.current.data).toEqual(view));
    expect(calls).toEqual([{ key: KEY, trigger: "auto", readOnly: false }]);

    await act(async () => {
      await result.current.refetch();
    });
    expect(calls[1]).toEqual({ key: KEY, trigger: "manual", readOnly: false });
  });

  // 瞬时失败（命令以 Err 告终）：后端仓库里记了这次失败、留着上一次的结果。再试一次
  // 仍不行就只读仓库里那份——上一次的结果还展不展示由后端算在模型里，界面不自己记
  it("retries a rejected refresh once, then reads what the backend kept", async () => {
    const kept = {
      ...quotaViewScenario("claudeTiers"),
      stale: true,
      failure: { kind: "transient", message: "offline" },
    };
    const calls = serveView((body) => {
      if (body.readOnly) return { view: kept, plan: null };
      throw new Error("offline");
    });
    const { result } = mount();
    await waitFor(() => expect(result.current.data).toEqual(kept), {
      timeout: 4000,
    });
    expect(calls.map((call) => call.readOnly)).toEqual([false, false, true]);
    expect(result.current.isError).toBe(false);
  });

  it("rejects only when the backend has nothing to show for the source", async () => {
    serveView((body) => {
      if (body.readOnly) return { view: null, plan: null };
      throw new Error("offline");
    });
    const { result } = mount();
    await waitFor(() => expect(result.current.isError).toBe(true), {
      timeout: 4000,
    });
    expect(result.current.data).toBeUndefined();
  });

  // 留着的是上一次成功的结果、已经过了展示窗口：后端的模型按失败，带着那次瞬时失败的
  // 报错原文（界面写「额度查询失败」加这句）
  it("draws what the backend kept once the last good result is past its window", async () => {
    const expired = failedQuotaPresentation("transient", "offline", {
      lastSuccessAt: 1_000,
    });
    serveView((body) => {
      if (body.readOnly) return { view: expired, plan: null };
      throw new Error("offline");
    });
    const { result } = mount();
    await waitFor(() => expect(result.current.data).toEqual(expired), {
      timeout: 4000,
    });
    expect(result.current.isError).toBe(false);
  });

  // 瞬时失败留下的模型（失败占位、还在保留窗口里的上一次结果）不是一份查到的数据：不按
  // 「刚查过」算新，重新挂载（切页回来、网络恢复后）立刻再问一次后端。查到了的、确定性
  // 失败的照常算新
  it("does not treat what a transient failure left behind as fresh", async () => {
    const transient = failedQuotaPresentation("transient", "offline");
    const keptLines = {
      ...quotaViewScenario("claudeTiers"),
      stale: true,
      failure: { kind: "transient" as const, message: "offline" },
    };
    const { staleTime } = quotaSchedule();
    /** 一条刚写进缓存的查询里，这份模型多久之后算旧 */
    const staleIn = (view: QuotaPresentation | null | undefined) =>
      staleTime({
        state: { data: view, dataUpdatedAt: Date.now() },
      } as Parameters<typeof staleTime>[0]);
    expect(staleIn(justQueried(transient))).toBe(0);
    expect(staleIn(justQueried(keptLines))).toBe(0);
    expect(
      staleIn(justQueried(quotaViewScenario("claudeTiers"))),
    ).toBeGreaterThan(4 * 60_000);
    expect(
      staleIn(justQueried(failedQuotaPresentation("loginExpired"))),
    ).toBeGreaterThan(4 * 60_000);
    expect(staleIn(null)).toBe(0);
    expect(staleIn(undefined)).toBe(0);

    let online = false;
    const good = justQueried(quotaViewScenario("claudeTiers"));
    const calls = serveView((body) => {
      if (online) return { view: good, plan: null };
      if (body.readOnly) return { view: transient, plan: null };
      throw new Error("offline");
    });
    const first = mount();
    await waitFor(() => expect(first.result.current.data).toEqual(transient), {
      timeout: 4000,
    });
    first.unmount();

    // 网络恢复，切页回来：同一条缓存，立刻重查
    online = true;
    const before = calls.length;
    const wrapper = ({ children }: { children: ReactNode }) => (
      <QueryClientProvider client={first.client}>
        {children}
      </QueryClientProvider>
    );
    const second = renderHook(() => useSourceQuotaView(KEY), { wrapper });
    await waitFor(() => expect(second.result.current.data).toEqual(good));
    expect(calls.length).toBe(before + 1);
    expect(calls.at(-1)).toMatchObject({ trigger: "auto", readOnly: false });
    second.unmount();

    // 查到了的那份算新：再挂载不重查
    const third = renderHook(() => useSourceQuotaView(KEY), { wrapper });
    await new Promise((resolve) => setTimeout(resolve, 30));
    expect(third.result.current.data).toEqual(good);
    expect(calls.length).toBe(before + 1);
  });

  // 留着的那份带着自己的原因（登录过期）：原样给，不拿这次的报错盖掉
  it("keeps a kept deterministic failure as it is", async () => {
    const expired = failedQuotaPresentation("loginExpired", null);
    serveView((body) => {
      if (body.readOnly) return { view: expired, plan: null };
      throw new Error("offline");
    });
    const { result } = mount();
    await waitFor(() => expect(result.current.data).toEqual(expired), {
      timeout: 4000,
    });
  });

  it("lets the error through when the caller says the kept view must not cover it", async () => {
    const stale = failedQuotaPresentation("noCredentials");
    const calls = serveView((body) => {
      if (body.readOnly) return { view: stale, plan: null };
      throw new Error("timed out");
    });
    const client = createTestQueryClient();
    const { result } = renderHook(
      () =>
        useSourceQuotaView(KEY, {
          retries: 0,
          surfacesErrorOver: (kept) => kept.failure?.kind === "noCredentials",
        }),
      {
        wrapper: ({ children }: { children: ReactNode }) => (
          <QueryClientProvider client={client}>{children}</QueryClientProvider>
        ),
      },
    );
    await waitFor(() => expect(result.current.isError).toBe(true));
    expect(result.current.error?.message).toContain("timed out");
    // 不重试：刷新一次、只读一次
    expect(calls.map((call) => call.readOnly)).toEqual([false, true]);
  });

  // 用量配置弹窗的「测试」报的是这一次查询：报错原样抛出，不重试、不读留着的那份
  it("a strict one-off fetch throws the refresh error as is", async () => {
    const calls = serveView(() => {
      throw new Error("offline");
    });
    const spec = sourceQuotaViewQuery(KEY, { strict: true })!;
    await expect(
      fetchQuotaManually(createTestQueryClient(), spec),
    ).rejects.toThrow("offline");
    expect(calls).toEqual([{ key: KEY, trigger: "manual", readOnly: false }]);
  });

  it("does not query a source it has no key for", async () => {
    const calls = serveView(() => ({ view: null, plan: null }));
    const client = createTestQueryClient();
    const { result } = renderHook(() => useSourceQuotaView(null), {
      wrapper: ({ children }: { children: ReactNode }) => (
        <QueryClientProvider client={client}>{children}</QueryClientProvider>
      ),
    });
    await new Promise((resolve) => setTimeout(resolve, 30));
    expect(calls).toEqual([]);
    expect(result.current.data).toBeUndefined();
  });

  // 开了「只手动查询额度」：后端不替自动触发的请求取数，仓库里还没有快照时给 null；
  // 用户点的那一次（弹窗「测试」）带着 manual，结果写进卡片读的同一条缓存
  it("a manual one-off fetch fills the same cache entry the card reads", async () => {
    const expired = failedQuotaPresentation("loginExpired", "expired");
    const calls = serveView(() => ({ view: expired, plan: null }));
    const client = createTestQueryClient();
    const spec = sourceQuotaViewQuery(KEY)!;
    await expect(fetchQuotaManually(client, spec)).resolves.toEqual(expired);
    expect(calls).toEqual([{ key: KEY, trigger: "manual", readOnly: false }]);
    expect(client.getQueryData(["subscription", "quota", "claude"])).toEqual(
      expired,
    );
  });

  // 间隔只来自后端随模型下发的那个数：什么时候算旧、多久来问一次都按它排
  it("schedules the next ask from the interval the backend sent with the view", () => {
    const now = Date.parse("2030-01-01T00:00:00Z");
    vi.useFakeTimers();
    vi.setSystemTime(now);
    try {
      const view = (lastAttemptAt: number, refreshMinutes?: number) => ({
        ...quotaViewScenario("claudeTiers"),
        lastAttemptAt,
        refreshMinutes,
      });
      const query = (data: QuotaPresentation | null | undefined, at = now) =>
        ({ state: { data, dataUpdatedAt: at } }) as never;
      expect(nextRefreshAt(view(now, 12))).toBe(now + 12 * 60_000);
      expect(nextRefreshAt(view(now))).toBeNull();
      expect(nextRefreshAt(null)).toBeNull();

      // 算旧：到了上一次尝试加间隔的时刻——按后端记的时间，不按这份模型什么时候写进缓存
      const { staleTime } = quotaSchedule();
      expect(staleTime(query(view(now, 12)))).toBe(12 * 60_000);
      // 别处 10 分钟前查的、刚经事件写进缓存：还有 2 分钟
      expect(staleTime(query(view(now - 10 * 60_000, 12)))).toBe(2 * 60_000);
      expect(staleTime(query(view(now - 20 * 60_000, 12)))).toBe(0);
      // 没带间隔的模型（不是额度命令 / 事件给的）：算旧
      expect(staleTime(query(view(now)))).toBe(0);

      // 不定时来问的展示面（授权中心的账号行）没有定时器
      expect(quotaSchedule().refetchInterval).toBe(false);
      expect(quotaSchedule({ poll: false, fallbackMinutes: 5 })).toMatchObject({
        refetchInterval: false,
        refetchIntervalInBackground: false,
        refetchOnWindowFocus: false,
      });

      // 定时来问的：等到该问的时刻（多等一下，后端按同一个时刻判新不新）
      const polling = quotaSchedule({ poll: true, fallbackMinutes: 5 });
      const wait = polling.refetchInterval as (q: never) => number | false;
      expect(wait(query(view(now, 12)))).toBe(12 * 60_000 + 1000);
      expect(wait(query(view(now - 10 * 60_000, 12)))).toBe(2 * 60_000 + 1000);
      // 已经过了该问的时刻（后端这次没取数）：等一整个间隔，不连着问
      expect(wait(query(view(now - 20 * 60_000, 12)))).toBe(12 * 60_000);
      // 还没有模型：按后端随来源下发的这张卡的间隔
      expect(wait(query(undefined))).toBe(5 * 60_000);
      expect(wait(query(null))).toBe(5 * 60_000);
      expect(
        (quotaSchedule({ poll: true }).refetchInterval as typeof wait)(
          query(undefined),
        ),
      ).toBe(false);
      expect(polling).toMatchObject({
        refetchIntervalInBackground: true,
        refetchOnWindowFocus: true,
      });
      expect(
        quotaSchedule({ poll: true, fallbackMinutes: 5, intervalOnly: true }),
      ).toMatchObject({
        refetchIntervalInBackground: false,
        refetchOnWindowFocus: false,
      });
      // 点名算旧的（Antigravity 之前作为非当前号拿到的「没有凭据」）
      const marked = quotaSchedule({ alwaysStale: () => true });
      expect(marked.staleTime(query(view(now, 12)))).toBe(0);
    } finally {
      vi.useRealTimers();
    }
  });

  // 间隔是外面来的数：后端已经收在一天以内，前端再防一手——不是正的有限数当没有，再大
  // 也不超过定时器等得了的上限（溢出会变成连着重取）
  it("never schedules past what a timer can wait, whatever interval arrives", () => {
    const now = Date.parse("2030-01-01T00:00:00Z");
    const MAX_TIMER_MS = 2 ** 31 - 1;
    vi.useFakeTimers();
    vi.setSystemTime(now);
    try {
      const view = (refreshMinutes: number) => ({
        ...quotaViewScenario("claudeTiers"),
        lastAttemptAt: now,
        refreshMinutes,
      });
      const query = (data: QuotaPresentation | undefined) =>
        ({ state: { data, dataUpdatedAt: now } }) as never;
      for (const bad of [Number.NaN, Number.POSITIVE_INFINITY, -5, 0]) {
        expect(nextRefreshAt(view(bad)), String(bad)).toBeNull();
      }
      const wait = (minutes: number, fallbackMinutes = 0) =>
        (
          quotaSchedule({ poll: true, fallbackMinutes }).refetchInterval as (
            q: never,
          ) => number | false
        )(query(view(minutes)));
      // 超过定时器上限的间隔（35792 分钟起就溢出）
      for (const huge of [35_792, 1e9, Number.MAX_SAFE_INTEGER]) {
        expect(nextRefreshAt(view(huge))).toBe(now + MAX_TIMER_MS);
        expect(wait(huge)).toBe(MAX_TIMER_MS);
        expect(quotaSchedule().staleTime(query(view(huge)))).toBe(MAX_TIMER_MS);
      }
      // 模型里的间隔不能用：照后端随来源下发的这张卡的间隔；它也不能用就不定时
      expect(wait(Number.NaN, 5)).toBe(5 * 60_000);
      expect(wait(Number.NaN, Number.POSITIVE_INFINITY)).toBe(false);
      expect(wait(Number.NaN, 1e9)).toBe(MAX_TIMER_MS);
    } finally {
      vi.useRealTimers();
    }
  });

  // 间隔改了（全局默认、某张卡的）：缓存着的模型带的还是旧间隔，都重新问一次后端；不是
  // 额度模型的查询不动
  it("re-asks every cached quota view when an interval changes", async () => {
    const client = createTestQueryClient();
    const views: unknown[][] = [
      ["subscription", "quota", "claude"],
      ["codex_oauth", "quota", "acc"],
      ["usage", "card", "claude"],
    ];
    for (const key of views) {
      client.setQueryData(
        key,
        justQueriedView(quotaViewScenario("claudeTiers"), 30),
      );
    }
    const others: unknown[][] = [
      ["settings"],
      ["providers", "claude"],
      ["usage", "summary", "today"],
      ["codex_oauth", "quota", "never-queried"],
    ];
    client.setQueryData(others[0], { officialQuotaManualOnly: false });
    client.setQueryData(others[1], { cards: {} });
    client.setQueryData(others[2], { status: "ok", total: 1 });
    client.setQueryData(others[3], null);
    await invalidateQuotaViews(client);
    for (const key of views) {
      expect(client.getQueryState(key)?.isInvalidated, String(key)).toBe(true);
    }
    for (const key of others) {
      expect(client.getQueryState(key)?.isInvalidated, String(key)).toBe(false);
    }
  });

  // 调小间隔马上生效：重新问回来的模型带着新间隔，下一次什么时候问跟着它重排
  it("reschedules from the new interval once the views are re-asked", async () => {
    let minutes = 30;
    const first = Date.now();
    const calls = serveView(() => ({
      view: {
        ...quotaViewScenario("claudeTiers"),
        lastAttemptAt: first,
        refreshMinutes: minutes,
      },
      plan: null,
    }));
    const { client, result } = mount();
    await waitFor(() => expect(result.current.data?.refreshMinutes).toBe(30));
    expect(nextRefreshAt(result.current.data)).toBe(first + 30 * 60_000);

    minutes = 2;
    await act(async () => {
      await invalidateQuotaViews(client);
    });
    await waitFor(() => expect(result.current.data?.refreshMinutes).toBe(2));
    expect(nextRefreshAt(result.current.data)).toBe(first + 2 * 60_000);
    // 是界面自己问的（auto）：还在间隔内的后端只给仓库里那份，不打上游
    expect(calls.map((call) => call.trigger)).toEqual(["auto", "auto"]);
  });
});
