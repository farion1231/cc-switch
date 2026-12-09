import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeAll, describe, expect, it, vi } from "vitest";
import { GeneralSection } from "@/components/settings/sections/GeneralSection";
import type { SettingsFormState } from "@/hooks/useSettings";

vi.mock("@/components/theme-provider", () => ({
  useTheme: () => ({ theme: "system", setTheme: vi.fn() }),
}));

const LABEL = "settings.general.sessionScanConcurrency";

// jsdom 没有这些 API，Radix Select 打开时要用
beforeAll(() => {
  Element.prototype.scrollIntoView = vi.fn();
  Element.prototype.hasPointerCapture = vi.fn(() => false);
  Element.prototype.releasePointerCapture = vi.fn();
});

const renderSection = (settings: Partial<SettingsFormState> = {}) => {
  const onAutoSave = vi.fn().mockResolvedValue(true);
  render(
    <GeneralSection
      settings={
        {
          language: "zh",
          minimizeToTrayOnClose: true,
          ...settings,
        } as SettingsFormState
      }
      onAutoSave={onAutoSave}
      onOpenApps={vi.fn()}
    />,
  );
  return { onAutoSave };
};

const concurrencySelect = () => screen.getByRole("combobox", { name: LABEL });

describe("GeneralSection session scan concurrency", () => {
  it.each([
    [undefined, `${LABEL}Auto`],
    [4, "4"],
    [5, "5"], // a manually configured value outside the preset list
  ] as const)("displays %s as %s", (saved, expected) => {
    renderSection({ sessionScanConcurrency: saved });
    expect(concurrencySelect()).toHaveTextContent(expected);
  });

  it.each([
    [undefined, "16", 16],
    [4, `${LABEL}Auto`, 0],
  ] as const)("switches from %s to %s", async (saved, name, expected) => {
    const { onAutoSave } = renderSection({ sessionScanConcurrency: saved });
    await userEvent.click(concurrencySelect());
    await userEvent.click(await screen.findByRole("option", { name }));
    await waitFor(() =>
      expect(onAutoSave).toHaveBeenCalledWith({
        sessionScanConcurrency: expected,
      }),
    );
  });
});
