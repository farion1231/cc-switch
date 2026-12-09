import { QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { ProviderCard } from "@/components/providers/ProviderCard";
import type { ManagedAuthStatus } from "@/lib/api";
import type { Provider } from "@/types";
import { createTestQueryClient } from "../utils/testQueryClient";
import {
  seedResolvedCard,
  type QuotaFixtureRuntime,
} from "../utils/quotaSource";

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

vi.mock("@/components/ProviderIcon", () => ({
  ProviderIcon: () => null,
}));

vi.mock("@/components/UsageFooter", () => ({ default: () => null }));
vi.mock("@/components/quota/ProviderQuotaFooter", () => ({
  ProviderQuotaFooter: () => null,
}));

vi.mock("@/lib/query/failover", () => ({
  useProviderHealth: () => ({ data: undefined }),
}));

// 卡片自己那条按卡片查的额度（多套餐展开用）：这里不查
vi.mock("@/lib/query/quotaView", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/query/quotaView")>()),
  useCardQuotaView: () => ({ data: undefined }),
}));

const XAI_URL = "https://x.ai/grok";

const xaiProvider = (
  accountId: string | null,
  overrides: Partial<Provider> = {},
): Provider => ({
  id: "xai-grok",
  name: "xAI (Grok)",
  category: "third_party",
  websiteUrl: XAI_URL,
  settingsConfig: { env: {} },
  meta: {
    providerType: "xai_oauth",
    ...(accountId
      ? {
          authBinding: {
            source: "managed_account",
            authProvider: "xai_oauth",
            accountId,
          },
        }
      : {}),
  },
  ...overrides,
});

const account = (
  id: string,
  login: string,
  requiresReauth = false,
): ManagedAuthStatus["accounts"][number] => ({
  id,
  provider: "xai_oauth",
  login,
  avatar_url: null,
  authenticated_at: 0,
  is_default: false,
  github_domain: "x.ai",
  reauth_required: false,
  requires_reauth: requiresReauth,
});

const status = (
  accounts: ManagedAuthStatus["accounts"],
  defaultAccountId: string | null = null,
): ManagedAuthStatus => ({
  provider: "xai_oauth",
  authenticated: true,
  default_account_id: defaultAccountId,
  accounts,
});

function renderCard(
  provider: Provider,
  planName?: string,
  runtime: QuotaFixtureRuntime = "signedOut",
) {
  const queryClient = createTestQueryClient();
  // 额度来源取后端对这张卡解析出的那份：xAI OAuth 卡的额度属于它的 xAI 账号（没绑时为
  // 授权中心的默认账号）；旧数据里用量模板是 github_copilot 的卡，后端先认成 Copilot 卡
  seedResolvedCard(queryClient, "claude", provider, runtime);
  if (planName) {
    queryClient.setQueryData(
      [
        "xai_oauth",
        "quota",
        provider.meta?.authBinding?.accountId ?? "default",
      ],
      { success: true, tiers: [], planName },
    );
  }
  return render(
    <QueryClientProvider client={queryClient}>
      <ProviderCard
        provider={provider}
        appId="claude"
        isCurrent={false}
        presentation={{ chips: [], buttons: [] }}
        onEdit={vi.fn()}
        onDelete={vi.fn()}
        onConfigureUsage={vi.fn()}
        onOpenWebsite={vi.fn()}
        onDuplicate={vi.fn()}
      />
    </QueryClientProvider>,
  );
}

