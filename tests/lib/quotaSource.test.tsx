import { QueryClientProvider } from "@tanstack/react-query";
import { renderHook, waitFor } from "@testing-library/react";
import { http, HttpResponse } from "msw";
import type { ReactNode } from "react";
import { describe, expect, it } from "vitest";
import type { ManagedAuthStatus } from "@/lib/api";
import { providersQueryOptions } from "@/lib/query/queries";
import {
  useProviderCardInfo,
  useQuotaSourceSync,
} from "@/lib/query/quotaSource";
import type { Provider } from "@/types";
import { quotaCardPlanQuery } from "@/components/quota/quotaRegistry";
import { server } from "../msw/server";
import { createTestQueryClient } from "../utils/testQueryClient";
import {
  PLAIN_IDENTITY,
  quotaSource,
  resolvedCard,
  seedProviderCard,
} from "../utils/quotaSource";

const wrapperFor =
  (client: ReturnType<typeof createTestQueryClient>) =>
  ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={client}>{children}</QueryClientProvider>
  );

const status = (
  accountIds: string[],
  defaultAccountId: string | null,
): ManagedAuthStatus => ({
  provider: "codex_oauth",
  authenticated: accountIds.length > 0,
  default_account_id: defaultAccountId,
  accounts: accountIds.map((id) => ({
    id,
    provider: "codex_oauth",
    login: `${id}@example.test`,
    avatar_url: null,
    authenticated_at: 0,
    is_default: id === defaultAccountId,
    github_domain: "",
    requires_reauth: false,
  })),
});

describe("quotaCardPlanQuery", () => {
  it("reads the plan from the same cache entry the quota component fills", () => {
    const key = (
      display: Parameters<typeof quotaSource>[0],
      appId = "claude" as const,
      sourceKey: Parameters<typeof quotaSource>[2] = null,
    ) =>
      quotaCardPlanQuery(appId, quotaSource(display, 0, sourceKey))?.queryKey ??
      null;

    expect(key({ kind: "copilot", accountId: "gh-1" })).toEqual([
      "copilot",
      "quota",
      "gh-1",
    ]);
    // 没绑账号的卡读后端解析出的那个账号（授权中心的默认账号）的缓存，和绑了这个号的卡、
    // 授权中心的账号行是同一条
    expect(
      key({ kind: "copilot", accountId: null }, "claude", {
        kind: "account",
        service: "copilot",
        accountId: "gh-default",
      }),
    ).toEqual(["copilot", "quota", "gh-default"]);
    expect(
      key({ kind: "codexAccount", accountId: null }, "claude", {
        kind: "account",
        service: "codex",
        accountId: "cx-default",
      }),
    ).toEqual(["codex_oauth", "quota", "cx-default"]);
    // 定不出账号（授权中心里没有账号；Codex / xAI 这时来源键是按供应商存的那条回退）：
    // 没有额度查询，也就没有套餐可读
    expect(key({ kind: "copilot", accountId: null })).toBeNull();
    expect(
      key({ kind: "codexAccount", accountId: null }, "claude", {
        kind: "provider",
        app: "claude",
        providerId: "p",
      }),
    ).toBeNull();
    expect(key({ kind: "xaiAccount", accountId: "xai-1" })).toEqual([
      "xai_oauth",
      "quota",
      "xai-1",
    ]);
    expect(key({ kind: "kimi", accountId: "managed:kimi" })).toEqual([
      "kimi_oauth",
      "quota",
      "managed:kimi",
    ]);
    expect(key({ kind: "agyAccount", accountId: "sub-b" })).toEqual([
      "agy_oauth",
      "quota",
      "sub-b",
    ]);
    expect(
      quotaCardPlanQuery("grokbuild", quotaSource({ kind: "clientLogin" }))
        ?.queryKey,
    ).toEqual(["subscription", "quota", "grokbuild"]);
  });

  it("has no plan to read for Claude's default login, scripts, or no source", () => {
    expect(
      quotaCardPlanQuery("claude", quotaSource({ kind: "clientLogin" })),
    ).toBe(null);
    expect(
      quotaCardPlanQuery(
        "claude",
        quotaSource({ kind: "claudeAccount", accountId: "a" }),
      ),
    ).toBe(null);
    expect(
      quotaCardPlanQuery(
        "claude",
        quotaSource({ kind: "script", multiPlan: true, tiered: false }),
      ),
    ).toBe(null);
    expect(quotaCardPlanQuery("claude", null)).toBe(null);
  });
});

