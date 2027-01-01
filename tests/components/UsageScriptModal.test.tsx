import type { ReactNode } from "react";
import { fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { QueryClientProvider } from "@tanstack/react-query";
import UsageScriptModal from "@/components/UsageScriptModal";
import * as copilot from "@/lib/api/copilot";
import { providerUsageKeys } from "@/lib/query/usage";
import type { Provider, UsageScript } from "@/types";
import { createTestQueryClient } from "../utils/testQueryClient";

vi.mock("@/components/common/FullScreenPanel", () => ({
  FullScreenPanel: ({
    isOpen,
    children,
    footer,
  }: {
    isOpen: boolean;
    children: ReactNode;
    footer?: ReactNode;
  }) =>
    isOpen ? (
      <div>
        <div>{children}</div>
        <div>{footer}</div>
      </div>
    ) : null,
}));

vi.mock("@/components/JsonEditor", () => ({
  default: ({ value }: { value: string }) => (
    <textarea data-testid="usage-script-code" value={value} readOnly />
  ),
}));

const provider: Provider = {
  id: "sub2api-site",
  name: "Example Sub2API",
  settingsConfig: {
    env: {
      ANTHROPIC_BASE_URL: "https://api.example.com",
      ANTHROPIC_AUTH_TOKEN: "sk-test",
    },
  },
  meta: {
    usage_script: {
      enabled: true,
      language: "javascript",
      code: "({ request: { url: '' }, extractor: function () { return {}; } })",
    },
  },
};

function renderModal(
  onSave: (script: UsageScript) => void,
  usageScript?: UsageScript,
) {
  const client = createTestQueryClient();
  render(
    <QueryClientProvider client={client}>
      <UsageScriptModal
        provider={
          usageScript
            ? { ...provider, meta: { usage_script: usageScript } }
            : provider
        }
        appId="claude"
        isOpen
        onClose={() => {}}
        onSave={onSave}
      />
    </QueryClientProvider>,
  );
}

describe("UsageScriptModal Sub2API template", () => {
  it.each(["qoder"] as const)(
    "reads %s credentials from its native provider",
    async (appId) => {
      const client = createTestQueryClient();
      render(
        <QueryClientProvider client={client}>
          <UsageScriptModal
            provider={{
              ...provider,
              settingsConfig: {
                baseUrl: "https://native.example/v1",
                apiKey: "native-key",
              },
            }}
            appId={appId}
            isOpen
            onClose={() => {}}
            onSave={vi.fn()}
          />
        </QueryClientProvider>,
      );
      await userEvent.click(
        screen.getByRole("button", { name: "usageScript.templateCustom" }),
      );
      expect(screen.getByText("https://native.example/v1")).toBeInTheDocument();
      await userEvent.click(
        screen.getByRole("button", { name: "apiKeyInput.show" }),
      );
      expect(screen.getByText("native-key")).toBeInTheDocument();
    },
  );
  it("fills the /v1/usage script and saves it as the sub2api template", async () => {
    const onSave = vi.fn();
    renderModal(onSave);

    await userEvent.click(
      screen.getByRole("button", { name: "usageScript.templateSub2API" }),
    );

    const code = (
      screen.getByTestId("usage-script-code") as HTMLTextAreaElement
    ).value;
    expect(code).toContain('+ "/v1/usage"');
    expect(code).toContain("Bearer {{apiKey}}");
    // 与通用模板一样只用 API Key 和地址，不显示访问令牌、用户 ID
    expect(screen.getByLabelText(/API Key/)).toBeInTheDocument();
    expect(
      screen.queryByLabelText("usageScript.accessToken"),
    ).not.toBeInTheDocument();

    await userEvent.click(
      screen.getByRole("button", { name: "usageScript.saveConfig" }),
    );
    expect(onSave).toHaveBeenCalledWith(
      expect.objectContaining({ templateType: "sub2api", code }),
    );
  });

  it("reopens a script saved with the sub2api template as that template", async () => {
    const onSave = vi.fn();
    renderModal(onSave, {
      ...provider.meta!.usage_script!,
      templateType: "sub2api",
    });

    await userEvent.click(
      screen.getByRole("button", { name: "usageScript.saveConfig" }),
    );
    expect(onSave).toHaveBeenCalledWith(
      expect.objectContaining({ templateType: "sub2api" }),
    );
  });
});

describe("UsageScriptModal official subscription hint", () => {
  // agy 的额度靠它自己的 /usage 命令查，不读登录凭据
  it("explains Antigravity's quota check instead of reading OAuth credentials", () => {
    const client = createTestQueryClient();
    render(
      <QueryClientProvider client={client}>
        <UsageScriptModal
          provider={{
            id: "agy-official",
            name: "Google Official",
            category: "official",
            settingsConfig: { env: {}, config: {} },
            meta: {
              usage_script: {
                enabled: true,
                language: "javascript",
                code: "",
                templateType: "official_subscription",
              },
            },
          }}
          appId="agy"
          isOpen
          onClose={() => {}}
          onSave={vi.fn()}
        />
      </QueryClientProvider>,
    );
    expect(
      screen.getByText("usageScript.officialSubscriptionHintAgy"),
    ).toBeInTheDocument();
    expect(
      screen.queryByText("usageScript.officialSubscriptionHint"),
    ).not.toBeInTheDocument();
  });
});

describe("UsageScriptModal Antigravity official autoQueryInterval default", () => {
  const agyOfficialBase: Provider = {
    id: "agy-official",
    name: "Antigravity",
    category: "official",
    settingsConfig: { env: {}, config: {} },
  };

  function renderAgyModal(
    providerOverride: Provider,
    onSave: (script: UsageScript) => void,
  ) {
    const client = createTestQueryClient();
    return render(
      <QueryClientProvider client={client}>
        <UsageScriptModal
          provider={providerOverride}
          appId="agy"
          isOpen
          onClose={() => {}}
          onSave={onSave}
        />
      </QueryClientProvider>,
    );
  }

  it("defaults autoQueryInterval to 0 when an agy official card has no saved usage_script", async () => {
    const onSave = vi.fn();
    renderAgyModal(agyOfficialBase, onSave);

    const intervalInput = screen.getByLabelText(
      "usageScript.autoIntervalMinutes",
    ) as HTMLInputElement;
    expect(intervalInput).toHaveValue(0);

    await userEvent.click(
      screen.getByRole("button", { name: "usageScript.saveConfig" }),
    );
    expect(onSave).toHaveBeenCalledWith(
      expect.objectContaining({
        enabled: true,
        templateType: "official_subscription",
        autoQueryInterval: 0,
      }),
    );
  });

  it("defaults autoQueryInterval to 0 when saved agy official_subscription script omits it", async () => {
    const onSave = vi.fn();
    renderAgyModal(
      {
        ...agyOfficialBase,
        meta: {
          usage_script: {
            enabled: true,
            language: "javascript",
            code: "",
            templateType: "official_subscription",
          },
        },
      },
      onSave,
    );

    const intervalInput = screen.getByLabelText(
      "usageScript.autoIntervalMinutes",
    ) as HTMLInputElement;
    expect(intervalInput).toHaveValue(0);

    await userEvent.click(
      screen.getByRole("button", { name: "usageScript.saveConfig" }),
    );
    expect(onSave).toHaveBeenCalledWith(
      expect.objectContaining({
        enabled: true,
        templateType: "official_subscription",
        autoQueryInterval: 0,
      }),
    );
  });

  it("resets incompatible saved scripts on agy official cards with autoQueryInterval 0", async () => {
    const onSave = vi.fn();
    renderAgyModal(
      {
        ...agyOfficialBase,
        meta: {
          usage_script: {
            enabled: true,
            language: "javascript",
            code: "({ request: { url: '' }, extractor: function () { return {}; } })",
            templateType: "general",
          },
        },
      },
      onSave,
    );

    const intervalInput = screen.getByLabelText(
      "usageScript.autoIntervalMinutes",
    ) as HTMLInputElement;
    expect(intervalInput).toHaveValue(0);

    await userEvent.click(
      screen.getByRole("button", { name: "usageScript.saveConfig" }),
    );
    expect(onSave).toHaveBeenCalledWith(
      expect.objectContaining({
        enabled: true,
        templateType: "official_subscription",
        autoQueryInterval: 0,
      }),
    );
  });

  it("preserves explicit positive autoQueryInterval and legacy autoIntervalMinutes on agy official cards", async () => {
    const onSavePrimary = vi.fn();
    const first = renderAgyModal(
      {
        ...agyOfficialBase,
        meta: {
          usage_script: {
            enabled: true,
            language: "javascript",
            code: "",
            templateType: "official_subscription",
            autoQueryInterval: 15,
          },
        },
      },
      onSavePrimary,
    );

    expect(
      screen.getByLabelText("usageScript.autoIntervalMinutes"),
    ).toHaveValue(15);
    await userEvent.click(
      screen.getByRole("button", { name: "usageScript.saveConfig" }),
    );
    expect(onSavePrimary).toHaveBeenCalledWith(
      expect.objectContaining({
        templateType: "official_subscription",
        autoQueryInterval: 15,
      }),
    );
    first.unmount();

    const onSaveAlias = vi.fn();
    renderAgyModal(
      {
        ...agyOfficialBase,
        meta: {
          usage_script: {
            enabled: true,
            language: "javascript",
            code: "",
            templateType: "official_subscription",
            autoIntervalMinutes: 12,
          },
        },
      },
      onSaveAlias,
    );

    expect(
      screen.getByLabelText("usageScript.autoIntervalMinutes"),
    ).toHaveValue(12);
    await userEvent.click(
      screen.getByRole("button", { name: "usageScript.saveConfig" }),
    );
    expect(onSaveAlias).toHaveBeenCalledWith(
      expect.objectContaining({
        templateType: "official_subscription",
        autoQueryInterval: 12,
      }),
    );
  });

  it("keeps default autoQueryInterval 5 for non-official third-party agy cards", async () => {
    const onSave = vi.fn();
    renderAgyModal(
      {
        id: "agy-relay",
        name: "Relay",
        settingsConfig: {
          env: {
            GEMINI_API_KEY: "sk-relay",
            GOOGLE_GEMINI_BASE_URL: "https://relay.example.com",
          },
        },
        meta: {
          usage_script: {
            enabled: true,
            language: "javascript",
            code: "({ request: { url: '' }, extractor: function () { return {}; } })",
            templateType: "general",
          },
        },
      },
      onSave,
    );

    expect(
      screen.getByLabelText("usageScript.autoIntervalMinutes"),
    ).toHaveValue(5);
    await userEvent.click(
      screen.getByRole("button", { name: "usageScript.saveConfig" }),
    );
    expect(onSave).toHaveBeenCalledWith(
      expect.objectContaining({
        templateType: "general",
        autoQueryInterval: 5,
      }),
    );
  });

  it("normalizes cleared or unblurred interval and timeout inputs to valid integers when Save is clicked directly without blur", async () => {
    const onSaveCleared = vi.fn();
    const first = renderAgyModal(
      {
        ...agyOfficialBase,
        meta: {
          usage_script: {
            enabled: true,
            language: "javascript",
            code: "",
            templateType: "official_subscription",
            autoQueryInterval: 10,
            timeout: 25,
          },
        },
      },
      onSaveCleared,
    );

    const intervalInput = screen.getByLabelText(
      "usageScript.autoIntervalMinutes",
    ) as HTMLInputElement;
    const timeoutInput = screen.getByLabelText(
      "usageScript.timeoutSeconds",
    ) as HTMLInputElement;
    expect(intervalInput).toHaveValue(10);
    expect(timeoutInput).toHaveValue(25);

    // Clear without blurring (mirrors macOS WKWebView clicking a <button> from a focused <input>)
    fireEvent.change(intervalInput, { target: { value: "" } });
    fireEvent.change(timeoutInput, { target: { value: "" } });
    fireEvent.click(
      screen.getByRole("button", { name: "usageScript.saveConfig" }),
    );
    expect(onSaveCleared).toHaveBeenCalledWith(
      expect.objectContaining({
        templateType: "official_subscription",
        autoQueryInterval: 0,
        timeout: 10,
      }),
    );
    first.unmount();

    const onSaveOutOfRange = vi.fn();
    const second = renderAgyModal(agyOfficialBase, onSaveOutOfRange);
    const secondInput = screen.getByLabelText(
      "usageScript.autoIntervalMinutes",
    ) as HTMLInputElement;
    const secondTimeout = screen.getByLabelText(
      "usageScript.timeoutSeconds",
    ) as HTMLInputElement;
    fireEvent.change(secondInput, { target: { value: "2000" } });
    fireEvent.change(secondTimeout, { target: { value: "-5" } });
    fireEvent.click(
      screen.getByRole("button", { name: "usageScript.saveConfig" }),
    );
    expect(onSaveOutOfRange).toHaveBeenCalledWith(
      expect.objectContaining({
        templateType: "official_subscription",
        autoQueryInterval: 1440,
        timeout: 10,
      }),
    );
    second.unmount();

    const onSaveDecimal = vi.fn();
    const third = renderAgyModal(agyOfficialBase, onSaveDecimal);
    fireEvent.change(screen.getByLabelText("usageScript.autoIntervalMinutes"), {
      target: { value: "7.8" },
    });
    fireEvent.change(screen.getByLabelText("usageScript.timeoutSeconds"), {
      target: { value: "12.9" },
    });
    fireEvent.click(
      screen.getByRole("button", { name: "usageScript.saveConfig" }),
    );
    expect(onSaveDecimal).toHaveBeenCalledWith(
      expect.objectContaining({
        templateType: "official_subscription",
        autoQueryInterval: 7,
        timeout: 12,
      }),
    );
    third.unmount();

    // Clearing a legacy autoIntervalMinutes script without blur must save 0, not "" or stale 12
    const onSaveLegacyCleared = vi.fn();
    renderAgyModal(
      {
        ...agyOfficialBase,
        meta: {
          usage_script: {
            enabled: true,
            language: "javascript",
            code: "",
            templateType: "official_subscription",
            autoIntervalMinutes: 12,
          },
        },
      },
      onSaveLegacyCleared,
    );
    const legacyInput = screen.getByLabelText(
      "usageScript.autoIntervalMinutes",
    ) as HTMLInputElement;
    expect(legacyInput).toHaveValue(12);
    fireEvent.change(legacyInput, { target: { value: "" } });
    fireEvent.click(
      screen.getByRole("button", { name: "usageScript.saveConfig" }),
    );
    expect(onSaveLegacyCleared).toHaveBeenCalledWith(
      expect.objectContaining({
        templateType: "official_subscription",
        autoQueryInterval: 0,
      }),
    );
  });

  it("supports switching an agy official card interval 0 -> positive -> 0 and saves exact integer payloads", async () => {
    const onSavePositive = vi.fn();
    const first = renderAgyModal(agyOfficialBase, onSavePositive);

    const input = screen.getByLabelText(
      "usageScript.autoIntervalMinutes",
    ) as HTMLInputElement;
    expect(input).toHaveValue(0);

    await userEvent.clear(input);
    await userEvent.type(input, "15");
    await userEvent.click(
      screen.getByRole("button", { name: "usageScript.saveConfig" }),
    );
    expect(onSavePositive).toHaveBeenCalledWith(
      expect.objectContaining({
        templateType: "official_subscription",
        autoQueryInterval: 15,
      }),
    );
    first.unmount();

    const onSaveDisabled = vi.fn();
    renderAgyModal(
      {
        ...agyOfficialBase,
        meta: {
          usage_script: onSavePositive.mock.calls[0][0],
        },
      },
      onSaveDisabled,
    );

    const reopenedInput = screen.getByLabelText(
      "usageScript.autoIntervalMinutes",
    ) as HTMLInputElement;
    expect(reopenedInput).toHaveValue(15);

    await userEvent.clear(reopenedInput);
    await userEvent.type(reopenedInput, "0");
    await userEvent.click(
      screen.getByRole("button", { name: "usageScript.saveConfig" }),
    );
    expect(onSaveDisabled).toHaveBeenCalledWith(
      expect.objectContaining({
        templateType: "official_subscription",
        autoQueryInterval: 0,
      }),
    );
  });
});

describe("UsageScriptModal Claude official card bound to an account", () => {
  // 卡片和托盘在没保存开关时默认查这个号的额度，配置页也要显示为已开
  it("shows usage enabled by default when nothing was saved", async () => {
    const onSave = vi.fn();
    const client = createTestQueryClient();
    render(
      <QueryClientProvider client={client}>
        <UsageScriptModal
          provider={{
            id: "claude-bound",
            name: "Claude Official",
            category: "official",
            settingsConfig: { env: {} },
            meta: {
              authBinding: {
                source: "managed_account",
                authProvider: "claude_official",
                accountId: "acct-1",
              },
            },
          }}
          appId="claude"
          isOpen
          onClose={() => {}}
          onSave={onSave}
        />
      </QueryClientProvider>,
    );

    await userEvent.click(
      screen.getByRole("button", { name: "usageScript.saveConfig" }),
    );
    expect(onSave).toHaveBeenCalledWith(
      expect.objectContaining({
        enabled: true,
        templateType: "official_subscription",
      }),
    );
  });
});

describe("UsageScriptModal Grok official card bound to an xAI account", () => {
  const grokProvider: Provider = {
    id: "grok-bound",
    name: "Grok Official",
    category: "official",
    settingsConfig: {},
    meta: {
      authBinding: {
        source: "managed_account",
        authProvider: "xai_oauth",
        accountId: "xai-acct-1",
      },
    },
  };

  // 卡片和托盘在没保存开关时默认查这个号的额度，配置页也要显示为已开
  it("shows usage enabled by default when nothing was saved", async () => {
    const onSave = vi.fn();
    const client = createTestQueryClient();
    render(
      <QueryClientProvider client={client}>
        <UsageScriptModal
          provider={grokProvider}
          appId="grokbuild"
          isOpen
          onClose={() => {}}
          onSave={onSave}
        />
      </QueryClientProvider>,
    );

    await userEvent.click(
      screen.getByRole("button", { name: "usageScript.saveConfig" }),
    );
    expect(onSave).toHaveBeenCalledWith(
      expect.objectContaining({
        enabled: true,
        templateType: "official_subscription",
      }),
    );
  });

  // 测试要查绑定的 xAI 账号，不能去读 ~/.grok/auth.json 当前登录的号
  it("tests the bound xAI account's quota and caches it under that account", async () => {
    const { subscriptionApi } = await import("@/lib/api/subscription");
    const quota = {
      tool: "grokbuild",
      credentialStatus: "valid",
      credentialMessage: null,
      success: true,
      tiers: [{ name: "weekly", utilization: 42, resetsAt: null }],
      extraUsage: null,
      error: null,
      queriedAt: 1,
    } as unknown as Awaited<ReturnType<typeof subscriptionApi.getQuota>>;
    const getXaiOauthQuota = vi
      .spyOn(subscriptionApi, "getXaiOauthQuota")
      .mockResolvedValue(quota);
    const getQuota = vi
      .spyOn(subscriptionApi, "getQuota")
      .mockResolvedValue(quota);

    try {
      const client = createTestQueryClient();
      render(
        <QueryClientProvider client={client}>
          <UsageScriptModal
            provider={grokProvider}
            appId="grokbuild"
            isOpen
            onClose={() => {}}
            onSave={() => {}}
          />
        </QueryClientProvider>,
      );

      await userEvent.click(
        screen.getByRole("button", { name: "usageScript.testScript" }),
      );

      expect(getXaiOauthQuota).toHaveBeenCalledWith("xai-acct-1");
      expect(getQuota).not.toHaveBeenCalled();
      expect(client.getQueryData(["xai_oauth", "quota", "xai-acct-1"])).toBe(
        quota,
      );
      expect(
        client.getQueryData(["subscription", "quota", "grokbuild"]),
      ).toBeUndefined();
    } finally {
      getXaiOauthQuota.mockRestore();
      getQuota.mockRestore();
    }
  });
});

describe("UsageScriptModal Copilot quota", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it.each(["bound", "default", "cli"] as const)(
    "caches the tested quota for the %s account",
    async (account) => {
      const appId = account === "cli" ? "copilot" : "claude";
      const premium = {
        entitlement: 100,
        remaining: 75,
        percent_remaining: 75,
        unlimited: false,
      };
      const unlimited = { ...premium, unlimited: true };
      const usage = {
        copilot_plan: "individual_pro",
        quota_reset_date: "2026-12-01",
        quota_snapshots: {
          premium_interactions: premium,
          completions: unlimited,
          chat: unlimited,
        },
      };
      vi.spyOn(copilot, "copilotCliSignedInAccount").mockResolvedValue({
        login: "octocat",
        githubDomain: "github.com",
        accountId: "cli",
      });
      vi.spyOn(copilot, "copilotGetUsage").mockResolvedValue(usage);
      vi.spyOn(copilot, "copilotGetUsageForAccount").mockResolvedValue(usage);

      const client = createTestQueryClient();
      render(
        <QueryClientProvider client={client}>
          <UsageScriptModal
            provider={{
              ...provider,
              settingsConfig: {
                env: { ANTHROPIC_BASE_URL: "https://api.githubcopilot.com" },
              },
              meta: {
                ...provider.meta,
                providerType: "github_copilot",
                githubAccountId: account === "bound" ? account : undefined,
              },
            }}
            appId={appId}
            isOpen
            onClose={vi.fn()}
            onSave={vi.fn()}
          />
        </QueryClientProvider>,
      );
      await userEvent.click(
        screen.getByRole("button", { name: "usageScript.testScript" }),
      );

      if (account === "default") {
        expect(copilot.copilotGetUsage).toHaveBeenCalledOnce();
      } else {
        expect(copilot.copilotGetUsageForAccount).toHaveBeenCalledWith(account);
      }
      expect(client.getQueryData(["copilot", "quota", account])).toMatchObject({
        plan: "Pro+",
        resetDate: usage.quota_reset_date,
        tiers: [{ name: "premium", utilization: 25, remaining: 75 }],
      });
      expect(
        client.getQueryData(providerUsageKeys.script(provider.id, appId)),
      ).toBeUndefined();
    },
  );
});

