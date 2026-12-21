import {
  act,
  render,
  screen,
  fireEvent,
  waitFor,
  within,
} from "@testing-library/react";
import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import "@testing-library/jest-dom";
import type { ComponentProps } from "react";
import { QueryClientProvider } from "@tanstack/react-query";
import { SettingsPage } from "@/components/settings/SettingsPage";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { orderAppIds } from "@/config/appConfig";
import { APP_IDS } from "@/config/appSpecs";
import { writeInstalledAppsCache } from "@/hooks/useAppDisplayOrder";
import { createTestQueryClient } from "../utils/testQueryClient";

const toastSuccessMock = vi.fn();
const toastErrorMock = vi.fn();

vi.mock("sonner", () => ({
  toast: {
    success: (...args: unknown[]) => toastSuccessMock(...args),
    error: (...args: unknown[]) => toastErrorMock(...args),
  },
}));

const tMock = vi.fn((key: string) => key);
vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: tMock }),
}));

vi.mock("@/components/theme-provider", () => ({
  useTheme: () => ({ theme: "system", setTheme: vi.fn() }),
}));

interface SettingsMock {
  settings: any;
  isLoading: boolean;
  isSaving: boolean;
  isPortable: boolean;
  appConfigDir?: string;
  initialAppConfigDir?: string;
  resolvedDirs: Record<string, string>;
  requiresRestart: boolean;
  updateSettings: ReturnType<typeof vi.fn>;
  updateDirectory: ReturnType<typeof vi.fn>;
  updateAppConfigDir: ReturnType<typeof vi.fn>;
  browseDirectory: ReturnType<typeof vi.fn>;
  browseAppConfigDir: ReturnType<typeof vi.fn>;
  resetDirectory: ReturnType<typeof vi.fn>;
  resetAppConfigDir: ReturnType<typeof vi.fn>;
  saveSettings: ReturnType<typeof vi.fn>;
  autoSaveSettings: ReturnType<typeof vi.fn>;
  resetSettings: ReturnType<typeof vi.fn>;
  acknowledgeRestart: ReturnType<typeof vi.fn>;
}

const savedSettings = {
  showInTray: true,
  minimizeToTrayOnClose: true,
  enableClaudePluginIntegration: false,
  language: "zh",
  claudeConfigDir: "/claude",
  codexConfigDir: "/codex",
};

const createSettingsMock = (overrides: Partial<SettingsMock> = {}) => {
  const base: SettingsMock = {
    settings: { ...savedSettings },
    isLoading: false,
    isSaving: false,
    isPortable: false,
    appConfigDir: "/app-config",
    initialAppConfigDir: "/app-config",
    resolvedDirs: {
      appConfig: "/app-config",
      claude: "/claude",
      codex: "/codex",
    },
    requiresRestart: false,
    updateSettings: vi.fn(),
    updateDirectory: vi.fn(),
    updateAppConfigDir: vi.fn(),
    browseDirectory: vi.fn(),
    browseAppConfigDir: vi.fn(),
    resetDirectory: vi.fn(),
    resetAppConfigDir: vi.fn(),
    saveSettings: vi.fn().mockResolvedValue({ requiresRestart: false }),
    autoSaveSettings: vi.fn().mockResolvedValue({ requiresRestart: false }),
    resetSettings: vi.fn(),
    acknowledgeRestart: vi.fn(),
  };

  return { ...base, ...overrides };
};

const createImportExportMock = () => ({
  selectedFile: "/tmp/config.sql",
  status: "idle",
  errorMessage: null,
  backupId: null,
  isImporting: false,
  selectImportFile: vi.fn(),
  importConfig: vi.fn(),
  exportConfig: vi.fn(),
  clearSelection: vi.fn(),
  resetStatus: vi.fn(),
});

let settingsMock = createSettingsMock();
let importExportMock = createImportExportMock();

vi.mock("@/hooks/useSettings", () => ({
  useSettings: () => settingsMock,
}));

vi.mock("@/hooks/useImportExport", () => ({
  useImportExport: () => importExportMock,
}));

vi.mock("@/lib/query", () => ({
  useSettingsQuery: () => ({ data: savedSettings }),
}));

