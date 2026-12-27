import { render, screen, fireEvent } from "@testing-library/react";
import { describe, it, expect, vi } from "vitest";
import "@testing-library/jest-dom";
import { GeneralSection } from "@/components/settings/sections/GeneralSection";
import type { SettingsFormState } from "@/hooks/useSettings";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

vi.mock("@/components/theme-provider", () => ({
  useTheme: () => ({ theme: "system", setTheme: vi.fn() }),
}));

vi.mock("@/components/settings/TerminalSettings", () => ({
  TerminalSelect: () => null,
}));

const baseSettings = {
  showInTray: true,
  minimizeToTrayOnClose: true,
  language: "zh",
} as SettingsFormState;

function renderSection(settings: Partial<SettingsFormState> = {}) {
  const onAutoSave = vi.fn().mockResolvedValue(true);
  render(
    <GeneralSection
      settings={{ ...baseSettings, ...settings }}
      onAutoSave={onAutoSave}
      onOpenApps={vi.fn()}
    />,
  );
  return onAutoSave;
}

describe("GeneralSection auto lightweight mode", () => {
  it("hides the wait-time input until auto lightweight mode is enabled", () => {
    renderSection();
    expect(
      screen.queryByRole("spinbutton", {
        name: "settings.general.autoLightweightMinutes",
      }),
    ).not.toBeInTheDocument();
  });

  it("saves the switch immediately", () => {
    const onAutoSave = renderSection();
    fireEvent.click(
      screen.getByRole("switch", {
        name: "settings.general.autoLightweightMode",
      }),
    );
    expect(onAutoSave).toHaveBeenCalledWith({ autoLightweightMode: true });
  });

  it("commits the wait time on blur and clamps it to 1–1440 minutes", () => {
    const onAutoSave = renderSection({
      autoLightweightMode: true,
      autoLightweightMinutes: 10,
    });
    const input = screen.getByRole("spinbutton", {
      name: "settings.general.autoLightweightMinutes",
    });
    expect(input).toHaveValue(10);

    fireEvent.change(input, { target: { value: "30" } });
    expect(onAutoSave).not.toHaveBeenCalled();
    fireEvent.blur(input);
    expect(onAutoSave).toHaveBeenCalledWith({ autoLightweightMinutes: 30 });

    fireEvent.change(input, { target: { value: "9999" } });
    fireEvent.blur(input);
    expect(onAutoSave).toHaveBeenLastCalledWith({
      autoLightweightMinutes: 1440,
    });

    fireEvent.change(input, { target: { value: "0" } });
    fireEvent.blur(input);
    expect(onAutoSave).toHaveBeenLastCalledWith({
      autoLightweightMinutes: 1,
    });
  });
});
