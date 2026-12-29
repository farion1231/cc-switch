import { QueryClientProvider } from "@tanstack/react-query";
import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import UsageFooter from "@/components/UsageFooter";
import { usageKeys } from "@/lib/query/usage";
import type { Provider, UsageResult } from "@/types";
import { createTestQueryClient } from "../utils/testQueryClient";

vi.mock("react-i18next", async (importOriginal) => ({
  ...(await importOriginal<typeof import("react-i18next")>()),
  useTranslation: () => ({
    t: (key: string, opts?: { label?: string; value?: number }) =>
      key === "quota.tierLeft" ? `${opts?.label} ${opts?.value}%` : key,
    i18n: { language: "en" },
  }),
}));

function renderFooter(
  result: UsageResult,
  appId: "claude" | "grokbuild" = "claude",
  { custom = false, inline = false } = {},
) {
  const provider: Provider = {
    id: "zhipu",
    name: "Zhipu GLM",
    settingsConfig: {
      env: { ANTHROPIC_BASE_URL: "https://open.bigmodel.cn/api/anthropic" },
    },
    meta: {
      usage_script: {
        enabled: true,
        language: "javascript",
        code: "",
        templateType: custom ? "custom" : "token_plan",
      },
    },
  };
  const queryClient = createTestQueryClient();
  queryClient.setQueryData(usageKeys.script(provider.id, appId), result);
  return render(
    <QueryClientProvider client={queryClient}>
      <UsageFooter
        provider={provider}
        providerId={provider.id}
        appId={appId}
        usageEnabled={true}
        inline={inline}
      />
    </QueryClientProvider>,
  );
}

describe("UsageFooter token plan", () => {
  // 智谱按量账户没有 Coding Plan 时，后端回落成账户余额（#8465）
  it("shows a balance when the token plan query falls back to the account balance", () => {
    renderFooter({
      success: true,
      data: [{ planName: "Zhipu GLM", remaining: 14.68, unit: "CNY" }],
    });

    expect(screen.getByText("Zhipu GLM")).toBeInTheDocument();
    expect(screen.getByText("quota.balance")).toBeInTheDocument();
    expect(screen.queryByText("quota.failed")).not.toBeInTheDocument();
  });

  it("shows script percentages, reset countdowns and verified pace inline", () => {
    const extra = JSON.stringify({
      displayMode: "token_plan",
      resetsAt: new Date(Date.now() + 4 * 3600_000).toISOString(),
    });
    const { container } = renderFooter(
      {
        success: true,
        data: [
          {
            planName: "Current window",
            unit: "%",
            used: 3,
            extra,
            paceWindow: { seconds: 5 * 3600 },
          },
          { planName: "weekly_limit", unit: "%", remaining: 65, extra },
        ],
      },
      "claude",
      { custom: true, inline: true },
    );

    expect(screen.getByText("97%")).toBeInTheDocument();
    expect(screen.getByText("65%")).toBeInTheDocument();
    expect(screen.getAllByText("subscription.resetsIn")).toHaveLength(2);
    expect(container.querySelectorAll("[data-pace-badge]")).toHaveLength(2);
  });

  it("keeps an opted-in percentage visible with an invalid reset timestamp", () => {
    renderFooter(
      {
        success: true,
        data: [
          {
            unit: "%",
            used: 0,
            extra: JSON.stringify({ displayMode: "token_plan", resetsAt: 42 }),
          },
        ],
      },
      "claude",
      { custom: true, inline: true },
    );

    expect(screen.getByText("100%")).toBeInTheDocument();
    expect(screen.queryByText("subscription.resetsIn")).toBeNull();
  });

  it("offers every configured window in the detail menu", async () => {
    const user = userEvent.setup();
    const extra = JSON.stringify({ displayMode: "token_plan" });
    renderFooter(
      {
        success: true,
        data: [11, 22, 33, 44].map((used) => ({
          planName: "Pool window",
          unit: "%",
          used,
          extra,
        })),
      },
      "claude",
      { custom: true, inline: true },
    );

    await user.click(
      screen.getByRole("button", { name: "quota.windows.showAll" }),
    );

    const details = screen.getByRole("dialog", { name: "quota.windows.title" });
    expect(within(details).getAllByText("Pool window")).toHaveLength(4);
  });

  it("keeps rendering percentage tiers for plan accounts", () => {
    renderFooter({
      success: true,
      data: [
        {
          planName: "five_hour",
          total: 100,
          used: 20,
          remaining: 80,
          unit: "%",
        },
      ],
    });

    expect(screen.queryByText("quota.balance")).not.toBeInTheDocument();
    expect(screen.queryByText("Zhipu GLM")).not.toBeInTheDocument();
  });
  it("shows confirmed Token Plan windows in Grok Build and skips inferred ones", () => {
    const reset = new Date(Date.now() + 4 * 3600_000).toISOString();
    const { container } = renderFooter(
      {
        success: true,
        data: [
          { planName: "five_hour", used: 50, unit: "%", extra: reset },
          {
            planName: "weekly_limit",
            used: 60,
            unit: "%",
            extra: reset,
            paceWindow: "unknown",
          },
        ],
      },
      "grokbuild",
    );
    expect(container.querySelectorAll("[data-pace-marker]")).toHaveLength(1);
    expect(container.querySelector("[data-pace-marker]")).toHaveAttribute(
      "data-pace-marker",
      "fast",
    );
  });
});
