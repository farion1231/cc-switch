import { QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ProviderCard } from "@/components/providers/ProviderCard";
import type { ManagedAuthStatus } from "@/lib/api";
import { providersApi, type ProviderCardEntry } from "@/lib/api/providers";
import { useProvidersQuery } from "@/lib/query/queries";
import { useQuotaSourceSync } from "@/lib/query/quotaSource";
import type { Provider } from "@/types";
import { createTestQueryClient } from "../utils/testQueryClient";
import { footerProps } from "../utils/quotaFooterMock";
import { resolvedCard } from "../utils/quotaSource";

const authGetStatus = vi.hoisted(() => vi.fn());

vi.mock("@/lib/api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/api")>();
  return {
    ...actual,
    authApi: { ...actual.authApi, authGetStatus },
  };
});
vi.mock("@/components/providers/ProviderCardActions", () => ({
  ProviderCardActions: () => null,
}));
vi.mock("@/components/ProviderIcon", () => ({ ProviderIcon: () => null }));
vi.mock("@/components/UsageFooter", () => ({ default: () => null }));
vi.mock("@/lib/query/failover", () => ({
  useProviderHealth: () => ({ data: undefined }),
}));
vi.mock("@/components/quota/ProviderQuotaFooter", async () => ({
  ProviderQuotaFooter: (await import("../utils/quotaFooterMock"))
    .ProviderQuotaFooterMock,
}));

/** 没绑账号的 xAI OAuth 卡：跟授权中心的默认 xAI 账号。 */
const unbound: Provider = {
  id: "xai-grok",
  name: "xAI (Grok)",
  category: "third_party",
  websiteUrl: "https://x.ai/grok",
  settingsConfig: { env: {} },
  meta: { providerType: "xai_oauth" },
};

/**
 * 后端在默认账号是 `defaultAccountId` 时对这张卡算出的结果：取夹具里默认账号为 xai-default
 * 的那份，只把默认账号换掉（身份和来源里别的都不随默认账号变）。
 */
function cardsWithDefault(
  defaultAccountId: string,
): Record<string, ProviderCardEntry> {
  const resolved = JSON.parse(
    JSON.stringify(resolvedCard("claude", unbound, "signedIn"))
      .split("xai-default")
      .join(defaultAccountId),
  );
  return { [unbound.id]: { provider: unbound, ...resolved } };
}

const status = (defaultAccountId: string): ManagedAuthStatus => ({
  provider: "xai_oauth",
  authenticated: true,
  default_account_id: defaultAccountId,
  accounts: [
    ["xai-default", "grok@x.ai"],
    ["xai-2", "work@x.ai"],
  ].map(([id, login]) => ({
    id,
    provider: "xai_oauth",
    login,
    avatar_url: null,
    authenticated_at: 0,
    is_default: id === defaultAccountId,
    github_domain: "x.ai",
    reauth_required: false,
    requires_reauth: false,
  })),
});

/** 应用里的接法：列表由 `useProvidersQuery` 取，账号状态由 `useQuotaSourceSync` 盯着。 */
function ProviderListHarness() {
  useQuotaSourceSync();
  const { data } = useProvidersQuery("claude");
  const provider = data?.providers[unbound.id];
  return provider ? (
    <ProviderCard
      provider={provider}
      appId="claude"
      isCurrent
      presentation={{ chips: [], buttons: [] }}
      onEdit={vi.fn()}
      onDelete={vi.fn()}
      onConfigureUsage={vi.fn()}
      onOpenWebsite={vi.fn()}
      onDuplicate={vi.fn()}
    />
  ) : null;
}

const settle = async (ms: number) => {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
};

describe("an unbound card follows the Auth Center default account end to end", () => {
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
    authGetStatus.mockReset();
    footerProps.mockClear();
  });

  // 状态轮询读到默认账号换了 → useQuotaSourceSync 让供应商列表重取 → 后端按新的默认账号
  // 重新算身份和来源 → 卡片副标题和额度区一起换成新账号
  it("re-resolves the card when the status poll sees a new default account", async () => {
    let backendDefault = "xai-default";
    const getCards = vi
      .spyOn(providersApi, "getCards")
      .mockImplementation(async () => cardsWithDefault(backendDefault));
    vi.spyOn(providersApi, "getCurrent").mockResolvedValue(unbound.id);
    authGetStatus.mockImplementation(async () => status(backendDefault));
    vi.useFakeTimers();

    const view = render(
      <QueryClientProvider client={createTestQueryClient()}>
        <ProviderListHarness />
      </QueryClientProvider>,
    );
    try {
      await settle(1);
      await settle(1);
      expect(screen.getByText("grok@x.ai")).toBeInTheDocument();
      expect(footerProps).toHaveBeenLastCalledWith(
        "xaiAccount",
        expect.objectContaining({
          source: expect.objectContaining({
            key: { kind: "account", service: "xai", accountId: "xai-default" },
          }),
        }),
      );
      const fetchesBefore = getCards.mock.calls.length;

      // 用户在授权中心把默认账号换成了另一个号；卡片这边靠 15 秒一次的状态轮询发现
      backendDefault = "xai-2";
      await settle(15_000);
      await settle(1);

      expect(getCards.mock.calls.length).toBeGreaterThan(fetchesBefore);
      expect(screen.getByText("work@x.ai")).toBeInTheDocument();
      expect(screen.queryByText("grok@x.ai")).not.toBeInTheDocument();
      expect(footerProps).toHaveBeenLastCalledWith(
        "xaiAccount",
        expect.objectContaining({
          source: expect.objectContaining({
            key: { kind: "account", service: "xai", accountId: "xai-2" },
          }),
        }),
      );
    } finally {
      view.unmount();
    }
  });
});
