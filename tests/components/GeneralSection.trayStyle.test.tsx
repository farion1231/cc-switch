import { render, screen, fireEvent } from "@testing-library/react";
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

// 功能开关自己读设置查询，有单独的测试
vi.mock("@/components/settings/FeatureToggles", () => ({
  FeatureToggles: () => null,
}));

const platform = vi.hoisted(() => ({ linux: false, mac: false }));
vi.mock("@/lib/platform", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/platform")>()),
  isMac: () => platform.mac,
  isLinux: () => platform.linux,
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

describe("GeneralSection tray style", () => {
  beforeEach(() => {
    platform.linux = false;
    platform.mac = false;
  });

  it.each([
    [true, true],
    [true, false],
    [false, true],
    [false, false],
  ])(
    "keeps macOS controls independent (icon: %s, background: %s)",
    (showInTray, minimizeToTrayOnClose) => {
      platform.mac = true;
      const save = renderSection({ showInTray, minimizeToTrayOnClose });
      const name = "settings.general.keepRunning";
      const background = screen.getByRole("switch", { name });
      expect(background).toHaveAttribute(
        "aria-checked",
        String(minimizeToTrayOnClose),
      );
      expect(Boolean(screen.queryByText("settings.general.trayStyle"))).toBe(
        showInTray,
      );
      fireEvent.click(screen.getByRole("button", { name }));
      expect(screen.getByRole("tooltip")).toHaveTextContent(
        "settings.general.keepRunningHelp",
      );
      fireEvent.click(
        screen.getByRole("switch", {
          name: "settings.general.showMenuBarIcon",
        }),
      );
      fireEvent.click(background);
      expect(save.mock.calls).toEqual([
        [{ showInTray: !showInTray }],
        [{ minimizeToTrayOnClose: !minimizeToTrayOnClose }],
      ]);
    },
  );

  it("defaults to the panel and saves the native menu when Menu is picked", () => {
    const onAutoSave = renderSection();
    expect(
      screen.queryByText("settings.general.showMenuBarIcon"),
    ).not.toBeInTheDocument();
    const group = screen.getByRole("group", {
      name: "settings.general.trayStyle",
    });
    expect(group).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "settings.general.trayStylePanel" }),
    ).toHaveAttribute("aria-pressed", "true");

    fireEvent.click(
      screen.getByRole("button", { name: "settings.general.trayStyleMenu" }),
    );
    expect(onAutoSave).toHaveBeenCalledWith({ nativeTrayMenu: true });
  });

  it("switches back to the panel", () => {
    const onAutoSave = renderSection({ nativeTrayMenu: true });
    fireEvent.click(
      screen.getByRole("button", { name: "settings.general.trayStylePanel" }),
    );
    expect(onAutoSave).toHaveBeenCalledWith({ nativeTrayMenu: false });
  });

  it("is hidden on Linux, which only has the native menu", () => {
    platform.linux = true;
    renderSection();
    expect(
      screen.queryByRole("group", { name: "settings.general.trayStyle" }),
    ).not.toBeInTheDocument();
  });
});
