import { QueryClientProvider } from "@tanstack/react-query";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { ProviderCard } from "@/components/providers/ProviderCard";
import type { ManagedAuthStatus } from "@/lib/api";
import type { Provider } from "@/types";
import { createTestQueryClient } from "../utils/testQueryClient";
import { seedResolvedCard } from "../utils/quotaSource";
import { server } from "../msw/server";
import {
  quotaViewScenario,
  sourceViewHandler,
  type SourceViewCall,
} from "../utils/quotaView";

/** 对额度命令的调用：看它查的是哪个号 */
let quotaCalls: SourceViewCall[] = [];
beforeEach(() => {
  // 额度区是登记表里 `codebuddy` 这一条经通用额度区画的，模型取后端生成的样本
  const views = sourceViewHandler(() => quotaViewScenario("codebuddyPaid"));
  quotaCalls = views.calls;
  server.use(views.handler);
});

vi.mock("@/components/providers/ProviderCardActions", () => ({
  ProviderCardActions: (props: { onDuplicate?: () => void }) =>
    props.onDuplicate ? (
      <button onClick={props.onDuplicate}>duplicate-provider</button>
    ) : null,
}));
vi.mock("@/components/ProviderIcon", () => ({ ProviderIcon: () => null }));
vi.mock("@/components/UsageFooter", () => ({ default: () => null }));
vi.mock("@/lib/query/failover", () => ({
  useProviderHealth: () => ({ data: undefined }),
}));
// 卡片自己那条按卡片查的额度（多套餐展开用）：这里不查
vi.mock("@/lib/query/quotaView", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/query/quotaView")>()),
  useCardQuotaView: () => ({ data: undefined }),
}));

const card = (accountId: string): Provider => ({
  id: "codebuddy-official-1",
  name: "My CodeBuddy",
  category: "official",
  settingsConfig: {},
  meta: {
    authBinding: {
      source: "managed_account",
      authProvider: "codebuddy_oauth",
      accountId,
    },
  },
});

const status: ManagedAuthStatus = {
  provider: "codebuddy_oauth",
  authenticated: true,
  default_account_id: "1@www.codebuddy.cn",
  accounts: [
    {
      id: "1@www.codebuddy.cn",
      provider: "codebuddy_oauth",
      login: "alice",
      avatar_url: null,
      authenticated_at: 0,
      is_default: true,
      github_domain: "www.codebuddy.cn",
      requires_reauth: false,
    },
  ],
};

function renderCard(
  provider: Provider,
  onEdit = vi.fn(),
  onDuplicate?: (provider: Provider) => void,
) {
  const queryClient = createTestQueryClient();
  queryClient.setQueryData(["managed-auth-status", "codebuddy_oauth"], status);
  // 额度来源取后端对这张卡解析出的那份：官方登录卡的额度属于卡上绑定的 CodeBuddy 账号；
  // 模型卡没开用量脚本，不查
  seedResolvedCard(queryClient, "codebuddy", provider);
  return render(
    <QueryClientProvider client={queryClient}>
      <ProviderCard
        provider={provider}
        appId="codebuddy"
        isCurrent={false}
        presentation={{ chips: [], buttons: [] }}
        onEdit={onEdit}
        onDelete={vi.fn()}
        onConfigureUsage={vi.fn()}
        onOpenWebsite={vi.fn()}
        onDuplicate={onDuplicate}
      />
    </QueryClientProvider>,
  );
}

describe("ProviderCard CodeBuddy official sign-in", () => {
  it("shows the bound account, its site and its credits", async () => {
    renderCard(card("1@www.codebuddy.cn"));
    expect(screen.getByText("alice · 国内版")).toBeInTheDocument();
    // 卡片上没有档名一列：套餐名和剩余积分写成一句
    expect(await screen.findByText("专业版 150")).toBeInTheDocument();
    expect(quotaCalls.map((call) => call.key)).toEqual([
      {
        kind: "account",
        service: "codebuddy",
        accountId: "1@www.codebuddy.cn",
      },
    ]);
  });

  it("asks to choose again when the bound account was removed", async () => {
    const onEdit = vi.fn();
    const provider = card("9@www.codebuddy.ai");
    renderCard(provider, onEdit);
    expect(screen.getByText("账号已删除，请重新选择")).toBeInTheDocument();
    expect(screen.queryByText("专业版 150")).not.toBeInTheDocument();
    // 绑的号已经不在授权中心：不拿它去查
    expect(quotaCalls).toEqual([]);
    await userEvent.click(screen.getByRole("button", { name: "选择账号" }));
    expect(onEdit).toHaveBeenCalledWith(provider);
  });

  // The card ID is the models.json model id; a "-copy" key would be an
  // upstream model that does not exist and could not be renamed afterwards.
  it("does not offer Duplicate on official sign-in or model cards", () => {
    const onDuplicate = vi.fn();
    const { unmount } = renderCard(
      card("1@www.codebuddy.cn"),
      vi.fn(),
      onDuplicate,
    );
    expect(
      screen.queryByRole("button", { name: "duplicate-provider" }),
    ).not.toBeInTheDocument();
    unmount();

    renderCard(
      {
        id: "glm-4.6",
        name: "GLM 4.6",
        category: "custom",
        settingsConfig: { id: "glm-4.6", url: "https://example.com" },
      },
      vi.fn(),
      onDuplicate,
    );
    expect(
      screen.queryByRole("button", { name: "duplicate-provider" }),
    ).not.toBeInTheDocument();
    expect(onDuplicate).not.toHaveBeenCalled();
  });
});
