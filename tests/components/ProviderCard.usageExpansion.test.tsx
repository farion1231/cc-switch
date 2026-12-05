import { QueryClientProvider } from "@tanstack/react-query";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { ProviderCard } from "@/components/providers/ProviderCard";
import type { TemplateType } from "@/config/constants";
import { usageKeys } from "@/lib/query/usage";
import type { Provider } from "@/types";
import { createTestQueryClient } from "../utils/testQueryClient";
import { seedResolvedCard } from "../utils/quotaSource";
import { quotaViewOfRaw } from "../utils/quotaRawCases";
import { justQueried } from "../utils/quotaView";

vi.mock("@/components/providers/ProviderActions", () => ({
  ProviderActions: () => null,
}));
vi.mock("@/components/ProviderIcon", () => ({ ProviderIcon: () => null }));
vi.mock("@/components/quota/ProviderQuotaFooter", async () => ({
  ProviderQuotaFooter: (
    await import("../utils/quotaFooterMock")
  ).quotaFooterByKind({
    clientLogin: () => <div>official-subscription-quota</div>,
    copilot: () => <div>copilot-account-quota</div>,
    // 脚本额度：卡片右侧那份不看，只看展开后的多套餐额度条出没出
    script: ({ expanded }) =>
      expanded ? <div>expanded-plan-details</div> : null,
  }),
}));
vi.mock("@/lib/query/failover", () => ({
  useProviderHealth: () => ({ data: undefined }),
}));

function renderCard({
  official = false,
  templateType = "custom",
  enabled = true,
}: {
  official?: boolean;
  templateType?: TemplateType;
  enabled?: boolean;
} = {}) {
  const provider: Provider = {
    id: "cached-usage-provider",
    name: "Usage provider",
    category: official ? "official" : "custom",
    settingsConfig: {
      env: { ANTHROPIC_BASE_URL: "https://example.com" },
    },
    meta: {
      usage_script: { enabled, language: "javascript", code: "", templateType },
    },
  };
  const queryClient = createTestQueryClient();
  seedResolvedCard(queryClient, "claude", provider);
  // A disabled React Query observer still receives existing cache entries.
  // 缓存里是后端替这份脚本结果算出的展示模型
  queryClient.setQueryData(
    usageKeys.script(provider.id, "claude"),
    justQueried(
      quotaViewOfRaw("script", {
        success: true,
        data: [
          {
            planName: "five_hour",
            total: 100,
            used: 0,
            remaining: 100,
            unit: "%",
          },
          {
            planName: "seven_day",
            total: 100,
            used: 30,
            remaining: 70,
            unit: "%",
          },
        ],
      }),
    ),
  );

  render(
    <QueryClientProvider client={queryClient}>
      <ProviderCard
        provider={provider}
        appId="claude"
        isCurrent={true}
        presentation={{ chips: [], buttons: [] }}
        onEdit={vi.fn()}
        onDelete={vi.fn()}
        onConfigureUsage={vi.fn()}
        onOpenWebsite={vi.fn()}
        onDuplicate={vi.fn()}
      />
    </QueryClientProvider>,
  );
  return queryClient;
}

describe("ProviderCard cached usage expansion", () => {
  it("uses the Copilot quota footer without enabling the script query", () => {
    const queryClient = renderCard({ templateType: "github_copilot" });

    expect(screen.getByText("copilot-account-quota")).toBeInTheDocument();
    expect(screen.queryByText("expanded-plan-details")).not.toBeInTheDocument();
    const scriptQuery = queryClient.getQueryCache().find({
      queryKey: usageKeys.script("cached-usage-provider", "claude"),
    });
    expect(scriptQuery?.isDisabled()).toBe(true);
  });

  it("keeps official subscription quota inline despite cached script tiers", () => {
    renderCard({ official: true, templateType: "official_subscription" });

    expect(screen.getByText("official-subscription-quota")).toBeInTheDocument();
    expect(screen.queryByText("expanded-plan-details")).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "收起" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "展开" }),
    ).not.toBeInTheDocument();
  });

  it.each<Parameters<typeof renderCard>[0]>([
    { official: true },
    { templateType: "official_subscription" },
    { templateType: "token_plan" },
    { enabled: false },
  ])("does not expand ineligible cached usage: %j", (options) => {
    renderCard(options);

    expect(screen.queryByText("expanded-plan-details")).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "收起" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "展开" }),
    ).not.toBeInTheDocument();
  });

  it("still expands ordinary multi-plan usage and allows collapsing it", async () => {
    const user = userEvent.setup();
    renderCard();

    expect(screen.getByText("expanded-plan-details")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "收起" }));
    expect(screen.queryByText("expanded-plan-details")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "展开" })).toBeInTheDocument();
  });
});
