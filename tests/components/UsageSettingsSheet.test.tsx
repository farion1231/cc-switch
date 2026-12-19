import { QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { UsageSettingsSheet } from "@/components/usage/UsageSettingsSheet";
import { UsageHero } from "@/components/usage/UsageHero";
import { createTestQueryClient } from "../utils/testQueryClient";

const usageApiMock = vi.hoisted(() => ({
  getCodexLongContextPricing: vi.fn(),
  setCodexLongContextPricing: vi.fn(),
  getUsageSummaryByApp: vi.fn(),
}));

const toastErrorMock = vi.hoisted(() => vi.fn());

vi.mock("@/lib/api/usage", () => ({ usageApi: usageApiMock }));

vi.mock("@/lib/query/proxy", () => ({
  useGlobalProxyConfig: () => ({
    data: { enableLogging: true },
    isLoading: false,
  }),
}));

vi.mock("@/lib/toast", () => ({
  toast: {
    error: toastErrorMock,
    success: vi.fn(),
  },
}));

const baseSheetProps = {
  open: true,
  onOpenChange: vi.fn(),
  sessionAutoSyncEnabled: true,
  syncing: false,
  onSyncNow: vi.fn(),
  rebuildingCodex: false,
  onRebuildCodex: vi.fn(),
  refreshIntervalMs: 30_000,
  refreshIntervalOptions: [30_000, 60_000] as const,
  onRefreshIntervalChange: vi.fn(),
  onOpenPricing: vi.fn(),
};

describe("UsageSettingsSheet Codex long-context toggle", () => {
  beforeEach(() => {
    usageApiMock.getCodexLongContextPricing.mockReset().mockResolvedValue(true);
    usageApiMock.setCodexLongContextPricing
      .mockReset()
      .mockResolvedValue(undefined);
    usageApiMock.getUsageSummaryByApp.mockReset().mockResolvedValue([]);
    toastErrorMock.mockReset();
  });

  it("loads the toggle when opened and saves changes", async () => {
    const user = userEvent.setup();
    const queryClient = createTestQueryClient();
    const invalidateSpy = vi.spyOn(queryClient, "invalidateQueries");

    render(
      <QueryClientProvider client={queryClient}>
        <UsageSettingsSheet {...baseSheetProps} />
      </QueryClientProvider>,
    );

    const toggle = await screen.findByRole("switch", {
      name: "usage.settings.codexLongContextTitle",
    });
    await waitFor(() => expect(toggle).not.toBeDisabled());
    expect(toggle).toHaveAttribute("aria-checked", "true");

    usageApiMock.getCodexLongContextPricing.mockResolvedValue(false);
    await user.click(toggle);

    expect(usageApiMock.setCodexLongContextPricing).toHaveBeenCalledWith(false);
    await waitFor(() =>
      expect(toggle).toHaveAttribute("aria-checked", "false"),
    );
    expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: ["usage"] });
  });

  it("rolls back optimistic state and toasts when saving fails", async () => {
    const user = userEvent.setup();
    const queryClient = createTestQueryClient();
    usageApiMock.setCodexLongContextPricing.mockRejectedValueOnce(
      new Error("db write failed"),
    );

    render(
      <QueryClientProvider client={queryClient}>
        <UsageSettingsSheet {...baseSheetProps} />
      </QueryClientProvider>,
    );

    const toggle = await screen.findByRole("switch", {
      name: "usage.settings.codexLongContextTitle",
    });
    await waitFor(() => expect(toggle).not.toBeDisabled());

    await user.click(toggle);

    await waitFor(() =>
      expect(toastErrorMock).toHaveBeenCalledWith(
        "usage.settings.codexLongContextSaveFailed",
      ),
    );
    await waitFor(() => expect(toggle).toHaveAttribute("aria-checked", "true"));
  });

  it("shows API-estimate help tip on UsageHero total cost", () => {
    const queryClient = createTestQueryClient();
    render(
      <QueryClientProvider client={queryClient}>
        <UsageHero
          range={{ preset: "7d" }}
          refreshIntervalMs={0}
          metric="cost"
          onMetricChange={vi.fn()}
        />
      </QueryClientProvider>,
    );

    expect(
      screen.getByRole("button", { name: "usage.metrics.totalCostHelpTitle" }),
    ).toBeInTheDocument();
  });
});
