import fs from "node:fs";
import path from "node:path";
import { QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { ProviderCard } from "@/components/providers/ProviderCard";
import type { ProviderQuotaSource, QuotaDisplay } from "@/lib/api/subscription";
import type { AppId } from "@/lib/api/types";
import type { Provider } from "@/types";
import { createTestQueryClient } from "../utils/testQueryClient";
import { footerProps } from "../utils/quotaFooterMock";
import { quotaSource, seedQuotaSource } from "../utils/quotaSource";

vi.mock("@/components/providers/ProviderCardActions", () => ({
  ProviderCardActions: () => null,
}));
vi.mock("@/components/ProviderIcon", () => ({ ProviderIcon: () => null }));
vi.mock("@/lib/query/failover", () => ({
  useProviderHealth: () => ({ data: undefined }),
}));
// 卡片自己那条按卡片查的额度（多套餐展开用）：这里不查
vi.mock("@/lib/query/quotaView", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/query/quotaView")>()),
  useCardQuotaView: () => ({ data: undefined }),
}));

vi.mock("@/components/quota/ProviderQuotaFooter", async () => ({
  ProviderQuotaFooter: (await import("../utils/quotaFooterMock"))
    .ProviderQuotaFooterMock,
}));

/** 一张自己带着用量脚本配置的第三方卡：卡片不能凭这些字段自己决定画什么。 */
const scriptedRelay: Provider = {
  id: "relay",
  name: "Relay",
  category: "third_party",
  websiteUrl: "https://relay.example.test",
  settingsConfig: { env: { ANTHROPIC_BASE_URL: "https://relay.example.test" } },
  meta: {
    usage_script: {
      enabled: true,
      language: "javascript",
      code: "",
      templateType: "balance",
      autoQueryInterval: 30,
    },
  },
};