/**
 * Oh My Pi has its own `AppId` ("omp"), so it never matched the `pi` branch
 * and both built-in tests reported "API key is empty" on an omp card. The
 * provider key and base URL must reach the balance API like they do for Pi.
 */
describe("UsageScriptModal Oh My Pi credentials", () => {
  afterEach(() => {
    vi.doUnmock("@/lib/api/subscription");
  });
  it("passes the omp provider's key, base URL and proxy to the balance test", async () => {
    const balance = { success: true, data: [{ remaining: 12, unit: "USD" }] };
    const getBalance = vi.fn().mockResolvedValue(balance);
    vi.doMock("@/lib/api/subscription", () => ({
      subscriptionApi: { getBalance },
    }));
    const { default: Modal } = await import("@/components/UsageScriptModal");
    const client = createTestQueryClient();
    render(
      <QueryClientProvider client={client}>
        <Modal
          provider={{
            id: "cc-switch-demo",
            name: "Demo",
            // A base URL the balance template recognises, so the test reaches
            // `getBalance` instead of stopping at the template picker.
            settingsConfig: {
              baseUrl: "https://api.deepseek.com/v1",
              apiKey: "sk-omp",
              api: "openai-completions",
            },
            meta: { proxyUrl: "socks5://127.0.0.1:1080" },
          }}
          appId="omp"
          isOpen
          onClose={() => {}}
          onSave={() => {}}
        />
      </QueryClientProvider>,
    );

    // The usage query is off by default; enabling it asks for confirmation once.
    await userEvent.click(screen.getByRole("switch"));
    await userEvent.click(
      screen.getByRole("button", { name: "confirm.usage.confirm" }),
    );
    await userEvent.click(
      screen.getByRole("button", { name: "usageScript.testScript" }),
    );

    expect(getBalance).toHaveBeenCalledWith(
      "https://api.deepseek.com/v1",
      "sk-omp",
      "socks5://127.0.0.1:1080",
    );
    expect(
      client.getQueryData(providerUsageKeys.script("cc-switch-demo", "omp")),
    ).toEqual(balance);
  });
});