const restartMock = vi.fn().mockResolvedValue(true);
vi.mock("@/lib/api", () => ({
  settingsApi: {
    restart: (...args: unknown[]) => restartMock(...args),
  },
}));

vi.mock("@/components/ui/dialog", () => ({
  Dialog: ({ open, children }: any) =>
    open ? <div data-testid="dialog-root">{children}</div> : null,
  DialogContent: ({ children }: any) => <div>{children}</div>,
  DialogHeader: ({ children }: any) => <div>{children}</div>,
  DialogFooter: ({ children }: any) => <div>{children}</div>,
  DialogTitle: ({ children }: any) => <h2>{children}</h2>,
  DialogDescription: ({ children }: any) => <div>{children}</div>,
}));

vi.mock("@/components/settings/AboutSection", () => ({
  AboutSection: ({ isPortable }: any) => <div>about:{String(isPortable)}</div>,
}));
vi.mock("@/components/settings/WebdavSyncSection", () => ({
  WebdavSyncSection: () => <div>webdav-sync-section</div>,
}));
vi.mock("@/components/settings/BackupListSection", () => ({
  BackupListSection: () => <div>backup-list-section</div>,
}));
vi.mock("@/components/settings/LogConfigPanel", () => ({
  LogConfigPanel: () => <div>log-config-panel</div>,
}));
vi.mock("@/components/settings/ProxyTabContent", () => ({
  ProxyTabContent: () => <div>proxy-tab-content</div>,
}));
vi.mock("@/components/settings/GlobalProxySettings", () => ({
  GlobalProxySettings: () => <div>global-proxy-settings</div>,
}));
vi.mock("@/components/settings/CodexAuthSettings", () => ({
  CodexAuthSettings: () => <div>codex-auth-settings</div>,
}));

const renderSettingsPage = (
  props?: Partial<ComponentProps<typeof SettingsPage>>,
) => {
  const client = createTestQueryClient();
  const allProps = {
    section: "general" as const,
    onOpenApps: vi.fn(),
    onOpenApp: vi.fn(),
    ...props,
  };
  const view = render(
    <QueryClientProvider client={client}>
      <SettingsPage {...allProps} />
    </QueryClientProvider>,
  );
  return {
    ...view,
    props: allProps,
    rerenderWith: (next: Partial<ComponentProps<typeof SettingsPage>>) =>
      view.rerender(
        <QueryClientProvider client={client}>
          <SettingsPage {...allProps} {...next} />
        </QueryClientProvider>,
      ),
  };
};

