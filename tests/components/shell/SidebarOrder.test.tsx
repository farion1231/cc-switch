import { QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Sidebar } from "@/components/shell/Sidebar";
import { DEFAULT_VISIBLE_APPS, orderAppIds } from "@/config/appConfig";
import { APP_IDS } from "@/config/appSpecs";
import { writeInstalledAppsCache } from "@/hooks/useAppDisplayOrder";
import type { Settings, VisibleApps } from "@/types";
import { createTestQueryClient } from "../../utils/testQueryClient";

vi.mock("@/lib/platform", () => ({
  isMac: () => false,
  DRAG_REGION_ATTR: {},
  DRAG_REGION_STYLE: {},
}));

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string) => key,
    i18n: { resolvedLanguage: "en", language: "en" },
  }),
}));

vi.mock("@/contexts/UpdateContext", () => ({
  useUpdate: () => ({ hasUpdate: false, updateInfo: null }),
}));

vi.mock("@/hooks/useSidebarStatus", () => ({
  useSidebarStatus: () => ({
    appStatus: () => ({ mode: "direct", alert: false }),
    todayCost: 0,
    todayTokens: 0,
    todayRequests: 0,
    todayHitRate: 0,
    authNeedsAttention: false,
  }),
}));

const scope = vi.hoisted(() => ({ hidden: new Set<string>() }));
vi.mock("@/components/apps/useToolManagement", async (importOriginal) => {
  const original =
    await importOriginal<
      typeof import("@/components/apps/useToolManagement")
    >();
  return {
    ...original,
    useToolInstallState: () => ({
      ...original.useToolInstallState(),
      hiddenApps: scope.hidden,
    }),
  };
});

const renderSidebar = (
  settings: Partial<Settings>,
  visibleApps: VisibleApps = DEFAULT_VISIBLE_APPS,
) => {
  const client = createTestQueryClient();
  client.setQueryDefaults(["settings"], { staleTime: Infinity });
  client.setQueryData(["settings"], settings);
  return render(
    <QueryClientProvider client={client}>
      <Sidebar
        activeApp="claude"
        view="providers"
        visibleApps={visibleApps}
        settingsSection="general"
        onSelectApp={vi.fn()}
        onSelectPage={vi.fn()}
        onSelectSettingsSection={vi.fn()}
        onExitSettings={vi.fn()}
      />
    </QueryClientProvider>,
  );
};

describe("Sidebar app ordering", () => {
  beforeEach(() => {
    localStorage.setItem("cc-switch-sidebar-collapsed", "false");
  });

  afterEach(() => {
    scope.hidden = new Set();
    localStorage.removeItem("cc-switch-sidebar-collapsed");
  });

  it("shows the intersection of the Apps selection and saved sidebar switches, including after restore", () => {
    const switches = { ...DEFAULT_VISIBLE_APPS, dsh: false };
    scope.hidden = new Set(
      APP_IDS.filter((id) => id !== "codex" && id !== "dsh"),
    );
    const sidebar = renderSidebar({}, switches);
    const ids = () =>
      Array.from(
        screen
          .getByRole("group", { name: "nav.appsGroup" })
          .querySelectorAll("[data-app-glyph]"),
        (element) => element.getAttribute("data-app-glyph"),
      );
    expect(ids()).toEqual(["codex"]);
    sidebar.unmount();
    scope.hidden = new Set();
    renderSidebar({}, switches);
    expect(ids()).toContain("claude");
    expect(ids()).not.toContain("dsh");
  });

  it("keeps the Apps entry available with an empty app list", () => {
    scope.hidden = new Set(APP_IDS);
    renderSidebar({});
    expect(
      within(
        screen.getByRole("group", { name: "nav.appsGroup" }),
      ).queryAllByRole("button"),
    ).toHaveLength(0);
    expect(screen.getByRole("button", { name: "nav.apps" })).toBeEnabled();
  });

  it("matches AppsPage order: installed visible apps first in appOrder, then uninstalled visible apps", () => {
    const installedMap = Object.fromEntries(
      APP_IDS.map((id) => [id, id === "pi" || id === "codex"]),
    ) as Record<(typeof APP_IDS)[number], boolean>;
    writeInstalledAppsCache(installedMap);

    const visibleApps: VisibleApps = {
      ...DEFAULT_VISIBLE_APPS,
      "claude-desktop": false,
    };
    const appOrder = ["pi", "codex", "claude"];

    renderSidebar({ appOrder }, visibleApps);

    const appsGroup = screen.getByRole("group", { name: "nav.appsGroup" });
    const renderedIds = within(appsGroup)
      .getAllByRole("button")
      .map((button) =>
        button
          .querySelector("[data-app-glyph]")
          ?.getAttribute("data-app-glyph"),
      );

    const baseOrder = orderAppIds(appOrder).filter((id) => visibleApps[id]);
    const expectedOrder = [
      ...baseOrder.filter((id) => installedMap[id]),
      ...baseOrder.filter((id) => !installedMap[id]),
    ];
    expect(renderedIds).toEqual(expectedOrder);
  });

  it("falls back to appOrder when installation status has not been cached yet", () => {
    const appOrder = ["gemini", "codex", "claude"];
    renderSidebar({ appOrder });

    const appsGroup = screen.getByRole("group", { name: "nav.appsGroup" });
    const renderedIds = within(appsGroup)
      .getAllByRole("button")
      .map((button) =>
        button
          .querySelector("[data-app-glyph]")
          ?.getAttribute("data-app-glyph"),
      );

    expect(renderedIds).toEqual(orderAppIds(appOrder));
  });

  it("reactively re-orders an already mounted Sidebar when writeInstalledAppsCache updates", () => {
    const appOrder = ["pi", "codex", "claude"];
    renderSidebar({ appOrder });

    const appsGroup = screen.getByRole("group", { name: "nav.appsGroup" });
    const getIds = () =>
      within(appsGroup)
        .getAllByRole("button")
        .map((button) =>
          button
            .querySelector("[data-app-glyph]")
            ?.getAttribute("data-app-glyph"),
        );

    expect(getIds()).toEqual(orderAppIds(appOrder));

    const installedMap = Object.fromEntries(
      APP_IDS.map((id) => [id, id === "claude"]),
    ) as Record<(typeof APP_IDS)[number], boolean>;

    act(() => {
      writeInstalledAppsCache(installedMap);
    });

    const baseOrder = orderAppIds(appOrder);
    expect(getIds()).toEqual([
      "claude",
      ...baseOrder.filter((id) => id !== "claude"),
    ]);
  });
});
