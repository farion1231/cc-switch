import { QueryClientProvider } from "@tanstack/react-query";
import { render, screen } from "@testing-library/react";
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

const COPILOT_URL = "https://api.githubcopilot.com";

const copilotProvider = (
  accountId: string | null,
  overrides: Partial<Provider> = {},
): Provider => ({
  id: "copilot-x",
  name: "Copilot-X",
  category: "custom",
  websiteUrl: COPILOT_URL,
  settingsConfig: {},
  meta: {
    providerType: "github_copilot",
    ...(accountId
      ? {
          authBinding: {
            source: "managed_account",
            authProvider: "github_copilot",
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
): ManagedAuthStatus["accounts"][number] => ({
  id,
  provider: "github_copilot",
  login,
  avatar_url: null,
  authenticated_at: 0,
  is_default: false,
  github_domain: "github.com",
  reauth_required: false,
  requires_reauth: false,
});

const status = (
  accounts: ManagedAuthStatus["accounts"],
  defaultAccountId: string | null = null,
): ManagedAuthStatus => ({
  provider: "github_copilot",
  authenticated: true,
  default_account_id: defaultAccountId,
  accounts,
});

function renderCard(
  provider: Provider,
  runtime: QuotaFixtureRuntime = "signedOut",
) {
  const queryClient = createTestQueryClient();
  // 这张卡是不是 Copilot 反代卡、用哪个 GitHub 账号，都取后端对它算出的身份（夹具）
  seedResolvedCard(queryClient, "claude-desktop", provider, runtime);
  return render(
    <QueryClientProvider client={queryClient}>
      <ProviderCard
        provider={provider}
        appId="claude-desktop"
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

describe("ProviderCard Copilot account subtitle", () => {
  beforeEach(() => {
    authGetStatus.mockReset();
  });

  it("shows the bound GitHub account instead of the endpoint URL", async () => {
    authGetStatus.mockResolvedValue(
      status([account("acc-1", "abc@test.com")], "acc-1"),
    );

    renderCard(copilotProvider("acc-1"));

    expect(await screen.findByText("abc@test.com")).toBeInTheDocument();
    expect(screen.queryByText(COPILOT_URL)).not.toBeInTheDocument();
  });

  // 没绑的卡跟授权中心的默认账号：是哪个号由后端随卡片身份给出（夹具里是 gh-default）
  it("shows the default account the backend resolved when the provider is unbound", async () => {
    authGetStatus.mockResolvedValue(
      status(
        [
          account("gh-default", "abc@test.com"),
          account("acc-2", "abc@test.com-b"),
        ],
        "gh-default",
      ),
    );

    renderCard(copilotProvider(null), "signedIn");

    expect(await screen.findByText("abc@test.com")).toBeInTheDocument();
    expect(screen.queryByText("abc@test.com-b")).not.toBeInTheDocument();
  });

  it("keeps manual notes on top of the account", async () => {
    authGetStatus.mockResolvedValue(
      status([account("acc-1", "abc@test.com")], "acc-1"),
    );

    renderCard(copilotProvider("acc-1", { notes: "Work account" }));

    expect(await screen.findByText("Work account")).toBeInTheDocument();
    expect(screen.queryByText("abc@test.com")).not.toBeInTheDocument();
  });

  it("warns when the bound account no longer exists", async () => {
    authGetStatus.mockResolvedValue(
      status([account("acc-2", "abc@test.com-b")], "acc-2"),
    );

    renderCard(copilotProvider("deleted-account"));

    expect(await screen.findByText("状态不可用")).toBeInTheDocument();
  });

  it("falls back to the endpoint URL while the account status is loading", () => {
    authGetStatus.mockReturnValue(new Promise(() => {}));

    renderCard(copilotProvider("acc-1"));

    expect(screen.queryByText(/abc@test\.com/)).not.toBeInTheDocument();
    expect(screen.getByText(COPILOT_URL)).toBeInTheDocument();
  });

  it("does not query account status for a non-copilot provider", () => {
    renderCard({
      id: "plain",
      name: "Plain Provider",
      category: "custom",
      settingsConfig: {},
    });

    expect(authGetStatus).not.toHaveBeenCalled();
  });
});