describe("UsageScriptModal MiniMax pay-as-you-go", () => {
  function renderMinimax(apiKey: string) {
    const getBalance = vi.fn().mockResolvedValue({ success: true, data: [] });
    const getCodingPlanQuota = vi
      .fn()
      .mockResolvedValue({ success: false, tiers: [] });
    vi.doMock("@/lib/api/subscription", () => ({
      subscriptionApi: { getBalance, getCodingPlanQuota },
    }));
    const onSave = vi.fn();
    render(
      <QueryClientProvider client={createTestQueryClient()}>
        <UsageScriptModal
          provider={{
            id: "minimax",
            name: "MiniMax",
            settingsConfig: {
              env: {
                ANTHROPIC_BASE_URL: "https://api.minimax.io/anthropic",
                ANTHROPIC_AUTH_TOKEN: apiKey,
              },
            },
            meta: {
              usage_script: {
                enabled: true,
                language: "javascript",
                code: "",
                templateType: "token_plan",
                codingPlanProvider: "minimax",
              },
            },
          }}
          appId="claude"
          isOpen
          onClose={() => {}}
          onSave={onSave}
        />
      </QueryClientProvider>,
    );
    return { getBalance, getCodingPlanQuota, onSave };
  }
  const clickTest = () =>
    userEvent.click(
      screen.getByRole("button", { name: "usageScript.testScript" }),
    );

  it("tests and saves the Admin Key instead of the plan quota", async () => {
    const { getBalance, getCodingPlanQuota, onSave } =
      renderMinimax("sk-api-test");

    // Nothing to query until the Admin Key is filled in.
    await clickTest();
    expect(getBalance).not.toHaveBeenCalled();

    await userEvent.type(screen.getByLabelText(/^Admin Key/), "admin-test");
    await clickTest();
    expect(getBalance).toHaveBeenCalledWith(
      "https://api.minimax.io/anthropic",
      "admin-test",
      undefined,
    );
    expect(getCodingPlanQuota).not.toHaveBeenCalled();

    // Switching to the balance template keeps the key.
    await userEvent.click(
      screen.getByRole("button", { name: "usageScript.templateBalance" }),
    );
    expect(screen.getByLabelText(/^Admin Key/)).toHaveValue("admin-test");
    await userEvent.click(
      screen.getByRole("button", { name: "usageScript.saveConfig" }),
    );
    expect(onSave).toHaveBeenCalledWith(
      expect.objectContaining({
        templateType: "balance",
        accessToken: "admin-test",
      }),
    );
  });

  it("keeps querying the plan quota for plan keys", async () => {
    const { getBalance, getCodingPlanQuota } = renderMinimax("sk-cp-test");

    expect(screen.queryByLabelText(/^Admin Key/)).not.toBeInTheDocument();
    await clickTest();
    expect(getCodingPlanQuota).toHaveBeenCalled();
    expect(getBalance).not.toHaveBeenCalled();
  });
});

