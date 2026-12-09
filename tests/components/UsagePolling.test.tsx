import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import {
  afterEach,
  beforeEach,
  describe,
  expect,
  it,
  vi,
  type MockInstance,
} from "vitest";
import { ProviderQuotaFooter } from "@/components/quota/ProviderQuotaFooter";
import { ProviderCard } from "@/components/providers/ProviderCard";
import type { AppId } from "@/lib/api";
import { subscriptionApi } from "@/lib/api/subscription";
import type { Provider, UsageResult } from "@/types";
import { createTestQueryClient } from "../utils/testQueryClient";
import {
  quotaSource,
  resolvedQuotaSource,
  seedResolvedCard,
} from "../utils/quotaSource";
import { cardViewFromRaw } from "../utils/quotaBackend";
import { justQueried } from "../utils/quotaView";

/**
 * `query` 站在后端取数处的位置：按卡上存的用量配置查到的脚本结果（null：后端没查、也没有
 * 快照）。界面调的是 `get_quota_view`，拿到后端替这份结果算出的展示模型。
 */
type UsageFetch = (
  providerId: string,
  appId: string,
  trigger: "auto" | "manual",
) => Promise<UsageResult | null>;
/** 后端随模型下发的这个来源的间隔（分钟）：这张卡自己存的；没存 / 存的 0 是来源的默认 */
let sourceMinutes = 5;

function backendUsage(): MockInstance<UsageFetch> {
  const query = vi.fn<UsageFetch>();
  const fromRaw = cardViewFromRaw((...args) => query(...args));
  vi.spyOn(subscriptionApi, "getQuotaView").mockImplementation(
    async (...args) => {
      const reply = await fromRaw(...args);
      return (
        reply && { ...reply, view: justQueried(reply.view, sourceMinutes) }
      );
    },
  );
  return query;
}

vi.mock("@/components/ProviderIcon", () => ({ ProviderIcon: () => null }));
vi.mock("@/components/quota/useQuotaDisplay", () => ({
  useQuotaDisplay: () => "left",
  useQuotaViewContext: (surface: string, extra: object = {}) => ({
    t: (key: string) => key,
    locale: "zh",
    display: "left",
    surface,
    ...extra,
  }),
}));
vi.mock("@/lib/query/failover", () => ({
  useProviderHealth: () => ({ data: undefined }),
}));

const advance = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));

describe.each(["footer", "collapsed card"] as const)(
  "%s usage polling",
  (view) => {
    let client: QueryClient;
    let query: MockInstance<UsageFetch>;

    beforeEach(() => {
      vi.useFakeTimers();
      client = createTestQueryClient();
      query = backendUsage().mockResolvedValue({
        success: true,
        data: [
          { planName: "Plan A", remaining: 10, unit: "USD" },
          { planName: "Plan B", remaining: 20, unit: "USD" },
        ],
      });
    });

    afterEach(() => {
      cleanup();
      client.clear();
      vi.restoreAllMocks();
      vi.useRealTimers();
    });

    async function renderUsage({
      appId = "claude",
      isCurrent = false,
      interval = 1,
      enabled = true,
    }: {
      appId?: AppId;
      isCurrent?: boolean;
      interval?: number | null;
      enabled?: boolean;
    } = {}) {
      const provider: Provider = {
        id: "usage-provider",
        name: "Usage provider",
        category: "custom",
        settingsConfig: {
          env: { ANTHROPIC_BASE_URL: "https://example.com" },
        },
        meta: {
          usage_script: {
            enabled,
            language: "javascript",
            code: "",
            autoQueryInterval: interval ?? undefined,
          },
        },
      };

      sourceMinutes = interval || 5;
      // 后端对这张第三方卡解析出的来源（取自夹具）：开着用量脚本就按脚本查，间隔是卡上
      // 存的；关着就不查
      seedResolvedCard(client, appId, provider);
      const source = resolvedQuotaSource(appId, provider);
      render(
        <QueryClientProvider client={client}>
          {view === "footer" ? (
            source && (
              <ProviderQuotaFooter
                appId={appId}
                provider={provider}
                source={source}
              />
            )
          ) : (
            <ProviderCard
              provider={provider}
              appId={appId}
              isCurrent={isCurrent}
              presentation={{ chips: [], buttons: [] }}
              onEdit={vi.fn()}
              onDelete={vi.fn()}
              onConfigureUsage={vi.fn()}
              onOpenWebsite={vi.fn()}
            />
          )}
        </QueryClientProvider>,
      );
      await advance(1);
      if (view === "collapsed card" && enabled) {
        // With the footer unmounted, the card must keep its own query polling.
        fireEvent.click(screen.getByRole("button", { name: "收起" }));
      }
    }

    it.each([
      { appId: "claude" as const, isCurrent: false },
      { appId: "claude" as const, isCurrent: true },
      { appId: "opencode" as const, isCurrent: false },
    ])("refreshes every minute for %j", async (options) => {
      await renderUsage(options);
      expect(query).toHaveBeenCalledTimes(1);
      // 挂载和定时轮询都是界面自己发起的：带 auto，拦不拦由后端决定
      expect(query).toHaveBeenCalledWith(
        "usage-provider",
        options.appId,
        "auto",
      );

      // 到了后端记的「上一次尝试 + 间隔」再多等一秒才问（卡着点问会被后端当成还新）
      await advance(59_000);
      expect(query).toHaveBeenCalledTimes(1);
      await advance(2_000);
      expect(query).toHaveBeenCalledTimes(2);
      await advance(61_000);
      expect(query).toHaveBeenCalledTimes(3);
      expect(query.mock.calls.map((call) => call[2])).toEqual([
        "auto",
        "auto",
        "auto",
      ]);
    });

    it.each([0, null])(
      "does not poll with a zero or unset interval (%s)",
      async (interval) => {
        await renderUsage({ interval });
        expect(query).toHaveBeenCalledTimes(1);
        await advance(180_000);
        expect(query).toHaveBeenCalledTimes(1);
      },
    );

    it("does not query when usage is disabled", async () => {
      await renderUsage({ enabled: false });
      await advance(180_000);
      expect(query).not.toHaveBeenCalled();
    });
  },
);

