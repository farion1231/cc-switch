import { QueryClientProvider } from "@tanstack/react-query";
import { render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ProviderCard } from "@/components/providers/ProviderCard";
import type { AppId, ManagedAuthStatus } from "@/lib/api";
import { agyAuthStatusQuery, subscriptionKeys } from "@/lib/query/subscription";
import type { Provider } from "@/types";
import { createTestQueryClient } from "../utils/testQueryClient";

vi.mock("@/components/providers/ProviderCardActions", () => ({
  ProviderCardActions: () => null,
}));
vi.mock("@/components/ProviderIcon", () => ({ ProviderIcon: () => null }));
vi.mock("@/components/UsageFooter", () => ({ default: () => null }));
vi.mock("@/components/SubscriptionQuotaFooter", () => ({
  default: ({
    appId,
    autoQueryInterval,
  }: {
    appId: string;
    autoQueryInterval?: number;
  }) => (
    <span
      data-testid="subscription-quota"
      data-interval={String(autoQueryInterval)}
    >
      {appId}
    </span>
  ),
}));
vi.mock("@/components/CopilotQuotaFooter", () => ({ default: () => null }));
vi.mock("@/components/CodexOauthQuotaFooter", () => ({ default: () => null }));
vi.mock("@/components/XaiOauthQuotaFooter", () => ({ default: () => null }));
vi.mock("@/components/AgyAccountQuotaFooter", () => ({
  default: ({
    accountId,
    autoQueryInterval,
  }: {
    accountId: string;
    autoQueryInterval?: number;
  }) => (
    <span
      data-testid="agy-account-quota"
      data-interval={String(autoQueryInterval)}
    >
      {accountId}
    </span>
  ),
}));
const platform = vi.hoisted(() => ({ mac: false, linux: false }));
vi.mock("@/lib/platform", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/platform")>()),
  isMac: () => platform.mac,
  isLinux: () => platform.linux,
  isWindows: () => false,
}));
vi.mock("@/lib/query/failover", () => ({
  useProviderHealth: () => ({ data: undefined }),
}));
vi.mock("@/lib/query/queries", () => ({
  useUsageQuery: () => ({ data: undefined }),
}));