describe("provider cards arrive with the provider list", () => {
  const bound: Provider = {
    id: "claude-work",
    name: "Claude Work",
    category: "official",
    settingsConfig: { env: {} },
    meta: {
      authBinding: {
        source: "managed_account",
        authProvider: "claude_official",
        accountId: "work:org",
      },
    },
  };

  // 列表和后端对每张卡的判断是同一次读取、同一条缓存：卡片渲染时两者同时可用
  it("stores each card's identity and quota source next to the list in one cache entry", async () => {
    const resolved = resolvedCard("claude", bound);
    server.use(
      http.post("http://tauri.local/get_provider_cards", () =>
        HttpResponse.json({ [bound.id]: { provider: bound, ...resolved } }),
      ),
    );
    const client = createTestQueryClient();

    const data = await client.fetchQuery(providersQueryOptions("claude"));

    expect(data.providers).toEqual({ [bound.id]: bound });
    expect(data.cards).toEqual({ [bound.id]: resolved });
    expect(resolved.identity).toMatchObject({
      official: true,
      kind: "claudeAccount",
      account: { service: "claude", accountId: "work:org" },
    });
  });

  it("gives a card what the backend resolved, and a plain card with no quota when the list has none", () => {
    const client = createTestQueryClient();
    const wrapper = wrapperFor(client);
    const resolved = resolvedCard("claude", bound);
    seedProviderCard(client, "claude", bound.id, resolved);

    const { result } = renderHook(
      () => useProviderCardInfo("claude", bound.id),
      { wrapper },
    );
    expect(result.current).toEqual(resolved);

    for (const [app, id] of [
      ["claude", "missing"],
      ["codex", bound.id],
    ] as const) {
      const { result: other } = renderHook(() => useProviderCardInfo(app, id), {
        wrapper,
      });
      expect(other.current).toEqual({
        identity: PLAIN_IDENTITY,
        quotaSource: null,
        quotaTestSource: null,
      });
    }
  });

  // 卡片只订阅列表的缓存：每张卡挂载都去重取一遍列表没有意义，列表由 useProvidersQuery 取
  it("does not fetch the list on behalf of a card", async () => {
    let calls = 0;
    server.use(
      http.post("http://tauri.local/get_provider_cards", () => {
        calls += 1;
        return HttpResponse.json({});
      }),
    );
    const client = createTestQueryClient();
    renderHook(() => useProviderCardInfo("claude", "a"), {
      wrapper: wrapperFor(client),
    });
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(calls).toBe(0);
  });
});

describe("useQuotaSourceSync", () => {
  const setup = () => {
    const client = createTestQueryClient();
    const lists = ["claude", "codex"].map(
      (app) => providersQueryOptions(app as "claude").queryKey,
    );
    for (const key of lists) {
      client.setQueryData(key, {
        providers: {},
        currentProviderId: "",
        cards: {},
      });
    }
    // 列表前缀下别的查询（模式、聚合名单）不跟着失效
    client.setQueryData(["providers", "claude", "mode"], {});
    renderHook(() => useQuotaSourceSync(), { wrapper: wrapperFor(client) });
    const invalidated = () =>
      lists.map((key) => client.getQueryState(key)?.isInvalidated);
    return { client, invalidated };
  };
  const statusKey = ["managed-auth-status", "codex_oauth"];

  it("re-resolves every app's cards when the default account changes", async () => {
    const { client, invalidated } = setup();

    // 第一次读到账号状态不算变化
    client.setQueryData(statusKey, status(["a", "b"], "a"));
    expect(invalidated()).toEqual([false, false]);
    // 同样的状态再读一遍（轮询）也不算
    client.setQueryData(statusKey, status(["a", "b"], "a"));
    expect(invalidated()).toEqual([false, false]);

    client.setQueryData(statusKey, status(["a", "b"], "b"));
    await waitFor(() => expect(invalidated()).toEqual([true, true]));
    expect(
      client.getQueryState(["providers", "claude", "mode"])?.isInvalidated,
    ).toBe(false);
  });

  it("re-resolves when an account is added or removed", async () => {
    const { client, invalidated } = setup();
    client.setQueryData(statusKey, status([], null));
    client.setQueryData(statusKey, status(["a"], "a"));
    await waitFor(() => expect(invalidated()).toEqual([true, true]));
  });

  // 后端解析身份时不碰钥匙串：agy 登着哪个号，要等界面读过一次状态它才知道
  it("re-resolves on the first read of the agy login", async () => {
    const { client, invalidated } = setup();
    client.setQueryData(
      ["managed-auth-status", "agy_oauth"],
      status(["agy-1"], "agy-1"),
    );
    await waitFor(() => expect(invalidated()).toEqual([true, true]));
  });

  it("ignores queries that have nothing to do with accounts", () => {
    const { client, invalidated } = setup();
    client.setQueryData(["settings"], { a: 1 });
    client.setQueryData(["settings"], { a: 2 });
    expect(invalidated()).toEqual([false, false]);
  });
});