// 只手动查询额度：卡上存的是官方模板时，后端不替自动触发的请求取数，没有快照就返回 null。
// 界面照常轮询（第三方脚本不受这个开关约束，拦不拦由后端判断），拿到 null 画「未查询」，
// 不画成查询失败；用户点刷新带 manual。
describe("script usage the backend held back (manual-only)", () => {
  let client: QueryClient;
  let query: MockInstance<UsageFetch>;

  beforeEach(() => {
    vi.useFakeTimers();
    client = createTestQueryClient();
    query = backendUsage().mockResolvedValue(null);
  });

  afterEach(() => {
    cleanup();
    client.clear();
    vi.restoreAllMocks();
    vi.useRealTimers();
  });

  const provider: Provider = {
    id: "official-template",
    name: "Relay with the official template",
    category: "custom",
    settingsConfig: { env: { ANTHROPIC_BASE_URL: "https://example.com" } },
    meta: {
      usage_script: {
        enabled: true,
        language: "javascript",
        code: "",
        templateType: "official_subscription",
        autoQueryInterval: 1,
      },
    },
  };

  const renderFooter = async () => {
    sourceMinutes = 1;
    render(
      <QueryClientProvider client={client}>
        <ProviderQuotaFooter
          appId="claude"
          provider={provider}
          source={quotaSource(
            { kind: "script", multiPlan: false, tiered: false },
            1,
            { kind: "provider", app: "claude", providerId: provider.id },
          )}
        />
      </QueryClientProvider>,
    );
    await advance(1);
  };

  it("shows the not-queried line instead of a failure, and keeps polling as auto", async () => {
    await renderFooter();

    expect(screen.getByText("quota.manualIdle")).toBeInTheDocument();
    expect(screen.queryByText("quota.failed")).not.toBeInTheDocument();
    expect(screen.queryByText("usage.queryFailed")).not.toBeInTheDocument();

    await advance(60_000);
    expect(query.mock.calls.map((call) => call[2])).toEqual(["auto", "auto"]);
    expect(screen.getByText("quota.manualIdle")).toBeInTheDocument();
  });

  it("queries as manual when the user clicks refresh, then shows the result", async () => {
    await renderFooter();
    query.mockResolvedValue({
      success: true,
      data: [{ planName: "five_hour", remaining: 40, total: 100, unit: "%" }],
    });

    fireEvent.click(screen.getByRole("button"));
    await advance(1);

    expect(query).toHaveBeenLastCalledWith(
      "official-template",
      "claude",
      "manual",
    );
    expect(screen.queryByText("quota.manualIdle")).not.toBeInTheDocument();

    // 之后的定时轮询仍是 auto
    await advance(61_000);
    expect(query).toHaveBeenLastCalledWith(
      "official-template",
      "claude",
      "auto",
    );
  });

  it("still shows a failed manual refresh as a failure", async () => {
    await renderFooter();
    query.mockRejectedValue("Network error: timed out");

    fireEvent.click(screen.getByRole("button"));
    // 一次重试（1.5 秒后）也失败
    await advance(2_000);

    expect(screen.queryByText("quota.manualIdle")).not.toBeInTheDocument();
    expect(screen.getByText(/Network error: timed out/)).toBeInTheDocument();
  });
});