describe("UsageScriptModal DeepSeek Harness credentials", () => {
  const dshProvider: Provider = {
    id: "deepseek-dsh",
    name: "DeepSeek",
    settingsConfig: {
      api: "openai-completions",
      options: {
        baseURL: "https://api.deepseek.com/v1/",
        apiKey: "sk-test-dsh",
      },
      models: {},
    },
    meta: {
      usage_script: {
        enabled: true,
        language: "javascript",
        code: "",
      },
    },
  };

  function renderDshModal(provider = dshProvider) {
    const client = createTestQueryClient();
    render(
      <QueryClientProvider client={client}>
        <UsageScriptModal
          provider={provider}
          appId="dsh"
          isOpen
          onClose={() => {}}
          onSave={() => {}}
        />
      </QueryClientProvider>,
    );
  }

  const catalog = {
    ...dshProvider,
    id: "deepseek",
    settingsConfig: {
      kind: "dsh-catalog",
      profile: {
        baseURL: "https://api.deepseek.com/v1/",
        apiKeyEnv: "DSH_FIXTURE",
      },
    },
  };

  it("tests catalog balance by ID and displays only the DSH reference", async () => {
    const { subscriptionApi } = await import("@/lib/api/subscription");
    const balance = vi
      .spyOn(subscriptionApi, "getBalance")
      .mockResolvedValue({ success: true, data: [] });
    try {
      renderDshModal({
        ...catalog,
        meta: { ...catalog.meta, proxyUrl: "http://127.0.0.1:8899" },
      });
      expect(screen.getByText("usageScript.balanceHint")).toBeInTheDocument();
      await userEvent.click(
        screen.getByRole("button", { name: "usageScript.testScript" }),
      );
      expect(balance).toHaveBeenCalledWith(
        "https://api.deepseek.com/v1",
        "",
        "http://127.0.0.1:8899",
        "deepseek",
      );
      await userEvent.click(
        screen.getByRole("button", { name: "usageScript.templateCustom" }),
      );
      expect(screen.getByText("DSH · DSH_FIXTURE")).toBeInTheDocument();
      expect(
        screen.queryByRole("button", { name: "apiKeyInput.show" }),
      ).not.toBeInTheDocument();
    } finally {
      balance.mockRestore();
    }
  });

  it.each(["balance", "token_plan"] as const)(
    "uses MiniMax Admin Key for DSH %s",
    async (templateType) => {
      const { subscriptionApi } = await import("@/lib/api/subscription");
      const balance = vi
        .spyOn(subscriptionApi, "getBalance")
        .mockResolvedValue({ success: true, data: [] });
      const plan = vi
        .spyOn(subscriptionApi, "getCodingPlanQuota")
        .mockResolvedValue(null);
      try {
        const baseURL = "https://api.minimax.io/anthropic";
        renderDshModal({
          ...catalog,
          id: "minimax",
          settingsConfig: {
            kind: "dsh-catalog",
            profile: { baseURL, apiKeyEnv: "DSH_FIXTURE" },
          },
          meta: {
            usage_script: {
              ...catalog.meta!.usage_script!,
              templateType,
              codingPlanProvider: "minimax",
            },
          },
        });
        await userEvent.type(screen.getByLabelText(/^Admin Key/), "admin-test");
        await userEvent.click(
          screen.getByRole("button", { name: "usageScript.testScript" }),
        );
        expect(balance).toHaveBeenCalledWith(baseURL, "admin-test", undefined);
        expect(plan).toHaveBeenCalledTimes(templateType === "balance" ? 0 : 1);
        if (templateType === "token_plan") {
          plan.mockResolvedValueOnce({
            tool: "minimax",
            credentialStatus: "valid",
            credentialMessage: null,
            success: true,
            tiers: [],
            extraUsage: null,
            error: null,
            queriedAt: null,
          });
          await userEvent.click(
            screen.getByRole("button", { name: "usageScript.testScript" }),
          );
          expect(plan).toHaveBeenCalledTimes(2);
          expect(balance).toHaveBeenCalledTimes(1);
        }
      } finally {
        plan.mockRestore();
        balance.mockRestore();
      }
    },
  );

  it.each([
    ["kimi", "https://api.kimi.com/coding", undefined],
    ["zenmux", "", "zenmux"],
  ] as const)("tests the %s plan by DSH provider ID", async (id, url, plan) => {
    const { subscriptionApi } = await import("@/lib/api/subscription");
    const quota = vi
      .spyOn(subscriptionApi, "getCodingPlanQuota")
      .mockResolvedValue({
        tool: id,
        credentialStatus: "valid",
        credentialMessage: null,
        success: true,
        tiers: [],
        extraUsage: null,
        error: null,
        queriedAt: null,
      });
    try {
      renderDshModal({
        ...catalog,
        settingsConfig: {
          kind: "dsh-catalog",
          profile: {
            baseURL: url || "https://zenmux.ai/api/v1",
            apiKeyEnv: "DSH_FIXTURE",
          },
        },
        meta: {
          usage_script: {
            ...catalog.meta!.usage_script!,
            templateType: "token_plan",
            codingPlanProvider: id,
          },
        },
      });
      await userEvent.click(
        screen.getByRole("button", { name: "usageScript.testScript" }),
      );
      expect(quota).toHaveBeenCalledWith(
        url,
        "",
        undefined,
        undefined,
        plan,
        undefined,
        undefined,
        undefined,
        catalog.id,
      );
    } finally {
      quota.mockRestore();
    }
  });

  it("detects the official balance template from the DSH provider endpoint", () => {
    renderDshModal();

    expect(screen.getByText("usageScript.balanceHint")).toBeInTheDocument();
    expect(screen.queryByTestId("usage-script-code")).not.toBeInTheDocument();
  });

  it("passes the saved DSH key and normalized endpoint to the balance test", async () => {
    const { subscriptionApi } = await import("@/lib/api/subscription");
    const getBalance = vi
      .spyOn(subscriptionApi, "getBalance")
      .mockResolvedValue({
        success: true,
        data: [{ isValid: true, remaining: 1, unit: "CNY" }],
      });

    try {
      renderDshModal();
      await userEvent.click(
        screen.getByRole("button", { name: "usageScript.templateBalance" }),
      );
      await userEvent.click(
        screen.getByRole("button", { name: "usageScript.testScript" }),
      );

      expect(getBalance).toHaveBeenCalledWith(
        "https://api.deepseek.com/v1",
        "sk-test-dsh",
        undefined,
      );
    } finally {
      getBalance.mockRestore();
    }
  });

  it("shows inherited DSH credentials in the custom template variables", async () => {
    renderDshModal();
    await userEvent.click(
      screen.getByRole("button", { name: "usageScript.templateCustom" }),
    );

    expect(screen.getByText("https://api.deepseek.com/v1")).toBeInTheDocument();
    await userEvent.click(
      screen.getByRole("button", { name: "apiKeyInput.show" }),
    );
    expect(screen.getByText("sk-test-dsh")).toBeInTheDocument();
  });
});

