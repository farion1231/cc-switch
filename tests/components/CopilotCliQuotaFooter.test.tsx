import { QueryClientProvider } from "@tanstack/react-query";
import {
  fireEvent,
  render as rtlRender,
  screen,
  waitFor,
} from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";
import { ProviderQuotaFooter } from "@/components/quota/ProviderQuotaFooter";
import type { QuotaDisplay } from "@/lib/api/subscription";
import { providersQueryOptions } from "@/lib/query/queries";
import { server } from "../msw/server";
import { createTestQueryClient } from "../utils/testQueryClient";
import { quotaSource, resolvedQuotaSource } from "../utils/quotaSource";
import {
  quotaViewScenario,
  sourceViewHandler,
  type SourceViewCall,
} from "../utils/quotaView";
import type { Provider } from "@/types";

type CopilotCliDisplay = Extract<QuotaDisplay, { kind: "copilotCli" }>;

/** 对额度命令（`get_source_quota_view`）的调用 */
let quotaCalls: SourceViewCall[] = [];

const card: Provider = {
  id: "copilot-official",
  name: "Copilot",
  settingsConfig: {},
};

/** Copilot CLI 官方卡的额度区：登记表里 `copilotCli` 这一条（自定义渲染）。 */
function renderFooter(display: CopilotCliDisplay) {
  const queryClient = createTestQueryClient();
  const view = rtlRender(
    <QueryClientProvider client={queryClient}>
      <ProviderQuotaFooter
        appId="copilot"
        provider={card}
        source={quotaSource(display, 5)}
        isCurrent
      />
    </QueryClientProvider>,
  );
  return { queryClient, ...view };
}

describe("Copilot CLI official card quota", () => {
  beforeEach(() => {
    const views = sourceViewHandler(() => quotaViewScenario("copilotPro"));
    quotaCalls = views.calls;
    server.use(views.handler);
  });

  // 账号定下来之后按 Copilot 账号画：行来自后端的展示模型，和反代卡、授权中心的账号行
  // 读同一条缓存
  it("queries the account the backend resolved, at the backend's interval", async () => {
    const { queryClient } = renderFooter({
      kind: "copilotCli",
      accountId: "bound-1",
      cliLogin: null,
    });
    expect(await screen.findByText("quota.tierLeft")).toBeInTheDocument();
    expect(quotaCalls).toEqual([
      {
        key: { kind: "account", service: "copilot", accountId: "bound-1" },
        trigger: "auto",
        readOnly: false,
      },
    ]);
    const key = ["copilot", "quota", "bound-1"];
    expect(queryClient.getQueryData(key)).toEqual(
      quotaViewScenario("copilotPro"),
    );
    const query = queryClient.getQueryCache().find({ queryKey: key });
    const options = query?.observers[0]?.options as {
      refetchInterval?: (query: unknown) => number | false;
    };
    expect(options.refetchInterval?.(query)).toBe(5 * 60_000);
  });

  // 查哪个号、定不出时为什么，都是后端随额度来源给的：这里不再读卡上的绑定，也不自己去问
  // Copilot CLI 登着谁
  it("takes the account from the resolved source of the fixture cards", () => {
    const bound: Provider = {
      id: "copilot-cli-bound",
      name: "copilot-cli-bound",
      category: "official",
      settingsConfig: { env: { COPILOT_MODEL: "gpt-5" } },
      meta: {
        authBinding: {
          source: "managed_account",
          authProvider: "github_copilot",
          accountId: "gh-1",
        },
      },
    };
    const unbound: Provider = {
      id: "copilot-cli-unbound",
      name: "copilot-cli-unbound",
      category: "official",
      settingsConfig: { env: { COPILOT_MODEL: "gpt-5" } },
      meta: {
        usage_script: {
          enabled: true,
          language: "javascript",
          code: "",
          templateType: "custom",
        },
      },
    };
    expect(resolvedQuotaSource("copilot", bound)?.display).toEqual({
      kind: "copilotCli",
      accountId: "gh-1",
      cliLogin: null,
    });
    // CLI 登着的号在授权中心里：跟着它
    expect(
      resolvedQuotaSource("copilot", unbound, "signedIn")?.display,
    ).toEqual({ kind: "copilotCli", accountId: "gh-cli", cliLogin: null });
    // CLI 没登录：定不出账号，也没有用户名
    expect(resolvedQuotaSource("copilot", unbound)?.display).toEqual({
      kind: "copilotCli",
      accountId: null,
      cliLogin: null,
    });
  });

  it("explains when the signed-in account is not in the Auth Center", () => {
    renderFooter({ kind: "copilotCli", accountId: null, cliLogin: "octo" });
    expect(quotaCalls).toHaveLength(0);
    expect(document.body.textContent).toContain("quota.failed");
    expect(document.body.textContent).toContain(
      "copilot.quota.accountNotInAuthCenter",
    );
  });

  it("explains when Copilot CLI is not signed in", () => {
    renderFooter({ kind: "copilotCli", accountId: null, cliLogin: null });
    expect(quotaCalls).toHaveLength(0);
    expect(screen.getByText(/quota\.failed/)).toBeTruthy();
    expect(document.body.textContent).toContain("copilot.quota.notSignedIn");
  });

  // 定不出账号时 ↻ 重读的是 CLI 的登录：让后端重新解析这个应用下各卡的身份和额度来源
  // （它们随供应商列表一起下发）
  it("re-resolves the provider cards when the refresh button is pressed", async () => {
    const { queryClient } = renderFooter({
      kind: "copilotCli",
      accountId: null,
      cliLogin: null,
    });
    const { queryKey } = providersQueryOptions("copilot");
    queryClient.setQueryData(queryKey, {
      providers: {},
      currentProviderId: "",
      cards: {},
    });
    expect(queryClient.getQueryState(queryKey)?.isInvalidated).toBe(false);

    fireEvent.click(screen.getByRole("button"));
    await waitFor(() =>
      expect(queryClient.getQueryState(queryKey)?.isInvalidated).toBe(true),
    );
  });
});