describe("ProviderCard xAI OAuth account subtitle", () => {
  beforeEach(() => {
    authGetStatus.mockReset();
  });

  it("shows the bound xAI account and plan instead of the website URL", async () => {
    authGetStatus.mockResolvedValue(
      status([account("xai-1", "grok@x.ai")], "xai-1"),
    );

    renderCard(xaiProvider("xai-1"), "SuperGrok");

    expect(await screen.findByText("grok@x.ai")).toBeInTheDocument();
    expect(screen.getByText("· SuperGrok")).toBeInTheDocument();
    expect(screen.queryByText(XAI_URL)).not.toBeInTheDocument();
  });

  it("falls back to the xAI account when the legacy Copilot template has no account", async () => {
    authGetStatus.mockImplementation(async (provider) =>
      provider === "github_copilot"
        ? { accounts: [], default_account_id: null }
        : status([account("xai-1", "grok@x.ai")], "xai-1"),
    );
    const provider = xaiProvider("xai-1");
    provider.meta!.usage_script = {
      enabled: true,
      language: "javascript",
      code: "",
      templateType: "github_copilot",
    };

    renderCard(provider);

    expect(await screen.findByText("grok@x.ai")).toBeInTheDocument();
  });

  // 没绑的卡跟授权中心的默认账号：是哪个号由后端随卡片身份给出（夹具里是 xai-default）
  it("shows the default account the backend resolved when the provider is unbound", async () => {
    authGetStatus.mockResolvedValue(
      status(
        [account("xai-default", "grok@x.ai"), account("xai-2", "work@x.ai")],
        "xai-default",
      ),
    );

    renderCard(xaiProvider(null), undefined, "signedIn");

    expect(await screen.findByText("grok@x.ai")).toBeInTheDocument();
    expect(screen.queryByText("work@x.ai")).not.toBeInTheDocument();
  });

  it("keeps manual notes on top of the account", async () => {
    authGetStatus.mockResolvedValue(
      status([account("xai-1", "grok@x.ai")], "xai-1"),
    );

    renderCard(xaiProvider("xai-1", { notes: "Work account" }), "SuperGrok");

    expect(await screen.findByText("Work account")).toBeInTheDocument();
    expect(screen.getByText("· SuperGrok")).toBeInTheDocument();
    expect(screen.queryByText("grok@x.ai")).not.toBeInTheDocument();
  });

  // 卡片写的是后端给的那个号。授权中心的默认账号换了之后，没绑的卡要等后端重新解析身份
  // （`useQuotaSourceSync` 盯着账号状态，见 tests/lib/quotaSource.test.tsx），在那之前不
  // 自己换成新的默认账号；状态轮询只更新这个号自己的登录状态
  it.each([
    ["unbound", null, "xai-default", "signedIn"],
    ["bound", "xai-1", "xai-1", "signedOut"],
  ] as const)(
    "keeps a %s card on the resolved account when the backend expires it",
    async (_, boundId, resolvedId, runtime) => {
      authGetStatus.mockResolvedValue(
        status(
          [account(resolvedId, "grok@x.ai"), account("xai-2", "work@x.ai")],
          resolvedId,
        ),
      );
      vi.useFakeTimers();
      const view = renderCard(xaiProvider(boundId), undefined, runtime);
      try {
        await act(async () => {
          await vi.advanceTimersByTimeAsync(1);
        });
        expect(screen.getByText("grok@x.ai")).toBeInTheDocument();

        authGetStatus.mockResolvedValue(
          status(
            [
              account(resolvedId, "grok@x.ai", true),
              account("xai-2", "work@x.ai"),
            ],
            "xai-2",
          ),
        );
        await act(async () => {
          await vi.advanceTimersByTimeAsync(15_000);
        });
        expect(screen.getByText("grok@x.ai")).toBeInTheDocument();
        expect(screen.getByText("xaiOauth.reauthRequired")).toBeInTheDocument();
        expect(screen.queryByText("work@x.ai")).not.toBeInTheDocument();
      } finally {
        view.unmount();
        vi.useRealTimers();
      }
    },
  );

  it("avoids repeating the login when the card name already contains it", async () => {
    authGetStatus.mockResolvedValue(
      status([account("xai-1", "grok@x.ai")], "xai-1"),
    );

    renderCard(xaiProvider("xai-1", { name: "xAI (grok@x.ai)" }));

    expect(await screen.findByText("xaiOauth.account")).toBeInTheDocument();
  });

  it("shows a reauth warning when the resolved account requires sign-in", async () => {
    authGetStatus.mockResolvedValue(
      status([account("xai-1", "grok@x.ai", true)], "xai-1"),
    );

    renderCard(xaiProvider("xai-1"));

    expect(await screen.findByText("grok@x.ai")).toBeInTheDocument();
    expect(screen.getByText("xaiOauth.reauthRequired")).toBeInTheDocument();
  });

  it("warns when the bound account no longer exists without falling back to default", async () => {
    authGetStatus.mockResolvedValue(
      status([account("xai-2", "work@x.ai")], "xai-2"),
    );

    renderCard(xaiProvider("deleted-account"));

    expect(
      await screen.findByText("copilot.statusUnavailable"),
    ).toBeInTheDocument();
    expect(screen.queryByText("work@x.ai")).not.toBeInTheDocument();
  });

  it("falls back to the website URL while the account status is loading", () => {
    authGetStatus.mockReturnValue(new Promise(() => {}));

    renderCard(xaiProvider("xai-1"));

    expect(screen.queryByText("grok@x.ai")).not.toBeInTheDocument();
    expect(screen.getByText(XAI_URL)).toBeInTheDocument();
  });

  it("does not query xAI account status for a non-xAI provider", () => {
    renderCard({
      id: "plain",
      name: "Plain Provider",
      category: "custom",
      settingsConfig: {},
    });

    expect(authGetStatus).not.toHaveBeenCalled();
  });
});