describe("UsageScriptModal WorkBuddy credentials", () => {
  const workbuddyProvider: Provider = {
    id: "workbuddy-deepseek",
    name: "DeepSeek",
    settingsConfig: {
      models: [
        {
          id: "deepseek-chat",
          url: "https://api.deepseek.com/v1/chat/completions",
          apiKey: "sk-test-workbuddy",
        },
      ],
    },
    meta: {
      usage_script: {
        enabled: true,
        language: "javascript",
        code: "",
      },
    },
  };

  it("passes the model's key and endpoint without /chat/completions to the balance test", async () => {
    const { subscriptionApi } = await import("@/lib/api/subscription");
    const getBalance = vi
      .spyOn(subscriptionApi, "getBalance")
      .mockResolvedValue({
        success: true,
        data: [{ isValid: true, remaining: 1, unit: "CNY" }],
      });

    try {
      const client = createTestQueryClient();
      render(
        <QueryClientProvider client={client}>
          <UsageScriptModal
            provider={workbuddyProvider}
            appId="workbuddy"
            isOpen
            onClose={() => {}}
            onSave={() => {}}
          />
        </QueryClientProvider>,
      );
      expect(screen.getByText("usageScript.balanceHint")).toBeInTheDocument();
      await userEvent.click(
        screen.getByRole("button", { name: "usageScript.templateBalance" }),
      );
      await userEvent.click(
        screen.getByRole("button", { name: "usageScript.testScript" }),
      );

      expect(getBalance).toHaveBeenCalledWith(
        "https://api.deepseek.com/v1",
        "sk-test-workbuddy",
        undefined,
      );
    } finally {
      getBalance.mockRestore();
    }
  });
});