describe("SettingsPage", () => {
  beforeEach(() => {
    tMock.mockImplementation((key: string) => key);
    settingsMock = createSettingsMock();
    importExportMock = createImportExportMock();
    toastSuccessMock.mockReset();
    toastErrorMock.mockReset();
    restartMock.mockClear();
  });

  it("shows a spinner instead of the form while loading", () => {
    settingsMock = createSettingsMock({ settings: null, isLoading: true });

    renderSettingsPage();

    expect(
      screen.queryByText("settings.general.appearance"),
    ).not.toBeInTheDocument();
    expect(document.querySelector(".animate-spin")).toBeInTheDocument();
  });

  it("titles the page with the current section", () => {
    renderSettingsPage({ section: "network" });

    expect(
      screen.getByRole("heading", {
        level: 1,
        name: "settings.sections.network",
      }),
    ).toBeInTheDocument();
    expect(screen.getByText("global-proxy-settings")).toBeInTheDocument();
  });

  it("places IP diagnostics under Network, after the global proxy", () => {
    renderSettingsPage({ section: "network" });
    const proxy = screen.getByText("global-proxy-settings");
    const diagnostics = screen.getByRole("heading", {
      name: "settings.ipDiagnostics.title",
    });
    expect(
      proxy.compareDocumentPosition(diagnostics) &
        Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
  });

  it("saves general switches immediately and links to the Apps page", async () => {
    const { props } = renderSettingsPage();

    fireEvent.click(
      screen.getByRole("switch", { name: "settings.minimizeToTray" }),
    );
    expect(settingsMock.updateSettings).toHaveBeenCalledWith({
      minimizeToTrayOnClose: false,
    });
    await waitFor(() =>
      expect(settingsMock.autoSaveSettings).toHaveBeenCalledWith({
        minimizeToTrayOnClose: false,
      }),
    );

    fireEvent.click(
      screen.getByRole("switch", { name: "settings.general.checkToolUpdates" }),
    );
    await waitFor(() =>
      expect(settingsMock.autoSaveSettings).toHaveBeenCalledWith({
        checkToolUpdatesOnStartup: true,
      }),
    );

    fireEvent.click(
      screen.getByRole("button", { name: /settings\.general\.goToApps/ }),
    );
    expect(props.onOpenApps).toHaveBeenCalledTimes(1);
  });

  it("rolls a failed autosave back and reports it", async () => {
    settingsMock = createSettingsMock({
      autoSaveSettings: vi.fn().mockRejectedValue(new Error("disk full")),
    });

    renderSettingsPage();
    fireEvent.click(
      screen.getByRole("switch", { name: "settings.minimizeToTray" }),
    );

    await waitFor(() =>
      expect(settingsMock.updateSettings).toHaveBeenLastCalledWith({
        minimizeToTrayOnClose: true,
      }),
    );
    expect(toastErrorMock).toHaveBeenCalledWith("settings.saveFailedGeneric");
  });

  it("wires import, export and sync into the data section", () => {
    renderSettingsPage({ section: "data" });

    fireEvent.click(screen.getByRole("button", { name: /settings\.import/ }));
    expect(importExportMock.importConfig).toHaveBeenCalled();
    fireEvent.click(
      screen.getByRole("button", { name: "settings.exportConfig" }),
    );
    expect(importExportMock.exportConfig).toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "common.clear" }));
    expect(importExportMock.clearSelection).toHaveBeenCalled();

    expect(screen.getByText("webdav-sync-section")).toBeInTheDocument();
    expect(screen.getByText("backup-list-section")).toBeInTheDocument();
    expect(screen.getByText("log-config-panel")).toBeInTheDocument();
  });

  it("drives per-app directories and saves only after a change", async () => {
    const { container, rerenderWith } = renderSettingsPage({
      section: "appConfig",
    });

    const appSections = container.querySelectorAll(
      'section[id^="app-config-"]',
    );
    expect(Array.from(appSections).map((el) => el.id)).toEqual(
      APP_IDS.map((id) => `app-config-${id}`),
    );
    const copilotSection = container.querySelector("#app-config-copilot");
    expect(copilotSection).not.toBeNull();
    expect(
      copilotSection?.querySelector('[role="switch"]'),
    ).toBeInTheDocument();
    expect(copilotSection?.querySelector("input")).toBeInTheDocument();

    expect(screen.getByText("codex-auth-settings")).toBeInTheDocument();
    // 没改过目录：没有保存按钮
    expect(
      screen.queryByRole("button", { name: "common.save" }),
    ).not.toBeInTheDocument();

    fireEvent.click(
      screen.getAllByRole("button", { name: "settings.browseDirectory" })[0],
    );
    expect(settingsMock.browseDirectory).toHaveBeenCalledWith("claude");
    fireEvent.click(
      screen.getAllByRole("button", { name: "settings.resetDefault" })[1],
    );
    expect(settingsMock.resetDirectory).toHaveBeenCalledWith("claude-desktop");
    fireEvent.click(
      screen.getAllByRole("button", { name: "settings.resetDefault" })[2],
    );
    expect(settingsMock.resetDirectory).toHaveBeenCalledWith("codex");

    settingsMock = createSettingsMock({
      settings: { ...savedSettings, codexConfigDir: "/new/codex" },
    });
    rerenderWith({ section: "appConfig" });
    fireEvent.click(screen.getByRole("button", { name: "common.save" }));
    await waitFor(() =>
      expect(settingsMock.saveSettings).toHaveBeenCalledTimes(1),
    );
    expect(settingsMock.acknowledgeRestart).toHaveBeenCalledTimes(1);
  });

  it("asks to restart after moving the data directory", async () => {
    settingsMock = createSettingsMock({
      appConfigDir: "/moved",
      saveSettings: vi.fn().mockResolvedValue({ requiresRestart: true }),
    });

    renderSettingsPage({ section: "data" });
    fireEvent.click(screen.getByRole("button", { name: "common.save" }));

    expect(
      await screen.findByText("settings.restartRequired"),
    ).toBeInTheDocument();
    fireEvent.click(screen.getByText("settings.restartNow"));

    await waitFor(() => {
      expect(toastSuccessMock).toHaveBeenCalledWith(
        "settings.devModeRestartHint",
        expect.objectContaining({ closeButton: true }),
      );
    });
  });

  it("lets the restart wait", async () => {
    settingsMock = createSettingsMock({ requiresRestart: true });

    renderSettingsPage();

    expect(
      await screen.findByText("settings.restartRequired"),
    ).toBeInTheDocument();
    fireEvent.click(screen.getByText("settings.restartLater"));

    await waitFor(() =>
      expect(settingsMock.acknowledgeRestart).toHaveBeenCalledTimes(1),
    );
    expect(restartMock).not.toHaveBeenCalled();
    expect(screen.queryByText("settings.restartRequired")).toBeNull();
  });

  it("scrolls back to the top when the section changes", () => {
    const { container, rerenderWith } = renderSettingsPage();
    const scrollContainer = container.querySelector(
      "#main-content",
    ) as HTMLDivElement;

    scrollContainer.scrollTop = 640;
    rerenderWith({ section: "about" });

    expect(scrollContainer.scrollTop).toBe(0);
    expect(screen.getByText("about:false")).toBeInTheDocument();
  });

  describe("app configuration navigation", () => {
    let frames: Map<number, FrameRequestCallback>;
    let now: number;

    beforeEach(() => {
      frames = new Map();
      now = 0;
      let frameId = 0;
      vi.stubGlobal(
        "requestAnimationFrame",
        (callback: FrameRequestCallback) => {
          frames.set(++frameId, callback);
          return frameId;
        },
      );
      vi.stubGlobal("cancelAnimationFrame", (id: number) => frames.delete(id));
      vi.stubGlobal("matchMedia", () => ({ matches: false }));
      vi.spyOn(performance, "now").mockImplementation(() => now);
    });

    afterEach(() => {
      vi.restoreAllMocks();
      vi.unstubAllGlobals();
    });

    const advanceFrames = (count: number) => {
      for (let i = 0; i < count; i++) {
        now += 50;
        const callbacks = [...frames.values()];
        frames.clear();
        callbacks.forEach((callback) => callback(now));
      }
    };

    const startNavigation = () => {
      const view = renderSettingsPage({
        section: "appConfig",
        appConfigScrollTarget: "pi",
      });
      const container =
        view.container.querySelector<HTMLDivElement>("#main-content")!;
      const target =
        view.container.querySelector<HTMLElement>("#app-config-pi")!;
      Object.defineProperties(container, {
        clientHeight: { value: 500 },
        scrollHeight: { value: 1500 },
      });
      vi.spyOn(container, "getBoundingClientRect").mockReturnValue(
        new DOMRect(0, 0, 700, 500),
      );
      vi.spyOn(target, "getBoundingClientRect").mockReturnValue(
        new DOMRect(0, 1000, 700, 100),
      );
      const highlight = { cancel: vi.fn(), onfinish: null };
      const animate = vi.fn().mockReturnValue(highlight);
      target.animate = animate;
      advanceFrames(2);
      expect(container.scrollTop).toBeGreaterThan(0);
      expect(container.scrollTop).toBeLessThan(608);
      expect(animate).not.toHaveBeenCalled();
      return { ...view, scrollContainer: container, animate, highlight };
    };

    it.each(["wheel", "touchstart", "pointerdown", "keyboard", "scrollbar"])(
      "preserves user scrolling and skips highlighting after %s takes over",
      (input) => {
        const { scrollContainer, animate } = startNavigation();
        if (input === "keyboard") {
          expect(fireEvent.keyDown(window, { key: "PageUp" })).toBe(true);
        } else if (input !== "scrollbar") {
          expect(
            fireEvent(
              scrollContainer,
              new Event(input, { bubbles: true, cancelable: true }),
            ),
          ).toBe(true);
        }
        // 浏览器处理用户输入后的位置，后续动画帧不得把它拉回定位轨迹。
        scrollContainer.scrollTop = 27;
        advanceFrames(12);
        expect(scrollContainer.scrollTop).toBe(27);
        expect(animate).not.toHaveBeenCalled();
      },
    );

    it("finishes normal navigation and flashes twice after reaching the target", () => {
      const { scrollContainer, animate } = startNavigation();
      advanceFrames(12);
      expect(scrollContainer.scrollTop).toBe(608);
      expect(animate).toHaveBeenCalledTimes(1);
      expect(animate).toHaveBeenCalledWith(
        expect.any(Array),
        expect.objectContaining({ iterations: 2 }),
      );
    });

    it("does not treat cursor movement in a directory input as page scrolling", () => {
      const { scrollContainer, animate } = startNavigation();
      fireEvent.keyDown(scrollContainer.querySelector("input")!, {
        key: "ArrowUp",
      });
      advanceFrames(12);
      expect(scrollContainer.scrollTop).toBe(608);
      expect(animate).toHaveBeenCalledTimes(1);
    });

    it("cancels an active highlight when the user starts scrolling", () => {
      const { scrollContainer, highlight } = startNavigation();
      advanceFrames(12);
      fireEvent.wheel(scrollContainer);
      expect(highlight.cancel).toHaveBeenCalledTimes(1);
    });

    it("renders the side selector only on appConfig and defaults active to claude", () => {
      const { rerenderWith } = renderSettingsPage({ section: "general" });
      expect(
        screen.queryByRole("navigation", {
          name: "settings.appConfig.quickJump",
        }),
      ).not.toBeInTheDocument();

      rerenderWith({ section: "appConfig" });
      const nav = screen.getByRole("navigation", {
        name: "settings.appConfig.quickJump",
      });
      const buttons = within(nav).getAllByRole("button");
      expect(
        buttons.map((button) => button.getAttribute("data-app-nav")),
      ).toEqual(APP_IDS);
      expect(
        buttons.map((button) => button.getAttribute("aria-label")),
      ).toEqual(APP_IDS.map((id) => APP_DISPLAY_NAME[id]));
      expect(buttons[0]).toHaveAttribute("aria-current", "location");
      expect(buttons[1]).not.toHaveAttribute("aria-current");
    });

    it("marks apps with unsaved directory changes in the side selector", () => {
      settingsMock = createSettingsMock({
        settings: { ...savedSettings, codexConfigDir: "/new/codex" },
      });
      renderSettingsPage({ section: "appConfig" });

      const nav = screen.getByRole("navigation", {
        name: "settings.appConfig.quickJump",
      });
      const codexBtn = nav.querySelector<HTMLButtonElement>(
        'button[data-app-nav="codex"]',
      )!;
      const claudeBtn = nav.querySelector<HTMLButtonElement>(
        'button[data-app-nav="claude"]',
      )!;
      expect(
        within(codexBtn).getByRole("img", {
          name: "settings.appConfig.unsavedChanges",
        }),
      ).toBeInTheDocument();
      expect(
        within(claudeBtn).queryByRole("img", {
          name: "settings.appConfig.unsavedChanges",
        }),
      ).not.toBeInTheDocument();
    });

    it("jumps to the top of the clicked app and flashes twice", () => {
      const view = renderSettingsPage({ section: "appConfig" });
      const container =
        view.container.querySelector<HTMLDivElement>("#main-content")!;
      const target =
        view.container.querySelector<HTMLElement>("#app-config-pi")!;
      Object.defineProperties(container, {
        clientHeight: { value: 500 },
        scrollHeight: { value: 1500 },
      });
      vi.spyOn(container, "getBoundingClientRect").mockReturnValue(
        new DOMRect(0, 0, 700, 500),
      );
      vi.spyOn(target, "getBoundingClientRect").mockReturnValue(
        new DOMRect(0, 824, 700, 100),
      );
      const highlight = { cancel: vi.fn(), onfinish: null };
      const animate = vi.fn().mockReturnValue(highlight);
      target.animate = animate;

      const nav = screen.getByRole("navigation", {
        name: "settings.appConfig.quickJump",
      });
      const piBtn = nav.querySelector<HTMLButtonElement>(
        'button[data-app-nav="pi"]',
      )!;
      fireEvent.click(piBtn);

      expect(piBtn).toHaveAttribute("aria-current", "location");
      advanceFrames(12);
      expect(container.scrollTop).toBe(800);
      expect(animate).toHaveBeenCalledTimes(1);
      expect(animate).toHaveBeenCalledWith(
        expect.any(Array),
        expect.objectContaining({ iterations: 2 }),
      );
    });

    it("highlights the appConfigScrollTarget in the side selector", () => {
      const view = renderSettingsPage({
        section: "appConfig",
        appConfigScrollTarget: "pi",
      });
      const nav = view.getByRole("navigation", {
        name: "settings.appConfig.quickJump",
      });
      const piBtn = nav.querySelector<HTMLButtonElement>(
        'button[data-app-nav="pi"]',
      )!;
      expect(piBtn).toHaveAttribute("aria-current", "location");
    });

    it("updates the active side selector item when scrolling manually", () => {
      const view = renderSettingsPage({ section: "appConfig" });
      const container =
        view.container.querySelector<HTMLDivElement>("#main-content")!;
      Object.defineProperties(container, {
        clientHeight: { value: 500, configurable: true },
        scrollHeight: { value: 2000, configurable: true },
      });
      vi.spyOn(container, "getBoundingClientRect").mockReturnValue(
        new DOMRect(0, 0, 700, 500),
      );

      // Simulate sections positioned so codex crosses the 64px top threshold
      APP_IDS.forEach((id, idx) => {
        const el = view.container.querySelector<HTMLElement>(
          `#app-config-${id}`,
        )!;
        vi.spyOn(el, "getBoundingClientRect").mockImplementation(() => {
          const top = idx * 120 - container.scrollTop;
          return new DOMRect(0, top, 700, 100);
        });
      });

      const nav = screen.getByRole("navigation", {
        name: "settings.appConfig.quickJump",
      });

      // Scroll to codex (idx = 2, offset = 240; at scrollTop = 200, top = 40 <= 64)
      container.scrollTop = 200;
      fireEvent.scroll(container);
      act(() => {
        advanceFrames(1);
      });

      expect(nav.querySelector('button[data-app-nav="codex"]')).toHaveAttribute(
        "aria-current",
        "location",
      );

      // Scroll to bottom -> selects the last app
      const lastApp = APP_IDS[APP_IDS.length - 1];
      container.scrollTop = 1500;
      fireEvent.scroll(container);
      act(() => {
        advanceFrames(1);
      });

      expect(
        nav.querySelector(`button[data-app-nav="${lastApp}"]`),
      ).toHaveAttribute("aria-current", "location");
    });

    it("supports Arrow, Home, and End keyboard navigation in the side selector", () => {
      renderSettingsPage({ section: "appConfig" });
      const nav = screen.getByRole("navigation", {
        name: "settings.appConfig.quickJump",
      });
      const buttons = within(nav).getAllByRole("button");

      buttons[0].focus();
      expect(document.activeElement).toBe(buttons[0]);

      fireEvent.keyDown(buttons[0], { key: "ArrowDown" });
      expect(document.activeElement).toBe(buttons[1]);

      fireEvent.keyDown(buttons[1], { key: "ArrowUp" });
      expect(document.activeElement).toBe(buttons[0]);

      fireEvent.keyDown(buttons[0], { key: "End" });
      expect(document.activeElement).toBe(buttons[buttons.length - 1]);

      fireEvent.keyDown(buttons[buttons.length - 1], { key: "Home" });
      expect(document.activeElement).toBe(buttons[0]);
    });

    it("keeps all apps configurable while grouping visible apps above hidden/uninstalled apps", () => {
      const installedMap = Object.fromEntries(
        APP_IDS.map((id) => [id, id === "codex" || id === "pi"]),
      ) as Record<(typeof APP_IDS)[number], boolean>;
      writeInstalledAppsCache(installedMap);

      settingsMock = createSettingsMock({
        settings: {
          ...savedSettings,
          appOrder: ["pi", "codex", "claude"],
        },
      });
      const { container, rerenderWith } = renderSettingsPage({
        section: "appConfig",
      });

      const baseOrder = orderAppIds(["pi", "codex", "claude"]);
      const defaultExpectedOrder = [
        "pi",
        "codex",
        ...baseOrder.filter((id) => id !== "pi" && id !== "codex"),
      ];

      // All 19 apps remain configurable (e.g. WSL directory override before detection),
      // with visible apps above the separator and hidden/uninstalled apps below it.
      const defaultSectionIds = Array.from(
        container.querySelectorAll('section[id^="app-config-"]'),
      ).map((el) => el.id.replace("app-config-", ""));
      expect(defaultSectionIds).toEqual(defaultExpectedOrder);

      const defaultNav = screen.getByRole("navigation", {
        name: "settings.appConfig.quickJump",
      });
      const defaultButtons = within(defaultNav).getAllByRole("button");
      expect(
        defaultButtons.map((button) => button.getAttribute("data-app-nav")),
      ).toEqual(defaultExpectedOrder);
      const defaultSeparator = within(defaultNav).getByRole("separator");
      expect(
        defaultButtons[1].compareDocumentPosition(defaultSeparator) &
          Node.DOCUMENT_POSITION_FOLLOWING,
      ).toBeTruthy();
      expect(
        defaultSeparator.compareDocumentPosition(defaultButtons[2]) &
          Node.DOCUMENT_POSITION_FOLLOWING,
      ).toBeTruthy();

      // Manually enabling an uninstalled app (claude) moves it above the separator.
      settingsMock = createSettingsMock({
        settings: {
          ...savedSettings,
          appOrder: ["pi", "codex", "claude"],
          manualVisibleApps: ["claude"],
        },
      });
      rerenderWith({ section: "appConfig" });

      const expectedOrder = [
        "pi",
        "codex",
        "claude",
        ...baseOrder.filter(
          (id) => id !== "pi" && id !== "codex" && id !== "claude",
        ),
      ];
      const sectionIds = Array.from(
        container.querySelectorAll('section[id^="app-config-"]'),
      ).map((el) => el.id.replace("app-config-", ""));
      expect(sectionIds).toEqual(expectedOrder);

      const nav = screen.getByRole("navigation", {
        name: "settings.appConfig.quickJump",
      });
      const buttons = within(nav).getAllByRole("button");
      expect(
        buttons.map((button) => button.getAttribute("data-app-nav")),
      ).toEqual(expectedOrder);
      expect(buttons[0]).toHaveAttribute("aria-current", "location");

      const separator = within(nav).getByRole("separator");
      expect(separator).toBeInTheDocument();

      // Visible apps (pi, codex, claude) precede the separator; hidden uninstalled apps follow it
      const lastVisibleBtn = buttons[2];
      const firstHiddenBtn = buttons[3];
      expect(
        lastVisibleBtn.compareDocumentPosition(separator) &
          Node.DOCUMENT_POSITION_FOLLOWING,
      ).toBeTruthy();
      expect(
        separator.compareDocumentPosition(firstHiddenBtn) &
          Node.DOCUMENT_POSITION_FOLLOWING,
      ).toBeTruthy();

      lastVisibleBtn.focus();
      fireEvent.keyDown(lastVisibleBtn, { key: "ArrowDown" });
      expect(document.activeElement).toBe(firstHiddenBtn);

      // Scrollspy tracks the grouped list (bottom reaches last item in expectedOrder)
      const scrollContainer =
        container.querySelector<HTMLDivElement>("#main-content")!;
      Object.defineProperties(scrollContainer, {
        clientHeight: { value: 500, configurable: true },
        scrollHeight: { value: 2000, configurable: true },
      });
      scrollContainer.scrollTop = 1500;
      fireEvent.scroll(scrollContainer);
      act(() => {
        advanceFrames(1);
      });
      expect(buttons[buttons.length - 1]).toHaveAttribute(
        "aria-current",
        "location",
      );
    });

    it("keeps one fallback app above the separator in appConfig when 0 apps are installed", () => {
      const installedMap = Object.fromEntries(
        APP_IDS.map((id) => [id, false]),
      ) as Record<(typeof APP_IDS)[number], boolean>;
      writeInstalledAppsCache(installedMap);

      settingsMock = createSettingsMock({
        settings: {
          ...savedSettings,
          appOrder: ["codex", "claude"],
        },
      });
      const { container } = renderSettingsPage({ section: "appConfig" });

      const sectionIds = Array.from(
        container.querySelectorAll('section[id^="app-config-"]'),
      ).map((el) => el.id.replace("app-config-", ""));
      expect(sectionIds[0]).toBe("codex");
      expect(sectionIds).toHaveLength(APP_IDS.length);

      const nav = screen.getByRole("navigation", {
        name: "settings.appConfig.quickJump",
      });
      const buttons = within(nav).getAllByRole("button");
      const separator = within(nav).getByRole("separator");
      expect(buttons[0]).toHaveAttribute("data-app-nav", "codex");
      expect(
        buttons[0].compareDocumentPosition(separator) &
          Node.DOCUMENT_POSITION_FOLLOWING,
      ).toBeTruthy();
      expect(
        separator.compareDocumentPosition(buttons[1]) &
          Node.DOCUMENT_POSITION_FOLLOWING,
      ).toBeTruthy();
    });

    it("shows top/bottom overflow cues and step-scrolls when the dock overflows", () => {
      renderSettingsPage({ section: "appConfig" });
      const nav = screen.getByRole("navigation", {
        name: "settings.appConfig.quickJump",
      });
      Object.defineProperties(nav, {
        clientHeight: { value: 200, configurable: true },
        scrollHeight: { value: 540, configurable: true },
      });

      fireEvent.scroll(nav);
      expect(
        screen.queryByRole("button", { name: "settings.appConfig.scrollUp" }),
      ).not.toBeInTheDocument();
      const downBtn = screen.getByRole("button", {
        name: "settings.appConfig.scrollDown",
      });
      expect(downBtn).toBeInTheDocument();

      // Ensure stepScroll updates scrollTop cleanly even if jsdom defines a no-op scrollBy
      nav.scrollBy = undefined as unknown as typeof nav.scrollBy;
      fireEvent.click(downBtn);
      expect(nav.scrollTop).toBe(112);
      expect(
        screen.getByRole("button", { name: "settings.appConfig.scrollUp" }),
      ).toBeInTheDocument();

      nav.scrollTop = 340;
      fireEvent.scroll(nav);
      expect(
        screen.queryByRole("button", { name: "settings.appConfig.scrollDown" }),
      ).not.toBeInTheDocument();
    });

    it("cancels pending jump frames and listeners when SettingsPage unmounts mid-scroll", () => {
      const view = renderSettingsPage({ section: "appConfig" });
      const container =
        view.container.querySelector<HTMLDivElement>("#main-content")!;
      const target =
        view.container.querySelector<HTMLElement>("#app-config-pi")!;
      Object.defineProperties(container, {
        clientHeight: { value: 500 },
        scrollHeight: { value: 1500 },
      });
      vi.spyOn(container, "getBoundingClientRect").mockReturnValue(
        new DOMRect(0, 0, 700, 500),
      );
      vi.spyOn(target, "getBoundingClientRect").mockReturnValue(
        new DOMRect(0, 824, 700, 100),
      );
      const animate = vi.fn();
      target.animate = animate;

      const nav = screen.getByRole("navigation", {
        name: "settings.appConfig.quickJump",
      });
      const piBtn = nav.querySelector<HTMLButtonElement>(
        'button[data-app-nav="pi"]',
      )!;
      fireEvent.click(piBtn);
      advanceFrames(2);
      expect(container.scrollTop).toBeGreaterThan(0);
      const scrollTopAtUnmount = container.scrollTop;

      view.unmount();
      advanceFrames(12);
      expect(container.scrollTop).toBe(scrollTopAtUnmount);
      expect(animate).not.toHaveBeenCalled();
    });
  });
});