function renderCard(
  options: {
    appId?: AppId;
    source?: ProviderQuotaSource | null;
    provider?: Provider;
  } = {},
) {
  const appId = options.appId ?? "claude";
  const provider = options.provider ?? scriptedRelay;
  const queryClient = createTestQueryClient();
  if (options.source !== undefined) {
    seedQuotaSource(queryClient, appId, provider.id, options.source);
  }
  render(
    <QueryClientProvider client={queryClient}>
      <ProviderCard
        provider={provider}
        appId={appId}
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

describe("ProviderCard draws the quota source resolved by the backend", () => {
  // 身份和额度来源随供应商列表一起到：列表里还没有这张卡时（应用里不会出现，卡片就是照
  // 列表画的）不凭卡上的字段先画点什么，到了再按后端说的画
  it("shows no quota area for a card the list has not delivered, then the resolved one", async () => {
    const queryClient = renderCard();
    // 卡上明明开着用量脚本，也不先画脚本额度
    expect(screen.queryByTestId("quota-footer")).not.toBeInTheDocument();
    expect(footerProps).not.toHaveBeenCalled();

    act(() => {
      seedQuotaSource(
        queryClient,
        "claude",
        scriptedRelay.id,
        quotaSource({ kind: "copilot", accountId: null }),
      );
    });
    expect(await screen.findByTestId("quota-footer")).toHaveTextContent(
      "copilot",
    );
    expect(footerProps).not.toHaveBeenCalledWith("script", expect.anything());
  });

  it("shows no quota area when the backend says the card has none", () => {
    renderCard({ source: null });
    expect(screen.queryByTestId("quota-footer")).not.toBeInTheDocument();
  });

  it.each<[QuotaDisplay, AppId]>([
    [{ kind: "copilotCli", accountId: "gh-1", cliLogin: null }, "copilot"],
    [{ kind: "copilot", accountId: "gh-1" }, "claude"],
    [{ kind: "codexAccount", accountId: null }, "claude"],
    [{ kind: "xaiAccount", accountId: "xai-1" }, "codex"],
    [{ kind: "workbuddy", accountId: "wb-1" }, "workbuddy"],
    [{ kind: "codebuddy", accountId: "u1" }, "codebuddy"],
    [{ kind: "kimi", accountId: "relay" }, "kimi"],
    [{ kind: "claudeAccount", accountId: "work:org" }, "claude"],
    [{ kind: "agyAccount", accountId: "sub-b" }, "agy"],
    [{ kind: "clientLogin" }, "gemini"],
    [{ kind: "script", multiPlan: true, tiered: false }, "claude"],
  ])("hands %j to the quota registry as resolved", (display, appId) => {
    renderCard({ appId, source: quotaSource(display) });

    expect(screen.getByTestId("quota-footer")).toHaveTextContent(display.kind);
    expect(footerProps).toHaveBeenCalledWith(
      display.kind,
      expect.objectContaining({
        appId,
        provider: scriptedRelay,
        source: quotaSource(display),
        isCurrent: true,
      }),
    );
  });

  it("passes on the resolved polling interval untouched", () => {
    renderCard({
      source: quotaSource({ kind: "claudeAccount", accountId: "a" }, 12),
    });
    expect(footerProps).toHaveBeenLastCalledWith(
      "claudeAccount",
      expect.objectContaining({
        source: expect.objectContaining({ autoQueryMinutes: 12 }),
      }),
    );

    renderCard({
      source: quotaSource({ kind: "codexAccount", accountId: null }, 5),
    });
    expect(footerProps).toHaveBeenLastCalledWith(
      "codexAccount",
      expect.objectContaining({
        source: expect.objectContaining({ autoQueryMinutes: 5 }),
      }),
    );
  });
});

// 额度属于谁只在后端解析（`services/quota/source.rs`）。卡片再去读用量开关、模板名，
// 或者自己拼额度查询键，就又是一份会和后端、托盘走岔的来源判断。
describe("ProviderCard does not decide the quota source itself", () => {
  const source = fs.readFileSync(
    path.resolve(__dirname, "../../src/components/providers/ProviderCard.tsx"),
    "utf8",
  );

  it.each([
    ["the usage toggle / template / interval", /usage_script/],
    ["usage template names", /templateType|TEMPLATE_TYPES/],
    ["the client-login quota query key", /subscriptionKeys/],
    ["hand-built quota query keys", /["'`]quota["'`]/],
    [
      "a quota component per service",
      /from "@\/components\/(providers\/)?\w+QuotaFooter"|switch \(quotaDisplay\.kind\)/,
    ],
    [
      "its own enabled flags",
      /\b(const|let)\s+\w*(usageEnabled|QuotaEnabled)\b/,
    ],
    [
      "the official-subscription switch",
      /officialSubscriptionEnabled|isOfficialSubscriptionUsage/,
    ],
  ])("never reads %s", (_, pattern) => {
    expect(source).not.toMatch(pattern);
  });

  it("asks the backend-resolved card instead", () => {
    expect(source).toContain("useProviderCardInfo(appId, provider.id)");
  });
});

// 这张卡是谁的（是不是官方卡、绑了哪个号、是不是 Copilot / OAuth 卡、跟不跟默认账号）只在
// 后端判断（`provider_identity.rs`），随列表下发。卡片、账号副标题、用量配置弹窗、Copilot
// CLI 额度区再从卡上的字段推一遍，就又是一份会和后端、托盘走岔的身份判断。
describe("card components do not infer the card's identity from provider fields", () => {
  const files = [
    "providers/ProviderCard.tsx",
    "providers/ProviderCardAccountLines.tsx",
    "UsageScriptModal.tsx",
    "CopilotCliQuotaFooter.tsx",
  ].map(
    (name) =>
      [
        name,
        fs.readFileSync(
          path.resolve(__dirname, "../../src/components", name),
          "utf8",
        ),
      ] as const,
  );
  const patterns: [string, RegExp][] = [
    [
      "the account bound on the card",
      /authBinding|resolveManagedAccountId|githubAccountId/,
    ],
    ["the declared provider type", /providerType|PROVIDER_TYPES/],
    ["the card's category", /\.category\b/],
    [
      "a local official / Copilot / Codex identity check",
      /\b(isOfficialCard|isOfficialSubscriptionCard|isOfficialAccount|isCopilotProxyCard|isCopilotByok|isCopilotOfficialCard|resolveCodexOfficialIdentity|isWorkBuddyOfficial|boundWorkBuddyAccountId)\b/,
    ],
    ["whether this platform can switch the agy login", /canSwitchAgyAccount/],
    [
      "the Auth Center default account (which account a card follows)",
      /default_account_id/,
    ],
    [
      "an app-capability check for official quota",
      /appHas\([^)]*"officialSubscription"\)/,
    ],
  ];

  it.each(
    files.flatMap(([name, text]) =>
      patterns.map(([what, pattern]) => [name, what, pattern, text] as const),
    ),
  )("%s never reads %s", (_, __, pattern, text) => {
    expect(text).not.toMatch(pattern);
  });

  it("the patterns catch the checks that used to live in these files", () => {
    const caught = [
      'resolveManagedAccountId(provider.meta, "claude_official")?.trim()',
      "provider.meta?.providerType === PROVIDER_TYPES.XAI_OAUTH",
      'appId === "codebuddy" && provider.category === "official"',
      "const isOfficial = isOfficialCard(provider, appId);",
      'appId === "copilot" && !isCopilotByok(provider.settingsConfig)',
      'appId === "agy" && isOfficial && canSwitchAgyAccount()',
      "item.id === (accountId ?? data?.default_account_id)",
      'isOfficial && appHas(appId, "officialSubscription")',
    ];
    for (const line of caught) {
      expect(
        patterns.some(([, pattern]) => pattern.test(line)),
        line,
      ).toBe(true);
    }
    const allowed = [
      "const { identity, quotaSource } = useProviderCardInfo(appId, provider.id);",
      "provider.meta?.liveConfigManaged !== true",
      "const savedScript = provider.meta?.usage_script;",
      'cardAccount.binding === "explicit" && isSuccess',
      "data?.accounts.find((item) => item.id === accountId)",
    ];
    for (const line of allowed) {
      expect(
        patterns.some(([, pattern]) => pattern.test(line)),
        line,
      ).toBe(false);
    }
  });
});