function renderCard(
  provider: Provider,
  appId: AppId = "agy",
  cachedAgyAuthStatus?: ManagedAuthStatus,
  cachedPlanName?: string,
) {
  const queryClient = createTestQueryClient();
  if (cachedAgyAuthStatus) {
    // A disabled React Query observer still receives existing cache entries.
    queryClient.setQueryData(agyAuthStatusQuery.queryKey, cachedAgyAuthStatus);
  }
  if (cachedPlanName) {
    const accountId = provider.meta?.authBinding?.accountId;
    const planKey = accountId
      ? ["agy_oauth", "quota", accountId]
      : subscriptionKeys.quota(appId);
    queryClient.setQueryData(planKey, {
      success: true,
      planName: cachedPlanName,
    });
  }
  return render(
    <QueryClientProvider client={queryClient}>
      <ProviderCard
        provider={provider}
        appId={appId}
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

afterEach(() => {
  platform.mac = false;
  platform.linux = false;
});

const relay: Provider = {
  id: "relay",
  name: "Relay",
  settingsConfig: {
    env: {
      GEMINI_API_KEY: "k",
      GOOGLE_GEMINI_BASE_URL: "https://relay.example.com",
    },
    config: { model: { name: "Gemini 3.1 Pro (High)" } },
  },
};

describe("ProviderCard Antigravity subtitle", () => {
  it("shows the endpoint on key cards like Claude Code / Codex, not the gateway models", () => {
    renderCard({
      ...relay,
      settingsConfig: {
        ...relay.settingsConfig,
        gateway: {
          models: ["gemini-3.6-pro", "gemini-3.8-flash"],
          defaultModel: "gemini-3.8-flash",
        },
      },
    });
    expect(screen.getByText("https://relay.example.com")).toBeInTheDocument();
    expect(screen.queryByText("gemini-3.8-flash +1")).not.toBeInTheDocument();
    expect(screen.queryByText("Gemini 3.1 Pro (High)")).not.toBeInTheDocument();
  });

  it("does not show the legacy display-name model", () => {
    renderCard({
      ...relay,
      settingsConfig: { env: { GEMINI_MODEL: "Gemini 3.8 Flash (Low)" } },
    });
    expect(
      screen.queryByText("Gemini 3.8 Flash (Low)"),
    ).not.toBeInTheDocument();
  });
});

describe("ProviderCard Antigravity official quota", () => {
  const official: Provider = {
    id: "official",
    name: "Antigravity",
    category: "official",
    settingsConfig: { config: {} },
    meta: {
      usage_script: {
        enabled: true,
        language: "javascript",
        code: "",
        templateType: "official_subscription",
      },
    },
  };

  it("shows the signed-in quota once official usage is turned on", () => {
    renderCard(official);
    expect(screen.getByTestId("subscription-quota")).toHaveTextContent("agy");
  });

  it("stays hidden while usage is off", () => {
    renderCard({
      ...official,
      meta: {
        usage_script: { ...official.meta!.usage_script!, enabled: false },
      },
    });
    expect(screen.queryByTestId("subscription-quota")).not.toBeInTheDocument();
  });

  const bound: Provider = {
    ...official,
    meta: {
      ...official.meta,
      authBinding: {
        source: "managed_account",
        authProvider: "agy_oauth",
        accountId: "sub-b",
      },
    },
  };

  it.each(["mac", "linux"] as const)(
    "shows the bound account's quota on %s",
    (os) => {
      platform.mac = os === "mac";
      platform.linux = os === "linux";
      renderCard(bound);
      expect(screen.getByTestId("agy-account-quota")).toHaveTextContent(
        "sub-b",
      );
      expect(
        screen.queryByTestId("subscription-quota"),
      ).not.toBeInTheDocument();
    },
  );

  it("ignores the binding where accounts cannot be switched", () => {
    platform.mac = false;
    platform.linux = false;
    renderCard(bound);
    expect(screen.getByTestId("subscription-quota")).toHaveTextContent("agy");
    expect(screen.queryByTestId("agy-account-quota")).not.toBeInTheDocument();
  });

  it("defaults autoQueryInterval to 0 for both bound and unbound agy official cards while preserving explicit positive intervals", () => {
    platform.mac = true;
    const unsavedUnboundRender = renderCard({
      id: "official-unsaved",
      name: "Antigravity",
      category: "official",
      settingsConfig: { config: {} },
    });
    expect(screen.getByTestId("subscription-quota")).toHaveAttribute(
      "data-interval",
      "0",
    );
    unsavedUnboundRender.unmount();

    const unsavedBoundRender = renderCard({
      id: "bound-unsaved",
      name: "Antigravity",
      category: "official",
      settingsConfig: { config: {} },
      meta: {
        authBinding: {
          source: "managed_account",
          authProvider: "agy_oauth",
          accountId: "sub-b",
        },
      },
    });
    expect(screen.getByTestId("agy-account-quota")).toHaveAttribute(
      "data-interval",
      "0",
    );
    unsavedBoundRender.unmount();

    const unboundRender = renderCard(official);
    expect(screen.getByTestId("subscription-quota")).toHaveAttribute(
      "data-interval",
      "0",
    );
    unboundRender.unmount();

    const boundRender = renderCard(bound);
    expect(screen.getByTestId("agy-account-quota")).toHaveAttribute(
      "data-interval",
      "0",
    );
    boundRender.unmount();

    const explicitUnboundRender = renderCard({
      ...official,
      meta: {
        ...official.meta,
        usage_script: {
          ...official.meta!.usage_script!,
          autoQueryInterval: 10,
        },
      },
    });
    expect(screen.getByTestId("subscription-quota")).toHaveAttribute(
      "data-interval",
      "10",
    );
    explicitUnboundRender.unmount();

    renderCard({
      ...bound,
      meta: {
        ...bound.meta,
        usage_script: {
          ...bound.meta!.usage_script!,
          autoQueryInterval: 10,
        },
      },
    });
    expect(screen.getByTestId("agy-account-quota")).toHaveAttribute(
      "data-interval",
      "10",
    );
  });
});

describe("ProviderCard cached Antigravity auth status isolation", () => {
  const cachedAgyAuthStatus: ManagedAuthStatus = {
    provider: "agy_oauth",
    authenticated: true,
    default_account_id: "agy-active",
    accounts: [
      {
        id: "agy-active",
        provider: "agy_oauth",
        login: "alice@example.com",
        avatar_url: null,
        authenticated_at: 1,
        is_default: true,
        github_domain: "",
        requires_reauth: false,
      },
      {
        id: "agy-other",
        provider: "agy_oauth",
        login: "bob@example.com",
        avatar_url: null,
        authenticated_at: 2,
        is_default: false,
        github_domain: "",
        requires_reauth: false,
      },
    ],
  };

  const agyOfficial: Provider = {
    id: "agy-official",
    name: "Antigravity",
    category: "official",
    settingsConfig: { config: {} },
  };

  it("does not leak cached agy badge or email onto non-agy third-party cards", () => {
    platform.mac = true;
    const codexThirdParty: Provider = {
      id: "deepseek",
      name: "DeepSeek",
      websiteUrl: "https://api.deepseek.com",
      settingsConfig: {
        auth: { OPENAI_API_KEY: "sk-test" },
        config: 'base_url = "https://api.deepseek.com"',
      },
    };

    renderCard(codexThirdParty, "codex", cachedAgyAuthStatus);

    expect(screen.getByText("https://api.deepseek.com")).toBeInTheDocument();
    expect(screen.queryByText("alice@example.com")).not.toBeInTheDocument();
    expect(screen.queryByText("authCenter.inUseBy")).not.toBeInTheDocument();
  });

  it("does not leak cached agy badge onto non-agy official cards", () => {
    platform.mac = true;
    const codexOfficial: Provider = {
      id: "codex-official",
      name: "OpenAI Official",
      category: "official",
      settingsConfig: { auth: {}, config: "" },
    };

    renderCard(codexOfficial, "codex", cachedAgyAuthStatus);

    expect(screen.queryByText("alice@example.com")).not.toBeInTheDocument();
    expect(screen.queryByText("authCenter.inUseBy")).not.toBeInTheDocument();
  });

  it("does not leak cached agy badge or email onto non-official agy cards", () => {
    platform.mac = true;
    renderCard(relay, "agy", cachedAgyAuthStatus);

    expect(screen.getByText("https://relay.example.com")).toBeInTheDocument();
    expect(screen.queryByText("alice@example.com")).not.toBeInTheDocument();
    expect(screen.queryByText("authCenter.inUseBy")).not.toBeInTheDocument();
  });

  it("does not show cached agy badge or email where account switching is unsupported", () => {
    platform.mac = false;
    platform.linux = false;
    renderCard(agyOfficial, "agy", cachedAgyAuthStatus);

    expect(screen.queryByText("alice@example.com")).not.toBeInTheDocument();
    expect(screen.queryByText("authCenter.inUseBy")).not.toBeInTheDocument();
  });

  it("shows the active agy email without an in-use badge (the current card says so)", () => {
    platform.mac = true;
    renderCard(agyOfficial, "agy", cachedAgyAuthStatus);

    expect(screen.getByText("alice@example.com")).toBeInTheDocument();
    expect(screen.queryByText("authCenter.inUseBy")).not.toBeInTheDocument();
  });

  it("shows bound account email without in-use badge when another agy account is active", () => {
    platform.mac = true;
    renderCard(
      {
        ...agyOfficial,
        meta: {
          authBinding: {
            source: "managed_account",
            authProvider: "agy_oauth",
            accountId: "agy-other",
          },
        },
      },
      "agy",
      cachedAgyAuthStatus,
    );

    expect(screen.getByText("bob@example.com")).toBeInTheDocument();
    expect(screen.queryByText("alice@example.com")).not.toBeInTheDocument();
    expect(screen.queryByText("authCenter.inUseBy")).not.toBeInTheDocument();
  });

  it("preserves manual notes alongside the subscription tier on bound official cards", () => {
    platform.mac = true;
    renderCard(
      {
        ...agyOfficial,
        notes: "  Work account  ",
        meta: {
          authBinding: {
            source: "managed_account",
            authProvider: "agy_oauth",
            accountId: "agy-other",
          },
        },
      },
      "agy",
      cachedAgyAuthStatus,
      "AI Pro",
    );

    const subtitle = screen.getByText("Work account");
    expect(subtitle).toHaveAttribute("title", "Work account");
    expect(subtitle).toHaveClass("truncate");
    expect(screen.getByText("· AI Pro")).toBeInTheDocument();
    expect(screen.queryByText("bob@example.com")).not.toBeInTheDocument();
  });

  it("preserves manual notes alongside the subscription tier on unbound official cards", () => {
    platform.mac = true;
    renderCard(
      {
        ...agyOfficial,
        notes: "Personal account",
      },
      "agy",
      cachedAgyAuthStatus,
      "AI Ultra",
    );

    const subtitle = screen.getByText("Personal account");
    expect(subtitle).toHaveAttribute("title", "Personal account");
    expect(screen.getByText("· AI Ultra")).toBeInTheDocument();
    expect(screen.queryByText("alice@example.com")).not.toBeInTheDocument();
  });

  it("falls back to the account email when manual notes are whitespace only", () => {
    platform.mac = true;
    renderCard(
      {
        ...agyOfficial,
        notes: "   ",
        meta: {
          authBinding: {
            source: "managed_account",
            authProvider: "agy_oauth",
            accountId: "agy-other",
          },
        },
      },
      "agy",
      cachedAgyAuthStatus,
    );

    expect(screen.getByText("bob@example.com")).toHaveAttribute(
      "title",
      "bob@example.com",
    );
  });

  it("falls back to last_quota planName on bound agy official cards when live quota cache is absent", () => {
    platform.mac = true;
    const queryClient = createTestQueryClient();
    queryClient.setQueryData(agyAuthStatusQuery.queryKey, cachedAgyAuthStatus);
    queryClient.setQueryData(["agy_oauth", "last_quota", "agy-other"], {
      success: true,
      planName: "AI Pro",
    });

    render(
      <QueryClientProvider client={queryClient}>
        <ProviderCard
          provider={{
            ...agyOfficial,
            meta: {
              authBinding: {
                source: "managed_account",
                authProvider: "agy_oauth",
                accountId: "agy-other",
              },
            },
          }}
          appId="agy"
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

    expect(screen.getByText("bob@example.com")).toBeInTheDocument();
    expect(screen.getByText("· AI Pro")).toBeInTheDocument();
  });

  it("shows read-only snapshot timestamp in subtitle only for non-current or gateway-in-use bound agy cards with cached snapshot", () => {
    platform.mac = true;
    const queriedAt = Date.now() - 3600_000;
    const validSnapshot = {
      success: true,
      planName: "AI Pro",
      queriedAt,
      tiers: [
        { name: "agy_gemini_five_hour", utilization: 30, resetsAt: null },
      ],
    };
    const renderBoundCard = (
      accountId: string,
      {
        authStatus = cachedAgyAuthStatus,
        usageEnabled = true,
        seedSnapshot = validSnapshot,
      }: {
        authStatus?: ManagedAuthStatus;
        usageEnabled?: boolean;
        seedSnapshot?: Record<string, unknown> | null;
      } = {},
    ) => {
      const queryClient = createTestQueryClient();
      queryClient.setQueryData(agyAuthStatusQuery.queryKey, authStatus);
      if (seedSnapshot !== null) {
        queryClient.setQueryData(
          ["agy_oauth", "last_quota", accountId],
          seedSnapshot,
        );
      }
      return render(
        <QueryClientProvider client={queryClient}>
          <ProviderCard
            provider={{
              ...agyOfficial,
              meta: {
                authBinding: {
                  source: "managed_account",
                  authProvider: "agy_oauth",
                  accountId,
                },
                usage_script: {
                  enabled: usageEnabled,
                  language: "javascript",
                  code: "",
                  templateType: "official_subscription",
                },
              },
            }}
            appId="agy"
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
    };

    // 1. 非当前号 + 有有效 last_quota：副标题展示 · AI Pro · 更新时间
    const nonCurrentRender = renderBoundCard("agy-other");
    expect(screen.getByText("bob@example.com")).toBeInTheDocument();
    expect(screen.getByText("· AI Pro")).toBeInTheDocument();
    const updatedSpan = screen.getByText("· quota.updatedAt");
    expect(updatedSpan).toHaveClass("text-fg-3");
    nonCurrentRender.unmount();

    // 2. 当前号且未开网关：即使存在 last_quota 缓存也不在副标题加快照时间
    const activeRender = renderBoundCard("agy-active", {
      authStatus: { ...cachedAgyAuthStatus, gateway_in_use: false },
    });
    expect(screen.getByText("alice@example.com")).toBeInTheDocument();
    expect(screen.queryByText("· quota.updatedAt")).not.toBeInTheDocument();
    activeRender.unmount();

    // 3. 当前号但开启了第三方网关：只读快照态，副标题展示更新时间
    const gatewayRender = renderBoundCard("agy-active", {
      authStatus: { ...cachedAgyAuthStatus, gateway_in_use: true },
    });
    expect(screen.getByText("alice@example.com")).toBeInTheDocument();
    expect(screen.getByText("· quota.updatedAt")).toBeInTheDocument();
    gatewayRender.unmount();

    // 4. 非当前号但关闭了用量查询或快照为空：不展示更新时间
    const disabledUsageRender = renderBoundCard("agy-other", {
      usageEnabled: false,
    });
    expect(screen.queryByText("· quota.updatedAt")).not.toBeInTheDocument();
    disabledUsageRender.unmount();

    const emptyTiersRender = renderBoundCard("agy-other", {
      seedSnapshot: { success: true, planName: "AI Pro", queriedAt, tiers: [] },
    });
    expect(screen.queryByText("· quota.updatedAt")).not.toBeInTheDocument();
    emptyTiersRender.unmount();

    renderBoundCard("agy-other", { seedSnapshot: null });
    expect(screen.queryByText("· quota.updatedAt")).not.toBeInTheDocument();
  });
});