describe("UsageScriptModal CodeBuddy credentials", () => {
  const codebuddyProvider: Provider = {
    id: "codebuddy-deepseek",
    name: "DeepSeek",
    settingsConfig: {
      id: "deepseek-chat",
      name: "DeepSeek",
      vendor: "DeepSeek",
      url: "https://api.deepseek.com/v1/chat/completions",
      apiKey: "sk-test-codebuddy",
    },
    meta: {
      usage_script: {
        enabled: true,
        language: "javascript",
        code: "",
      },
    },
  };

  it("passes the entry's key and endpoint without /chat/completions to the balance test", async () => {
    const { subscriptionApi } = await import("@/lib/api/subscription");
    const getBalance = vi
      .spyOn(subscriptionApi, "getBalance")
      .mockResolvedValue({
        success: true,
        data: [{ isValid: true, remaining: 1, unit: "CNY" }],
      });

    try {
      const client = createTestQueryClient();
      render(
        <QueryClientProvider client={client}>
          <UsageScriptModal
            provider={codebuddyProvider}
            appId="codebuddy"
            isOpen
            onClose={() => {}}
            onSave={() => {}}
          />
        </QueryClientProvider>,
      );
      expect(screen.getByText("usageScript.balanceHint")).toBeInTheDocument();
      await userEvent.click(
        screen.getByRole("button", { name: "usageScript.templateBalance" }),
      );
      await userEvent.click(
        screen.getByRole("button", { name: "usageScript.testScript" }),
      );

      expect(getBalance).toHaveBeenCalledWith(
        "https://api.deepseek.com/v1",
        "sk-test-codebuddy",
        undefined,
      );
    } finally {
      getBalance.mockRestore();
    }
  });
});

