import { QueryClientProvider, type QueryClient } from "@tanstack/react-query";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { settingsApi } from "@/lib/api";
import type { Settings } from "@/types";
import { http, HttpResponse } from "msw";
import { server } from "../msw/server";
import { getSettings, setSettings } from "../msw/state";
import { createTestQueryClient } from "../utils/testQueryClient";

const mocks = vi.hoisted(() => ({
  toastSuccess: vi.fn(),
  toastError: vi.fn(),
}));

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, options?: Record<string, string>) => {
      const value = options?.name ?? options?.apps ?? options?.app;
      return value ? `${key}:${value}` : key;
    },
  }),
}));
vi.mock("sonner", () => ({
  toast: { success: mocks.toastSuccess, error: mocks.toastError },
}));

import { FeatureToggles } from "@/components/settings/FeatureToggles";

let client: QueryClient;

// 设置走 mock 后端（tests/msw）：名单以它盘上的为准，和真的一样
const renderToggles = async (settings: Partial<Settings>) => {
  setSettings(settings);
  client = createTestQueryClient();
  render(
    <QueryClientProvider client={client}>
      <FeatureToggles />
    </QueryClientProvider>,
  );
  await waitFor(() =>
    expect(screen.getByRole("switch", { name: "MCP" })).toBeEnabled(),
  );
};

const cached = () =>
  client.getQueryData<Settings>(["settings"])?.disabledFeatures;

describe("FeatureToggles", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("lists every feature, on unless the settings say otherwise", async () => {
    await renderToggles({ disabledFeatures: ["sessions"] });
    const names = screen
      .getAllByRole("switch")
      .map((item) => item.getAttribute("aria-label"));
    expect(names).toEqual([
      "MCP",
      "nav.skills",
      "nav.prompts",
      "nav.plugins",
      "nav.sessions",
      "nav.auth",
      "nav.usage",
      "mode.names.route",
      "mode.names.stack",
    ]);
    expect(screen.getByRole("switch", { name: "MCP" })).toBeChecked();
    expect(
      screen.getByRole("switch", { name: "nav.sessions" }),
    ).not.toBeChecked();
  });

  it("turns a feature off through its own command and says what stays behind", async () => {
    await renderToggles({});
    const invalidate = vi.spyOn(client, "invalidateQueries");
    await userEvent.click(screen.getByRole("switch", { name: "MCP" }));

    await waitFor(() =>
      expect(mocks.toastSuccess).toHaveBeenCalledWith(
        "settings.features.turnedOff:MCP",
        { description: "settings.features.offDesc.mcp" },
      ),
    );
    expect(getSettings().disabledFeatures).toEqual(["mcp"]);
    expect(cached()).toEqual(["mcp"]);
    expect(screen.getByRole("switch", { name: "MCP" })).not.toBeChecked();
    // 关掉只刷新设置
    expect(invalidate).toHaveBeenCalledWith({ queryKey: ["settings"] });
  });

  it("re-reads everything after turning a feature back on", async () => {
    await renderToggles({ disabledFeatures: ["skills", "usage"] });
    const invalidate = vi.spyOn(client, "invalidateQueries");
    await userEvent.click(screen.getByRole("switch", { name: "nav.usage" }));

    await waitFor(() =>
      expect(mocks.toastSuccess).toHaveBeenCalledWith(
        "settings.features.turnedOn:nav.usage",
      ),
    );
    expect(getSettings().disabledFeatures).toEqual(["skills"]);
    expect(cached()).toEqual(["skills"]);
    // 后端补了导入和同步：不带过滤条件，全部重读
    expect(invalidate).toHaveBeenCalledWith(undefined);
  });

  it("puts the switch back when the backend refuses", async () => {
    await renderToggles({ disabledFeatures: ["usage"] });
    vi.spyOn(settingsApi, "setFeatureEnabled").mockRejectedValueOnce(
      new Error("refused"),
    );
    await userEvent.click(screen.getByRole("switch", { name: "nav.prompts" }));

    await waitFor(() => expect(mocks.toastError).toHaveBeenCalled());
    expect(cached()).toEqual(["usage"]);
    expect(getSettings().disabledFeatures).toEqual(["usage"]);
    expect(screen.getByRole("switch", { name: "nav.prompts" })).toBeChecked();
    expect(mocks.toastSuccess).not.toHaveBeenCalled();
  });

  const mockModes = (modes: Record<string, string>) =>
    server.use(
      http.post("http://tauri.local/get_app_mode", async ({ request }) => {
        const { appType } = (await request.json()) as { appType: string };
        return HttpResponse.json({
          mode: modes[appType] ?? "direct",
          attached: appType in modes,
          routeProviderId: null,
          directProviderId: null,
        });
      }),
    );
  const row = (name: string) => screen.getByRole("switch", { name });

  it("leaves out the back-to-direct note while no app uses the mode", async () => {
    mockModes({ claude: "direct", codex: "direct" });
    await renderToggles({});
    await waitFor(() =>
      expect(client.getQueryData(["providers", "codex", "mode"])).toBeTruthy(),
    );
    expect(
      screen.queryByText("settings.features.willLeaveRoute"),
    ).not.toBeInTheDocument();
  });

  it("says what turning routing off does, then names the apps that went back", async () => {
    mockModes({ claude: "route", codex: "stack" });
    await renderToggles({});
    const leaving = "Claude CodemcpPage.listSeparatorCodex";
    // 有应用在用时，路由、聚合各一句固定的说明，不列应用
    expect(
      screen.getAllByText("settings.features.willLeaveRoute"),
    ).toHaveLength(2);
    await waitFor(() =>
      expect(client.getQueryData(["providers", "codex", "mode"])).toBeTruthy(),
    );

    const invalidate = vi.spyOn(client, "invalidateQueries");
    await userEvent.click(row("mode.names.route"));
    await waitFor(() => expect(mocks.toastSuccess).toHaveBeenCalled());
    const { description } = mocks.toastSuccess.mock.calls[0][1];
    expect(description).toContain(`settings.features.leftRoute:${leaving}`);
    expect(description).toContain("mode.toast.restartHint:Codex");
    expect(description).toContain("settings.features.offDesc.routing");
    // 应用的模式和供应商都变了，全部重读
    expect(invalidate).toHaveBeenCalledWith(undefined);
  });

  it("locks aggregation while routing is off and restores it afterwards", async () => {
    await renderToggles({ disabledFeatures: ["routing"] });
    expect(row("mode.names.stack")).not.toBeChecked();
    expect(row("mode.names.stack")).toBeDisabled();
    screen.getByText("settings.features.stackNeedsRouting");

    await userEvent.click(row("mode.names.route"));
    await waitFor(() => expect(row("mode.names.stack")).toBeEnabled());
    expect(row("mode.names.stack")).toBeChecked();
    expect(getSettings().disabledFeatures).toBeUndefined();
  });
});
