import { QueryClientProvider } from "@tanstack/react-query";
import { render, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { AccountQuota } from "@/components/settings/auth/AccountQuota";
import type { ClaudeAccountPlan } from "@/types/subscription";
import { server } from "../msw/server";
import { createTestQueryClient } from "../utils/testQueryClient";
import { quotaViewScenario, sourceViewHandler } from "../utils/quotaView";

const statusKey = ["managed-auth-status", "claude_official"];

/** 授权中心里这个 Claude 账号的额度行；`plan` 是这次额度查询顺带读到的套餐 */
function setup(
  stored: { plan?: string; rate_limit_tier?: string },
  plan: ClaudeAccountPlan | null,
) {
  const { handler, calls } = sourceViewHandler(
    () => quotaViewScenario("claudeTiers"),
    () => plan,
  );
  server.use(handler);
  const client = createTestQueryClient();
  client.setQueryData(statusKey, {
    provider: "claude_official",
    authenticated: true,
    default_account_id: null,
    accounts: [{ id: "acc:org", login: "me@example.com", ...stored }],
  });
  const invalidate = vi.spyOn(client, "invalidateQueries");
  render(
    <QueryClientProvider client={client}>
      <AccountQuota service="claude" accountId="acc:org" login="me" />
    </QueryClientProvider>,
  );
  const queried = () =>
    waitFor(() =>
      expect(
        client.getQueryData(["claude_official", "quota", "acc:org"]),
      ).toEqual(quotaViewScenario("claudeTiers")),
    );
  return { invalidate, queried, calls };
}

// 查额度时后端顺手把凭据里的套餐记进了账号：和账号列表里的不一样（升级 / 降级过）时重新拉
// 列表，卡片副标题和授权中心显示的套餐跟着变
describe("a Claude account's quota query", () => {
  it("refreshes the account list when the plan changed", async () => {
    const { invalidate, queried, calls } = setup(
      { plan: "pro" },
      { subscriptionType: "max", rateLimitTier: "default_claude_max_20x" },
    );
    await queried();
    expect(invalidate).toHaveBeenCalledWith({ queryKey: statusKey });
    expect(calls[0].key).toEqual({
      kind: "account",
      service: "claude",
      accountId: "acc:org",
    });
  });

  it("leaves the list alone when the plan is the same or unknown", async () => {
    const same = setup(
      { plan: "max", rate_limit_tier: "default_claude_max_20x" },
      { subscriptionType: "max", rateLimitTier: "default_claude_max_20x" },
    );
    await same.queried();
    expect(same.invalidate).not.toHaveBeenCalled();

    const unknown = setup({ plan: "pro" }, null);
    await unknown.queried();
    expect(unknown.invalidate).not.toHaveBeenCalled();
  });
});