describe.each([
  {
    appId: "mcode" as const,
    settingsConfig: {
      kind: "custom",
      api: "openai-completions",
      options: {
        baseURL: "https://api.deepseek.com/v1/",
        apiKey: "sk-test-mcode",
      },
      models: {},
    },
    apiKey: "sk-test-mcode",
  },
  {
    appId: "kimi" as const,
    settingsConfig: {
      provider: {
        type: "openai",
        base_url: "https://api.deepseek.com/v1/",
        api_key: "sk-test-kimi",
      },
    },
    apiKey: "sk-test-kimi",
  },
])(
  "UsageScriptModal $appId credentials",
  ({ appId, settingsConfig, apiKey }) => {
    function renderAppModal() {
      const client = createTestQueryClient();
      render(
        <QueryClientProvider client={client}>
          <UsageScriptModal
            provider={{
              id: `deepseek-${appId}`,
              name: "DeepSeek",
              settingsConfig,
              meta: {
                usage_script: {
                  enabled: true,
                  language: "javascript",
                  code: "",
                },
              },
            }}
            appId={appId}
            isOpen
            onClose={() => {}}
            onSave={() => {}}
          />
        </QueryClientProvider>,
      );
    }

    it("passes the saved key and normalized endpoint to the balance test", async () => {
      const { subscriptionApi } = await import("@/lib/api/subscription");
      const getBalance = vi
        .spyOn(subscriptionApi, "getBalance")
        .mockResolvedValue({
          success: true,
          data: [{ isValid: true, remaining: 1, unit: "CNY" }],
        });

      try {
        renderAppModal();
        // The DeepSeek endpoint auto-selects the official balance template.
        expect(screen.getByText("usageScript.balanceHint")).toBeInTheDocument();
        await userEvent.click(
          screen.getByRole("button", { name: "usageScript.testScript" }),
        );

        expect(getBalance).toHaveBeenCalledWith(
          "https://api.deepseek.com/v1",
          apiKey,
          undefined,
        );
      } finally {
        getBalance.mockRestore();
      }
    });

    it("shows inherited credentials in the custom template variables", async () => {
      renderAppModal();
      await userEvent.click(
        screen.getByRole("button", { name: "usageScript.templateCustom" }),
      );

      expect(
        screen.getByText("https://api.deepseek.com/v1"),
      ).toBeInTheDocument();
      await userEvent.click(
        screen.getByRole("button", { name: "apiKeyInput.show" }),
      );
      expect(screen.getByText(apiKey)).toBeInTheDocument();
    });
  },
);
