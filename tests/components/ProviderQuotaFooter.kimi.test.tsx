import { render, screen, waitFor } from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { ProviderQuotaFooter } from "@/components/quota/ProviderQuotaFooter";
import { kimiOAuthApi } from "@/lib/api/kimiOAuth";
import { server } from "../msw/server";
import { createTestQueryClient } from "../utils/testQueryClient";
import { quotaSource } from "../utils/quotaSource";
import {
  quotaViewScenario,
  sourceViewHandler,
  type QuotaViewScenarioName,
  type SourceViewCall,
} from "../utils/quotaView";

vi.mock("@/lib/api/kimiOAuth", () => ({
  kimiOAuthApi: { status: vi.fn() },
}));

/** 这个账号的额度查出来是哪份后端样本；返回对额度命令的调用 */
function quotaIs(scenario: QuotaViewScenarioName): SourceViewCall[] {
  const { handler, calls } = sourceViewHandler(() =>
    quotaViewScenario(scenario),
  );
  server.use(handler);
  return calls;
}

const account = {
  id: "kimi-official-b",
  name: "Kimi Official · Nick",
  authenticated: true,
  region: "mainland-cn" as const,
  expiresAt: null,
  error: null,
  nickname: "Nick",
  avatarUrl: null,
  primary: false,
};

/** Kimi 官方卡的额度区：登记表里 `kimi` 这一条经通用额度区画出来。 */
function renderFooter(name: string) {
  const client = createTestQueryClient();
  const invalidate = vi.spyOn(client, "invalidateQueries");
  render(
    <QueryClientProvider client={client}>
      <ProviderQuotaFooter
        appId="kimi"
        provider={{ id: account.id, name, settingsConfig: {} }}
        source={quotaSource({ kind: "kimi", accountId: account.id })}
      />
    </QueryClientProvider>,
  );
  return invalidate;
}

describe("Kimi official card quota", () => {
  let quotaCalls: SourceViewCall[] = [];
  beforeEach(() => {
    // 这个号在本机没有登录
    quotaCalls = quotaIs("notSignedIn");
    vi.mocked(kimiOAuthApi.status).mockResolvedValue({
      accounts: [account],
      currentAccountId: null,
      primaryHidden: false,
    });
  });

  it("reloads the card list once the account's nickname is known", async () => {
    const invalidate = renderFooter("Kimi Official (kimi-off)");
    await waitFor(() =>
      expect(invalidate).toHaveBeenCalledWith({
        queryKey: ["providers", "kimi"],
      }),
    );
  });

  it("leaves the list alone when the card already shows the nickname", async () => {
    const invalidate = renderFooter(account.name);
    await waitFor(() => expect(kimiOAuthApi.status).toHaveBeenCalled());
    expect(invalidate).not.toHaveBeenCalledWith({
      queryKey: ["providers", "kimi"],
    });
  });

  it("says the account has no subscription when the quota comes back empty", async () => {
    // 没订阅 Kimi Code 的号：额度接口返回空对象，查成功但一档都没有
    quotaIs("noTiers");
    renderFooter(account.name);
    expect(
      await screen.findByText("kimi.oauth.noSubscription"),
    ).toBeInTheDocument();
  });

  it("stays silent when the account has no login on this device", async () => {
    renderFooter(account.name);
    await waitFor(() =>
      expect(quotaCalls).toEqual([
        {
          key: { kind: "account", service: "kimi", accountId: account.id },
          trigger: "auto",
          readOnly: false,
        },
      ]),
    );
    expect(
      screen.queryByText("kimi.oauth.noSubscription"),
    ).not.toBeInTheDocument();
  });
});
