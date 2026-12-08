import { render, screen } from "@testing-library/react";
import { describe, it, expect, vi, beforeEach } from "vitest";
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

const env = vi.hoisted(() => ({ mac: true, widgetAvailable: false }));
vi.mock("@/lib/platform", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/platform")>()),
  isMac: () => env.mac,
  isLinux: () => false,
}));

vi.mock("@/lib/query/settings", () => ({
  useMacosWidgetAvailableQuery: () => ({ data: env.widgetAvailable }),
}));

function renderSection() {
  render(
    <GeneralSection
      settings={
        {
          showInTray: true,
          minimizeToTrayOnClose: true,
          language: "zh",
        } as SettingsFormState
      }
      onAutoSave={vi.fn().mockResolvedValue(true)}
      onOpenApps={vi.fn()}
    />,
  );
}

describe("GeneralSection macOS widget toggle", () => {
  beforeEach(() => {
    env.mac = true;
    env.widgetAvailable = false;
  });

  it("is hidden when the app bundle has no widget extension", () => {
    renderSection();
    expect(
      screen.queryByText("settings.general.macosWidget"),
    ).not.toBeInTheDocument();
  });

  it("shows when the widget extension is embedded", () => {
    env.widgetAvailable = true;
    renderSection();
    expect(
      screen.getByText("settings.general.macosWidget"),
    ).toBeInTheDocument();
  });

  it("stays hidden off macOS", () => {
    env.mac = false;
    env.widgetAvailable = true;
    renderSection();
    expect(
      screen.queryByText("settings.general.macosWidget"),
    ).not.toBeInTheDocument();
  });
});
