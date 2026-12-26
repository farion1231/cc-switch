import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { AddProviderDialog } from "@/components/providers/AddProviderDialog";
import { providersApi } from "@/lib/api";
import { TOUR_DEMO_API_KEY } from "@/lib/onboardingTour";

function makeQueryClient() {
  return new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
}

describe("AddProviderDialog real UI demoMode", () => {
  beforeEach(() => {
    vi.restoreAllMocks();
  });

  it("renders the real preset picker without stealing focus and auto-fills DeepSeek form in demoMode", async () => {
    const getEditorViewSpy = vi.spyOn(providersApi, "getEditorView");
    const onSubmit = vi.fn();
    const onOpenChange = vi.fn();
    const client = makeQueryClient();

    const { rerender } = render(
      <QueryClientProvider client={client}>
        <AddProviderDialog
          open
          appId="claude"
          demoMode="pick"
          onOpenChange={onOpenChange}
          onSubmit={onSubmit}
        />
      </QueryClientProvider>,
    );

    const picker = await screen.findByPlaceholderText(
      "providerPreset.searchPlaceholder",
    );
    expect(
      document.querySelector('[data-tour="demo-add-picker"]'),
    ).toBeInTheDocument();

    // Flush rAF to confirm PresetPicker does not steal focus in demo mode.
    await act(async () => {
      await new Promise((resolve) => requestAnimationFrame(resolve));
    });
    expect(document.activeElement).not.toBe(picker);
    expect(getEditorViewSpy).not.toHaveBeenCalled();

    rerender(
      <QueryClientProvider client={client}>
        <AddProviderDialog
          open
          appId="claude"
          demoMode="form"
          onOpenChange={onOpenChange}
          onSubmit={onSubmit}
        />
      </QueryClientProvider>,
    );

    await waitFor(() => {
      const presetBar = document.querySelector(
        '[data-tour="demo-add-preset-bar"]',
      );
      expect(presetBar).toBeInTheDocument();
      expect(presetBar?.textContent).toMatch(/deepseek/i);
    });

    await waitFor(() => {
      const apiKeySection = document.querySelector(
        '[data-tour="demo-add-apikey"]',
      );
      const input = apiKeySection?.querySelector("input");
      expect(input).toBeInTheDocument();
      expect(input).toHaveValue(TOUR_DEMO_API_KEY);
    });

    expect(screen.getByRole("button", { name: "common.add" })).toBeDisabled();
    expect(getEditorViewSpy).not.toHaveBeenCalled();
    expect(onSubmit).not.toHaveBeenCalled();
    expect(onOpenChange).not.toHaveBeenCalled();
  });
});
