import {
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";
import type { Provider } from "@/types";
import type { AppMode } from "@/types/proxy";
import { resetDismissedCodexStaleRevision } from "@/components/providers/mode/codexStaleDismiss";
import { SwitchModePanel } from "@/components/providers/mode/SwitchModePanel";
import { server } from "../msw/server";
import { getSettings, setSettings } from "../msw/state";
import { createTestQueryClient } from "../utils/testQueryClient";
import type { AppIdWith } from "@/config/appSpecs";

vi.mock("sonner", () => ({
  toast: {
    success: vi.fn(),
    info: vi.fn(),
    warning: vi.fn(),
    error: vi.fn(),
  },
}));

// 只关心模式层：卡片画成按钮，按 presentation 的 key 找；「更多」菜单里的项加 menu- 前缀
vi.mock("@/components/providers/ProviderCard", () => ({
  ProviderCard: ({ provider, presentation }: any) => (
    <div data-testid={`card-${provider.id}`}>
      {presentation.buttons.map((button: any) => (
        <button
          key={button.key}
          data-testid={`${button.key}-${provider.id}`}
          disabled={Boolean(button.disabledReason)}
          onClick={button.onClick}
        >
          {button.label}
        </button>
      ))}
      {(presentation.menuItems ?? []).map((item: any) => (
        <button
          key={item.key}
          data-testid={`menu-${item.key}-${provider.id}`}
          disabled={Boolean(item.disabledReason)}
          onClick={item.onSelect}
        >
          {item.label}
        </button>
      ))}
    </div>
  ),
}));

vi.mock("@/hooks/useStreamCheck", () => ({
  useStreamCheck: () => ({ checkProvider: vi.fn(), isChecking: () => false }),
}));

const TAURI_ENDPOINT = "http://tauri.local";

const provider = (id: string): Provider => ({
  id,
  name: id,
  settingsConfig: {},
});

function mockMode(
  mode: AppMode,
  routeProviderId: string | null,
  directProviderId: string | null = routeProviderId,
) {
  server.use(
    http.post(`${TAURI_ENDPOINT}/get_app_mode`, () =>
      HttpResponse.json({
        mode,
        attached: mode !== "direct",
        routeProviderId,
        directProviderId,
      }),
    ),
    http.post(`${TAURI_ENDPOINT}/get_proxy_status`, () =>
      HttpResponse.json({ running: true }),
    ),
  );
}

function renderPanel(
  app: AppIdWith<"routeMode">,
  providers: Record<string, Provider>,
  onSwitch = vi.fn(),
) {
  const queryClient = createTestQueryClient();
  const statusSlot = document.createElement("div");
  const view = render(
    <QueryClientProvider client={queryClient}>
      <div
        data-testid="connection-header"
        ref={(node) => {
          node?.appendChild(statusSlot);
        }}
      />
      <SwitchModePanel
        app={app}
        statusSlot={statusSlot}
        providers={providers}
        currentProviderId={Object.keys(providers)[0] ?? ""}
        isLoading={false}
        onSwitch={onSwitch}
        onOpenRoutingSettings={vi.fn()}
        onEdit={vi.fn()}
        onDelete={vi.fn()}
        onDuplicate={vi.fn()}
        onOpenWebsite={vi.fn()}
      />
    </QueryClientProvider>,
  );
  return { ...view, queryClient };
}

beforeEach(() => {
  resetDismissedCodexStaleRevision();
  vi.mocked(toast.info).mockClear();
  vi.mocked(toast.success).mockClear();
  // jsdom 没有 scrollIntoView，确认框里的下拉打开时会调
  Element.prototype.scrollIntoView = vi.fn();
});

describe("SwitchModePanel — Stack mode", () => {
  it("opens the Codex aggregation settings from the Stack tab only", async () => {
    const user = userEvent.setup();
    mockMode("stack", "route");
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_proxy_stack`, () =>
        HttpResponse.json({
          active: true,
          members: [
            { providerId: "route", modelIds: [], route: true },
            {
              providerId: "deepseek",
              modelIds: ["ccs-deepseek/deepseek-v4-flash"],
              route: false,
            },
          ],
          subagentModels: [
            {
              id: "gpt-official",
              providerId: "route",
              displayName: "GPT Official",
              efforts: ["high"],
            },
            {
              id: "ccs-deepseek/deepseek-v4-flash",
              providerId: "deepseek",
              displayName: "DeepSeek V4 Flash（deepseek）",
              efforts: ["high"],
            },
          ],
        }),
      ),
    );
    renderPanel("codex", {
      route: { ...provider("route"), category: "official" },
      deepseek: provider("deepseek"),
    });

    await user.click(
      await screen.findByRole("button", { name: "mode.stackSettings.title" }),
    );
    expect(
      await screen.findByRole("combobox", {
        name: "mode.stackSettings.subagentModel",
      }),
    ).toBeInTheDocument();
    await user.click(
      screen.getByRole("combobox", {
        name: "mode.stackSettings.subagentModel",
      }),
    );
    await user.click(
      await screen.findByRole("option", { name: "GPT Official" }),
    );
    await waitFor(() =>
      expect(
        screen.getByRole("combobox", {
          name: "mode.stackSettings.subagentModel",
        }),
      ).toHaveTextContent("GPT Official"),
    );
  });

  it("has no aggregation settings for Claude Code", async () => {
    mockMode("stack", "route");
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_proxy_stack`, () =>
        HttpResponse.json({
          active: true,
          members: [{ providerId: "route", modelIds: ["m"], route: true }],
        }),
      ),
    );
    renderPanel("claude", { route: provider("route") });

    await screen.findByTestId("card-route");
    expect(
      screen.queryByRole("button", { name: "mode.stackSettings.title" }),
    ).not.toBeInTheDocument();
  });

  it("opens tier binding settings in Claude aggregation", async () => {
    mockMode("stack", "route");
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_proxy_stack`, () =>
        HttpResponse.json({
          active: true,
          members: [
            {
              providerId: "route",
              modelIds: ["ccs-claude-route--m"],
              route: true,
            },
          ],
          roleBindings: {},
          roleCandidates: [
            {
              providerId: "route",
              modelId: "ccs-claude-route--m",
              providerName: "Route",
              name: "Model",
              displayName: "Model（route）",
            },
          ],
        }),
      ),
    );
    renderPanel("claude", { route: provider("route") });
    fireEvent.click(
      await screen.findByRole("button", { name: "mode.stackSettings.title" }),
    );
    expect(
      await screen.findByText("mode.roleBindingsTitle"),
    ).toBeInTheDocument();
    expect(screen.getAllByRole("combobox")).toHaveLength(4);
    for (const role of ["Haiku", "Sonnet", "Opus", "Fable"]) {
      expect(screen.getByText(role)).toBeVisible();
    }
  });

  it("saves a selected tier model and leaves other tiers on default", async () => {
    mockMode("stack", "route");
    const calls: unknown[] = [];
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_proxy_stack`, () =>
        HttpResponse.json({
          active: true,
          members: [
            {
              providerId: "route",
              modelIds: ["ccs-claude-route--m"],
              route: true,
            },
            {
              providerId: "kimi",
              modelIds: ["ccs-claude-kimi--k3"],
              route: false,
            },
          ],
          roleBindings: {},
          roleCandidates: [
            {
              providerId: "kimi",
              modelId: "ccs-claude-kimi--k3",
              providerName: "Kimi",
              name: "K3",
              displayName: "K3（Kimi）",
            },
          ],
        }),
      ),
      http.post(
        `${TAURI_ENDPOINT}/set_proxy_stack_role_bindings`,
        async ({ request }) => {
          calls.push(await request.json());
          return HttpResponse.json(null);
        },
      ),
    );
    renderPanel("claude", { route: provider("route"), kimi: provider("kimi") });
    fireEvent.click(
      await screen.findByRole("button", { name: "mode.stackSettings.title" }),
    );
    fireEvent.click(await screen.findByRole("combobox", { name: "Opus" }));
    fireEvent.click(await screen.findByRole("option", { name: "K3" }));
    fireEvent.click(screen.getByRole("button", { name: "common.save" }));
    await waitFor(() =>
      expect(calls).toEqual([
        {
          appType: "claude",
          bindings: {
            opus: { providerId: "kimi", modelId: "ccs-claude-kimi--k3" },
          },
        },
      ]),
    );
    // 重写契约会清掉 `/model` 的选择，要提示重新选
    await waitFor(() =>
      expect(toast.success).toHaveBeenCalledWith(
        "provider.roleBindingsSaved",
        expect.objectContaining({
          description: "provider.stackReselectHint",
        }),
      ),
    );
  });

  it("shows the model each unbound tier uses, groups choices by provider and resets", async () => {
    mockMode("stack", "route");
    const calls: unknown[] = [];
    const candidate = (providerId: string, providerName: string) => ({
      providerId,
      providerName,
      modelId: `ccs-claude-${providerId}--k3`,
      name: "K3",
      displayName: `K3（${providerName}）`,
    });
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_proxy_stack`, () =>
        HttpResponse.json({
          active: true,
          members: [
            {
              providerId: "route",
              modelIds: ["ccs-claude-route--k3"],
              route: true,
            },
            {
              providerId: "kimi",
              modelIds: ["ccs-claude-kimi--k3"],
              route: false,
            },
          ],
          roleBindings: {
            opus: { providerId: "kimi", modelId: "ccs-claude-kimi--k3" },
          },
          roleDefaults: { haiku: "K3 Mini", sonnet: "K3", opus: "K3" },
          roleCandidates: [
            candidate("route", "Route"),
            candidate("kimi", "Kimi"),
          ],
        }),
      ),
      http.post(
        `${TAURI_ENDPOINT}/set_proxy_stack_role_bindings`,
        async ({ request }) => {
          calls.push(await request.json());
          return HttpResponse.json(null);
        },
      ),
    );
    renderPanel("claude", { route: provider("route"), kimi: provider("kimi") });
    fireEvent.click(
      await screen.findByRole("button", { name: "mode.stackSettings.title" }),
    );
    // 两家的模型同名：收起时要看得出是哪一家的。
    const opus = await screen.findByRole("combobox", { name: "Opus" });
    await waitFor(() => expect(opus).toHaveTextContent("K3（Kimi）"));
    // t() 在测试里返回 key：有默认模型的用带模型名的文案，没有的退回「跟随默认」。
    expect(screen.getByRole("combobox", { name: "Haiku" })).toHaveTextContent(
      "mode.roleBindingDefaultModel",
    );
    expect(screen.getByRole("combobox", { name: "Fable" }).textContent).toBe(
      "mode.roleBindingDefault",
    );

    fireEvent.click(screen.getByRole("combobox", { name: "Haiku" }));
    const kimi = await screen.findByRole("group", { name: "Kimi" });
    expect(screen.getByRole("group", { name: "Route" })).toBeInTheDocument();
    fireEvent.click(within(kimi).getByRole("option", { name: "K3" }));
    expect(screen.getByRole("combobox", { name: "Haiku" })).toHaveTextContent(
      "K3（Kimi）",
    );

    const reset = screen.getByRole("button", {
      name: "mode.roleBindingsReset",
    });
    fireEvent.click(reset);
    expect(reset).toBeDisabled();
    fireEvent.click(screen.getByRole("button", { name: "common.save" }));
    await waitFor(() =>
      expect(calls).toEqual([{ appType: "claude", bindings: {} }]),
    );
  });

  it("waits for refreshed bindings before allowing a saved sheet to reopen", async () => {
    mockMode("stack", "route");
    const target = { providerId: "kimi", modelId: "ccs-claude-kimi--k3" };
    let saved = false;
    let resolveRefresh: (() => void) | undefined;
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_proxy_stack`, async () => {
        if (saved) {
          await new Promise<void>((resolve) => {
            resolveRefresh = resolve;
          });
        }
        return HttpResponse.json({
          active: true,
          members: [
            {
              providerId: "route",
              modelIds: ["ccs-claude-route--m"],
              route: true,
            },
            { providerId: "kimi", modelIds: [target.modelId], route: false },
          ],
          roleBindings: saved ? { opus: target } : {},
          roleCandidates: [
            {
              ...target,
              providerName: "Kimi",
              name: "K3",
              displayName: "K3（Kimi）",
            },
          ],
        });
      }),
      http.post(`${TAURI_ENDPOINT}/set_proxy_stack_role_bindings`, () => {
        saved = true;
        return HttpResponse.json(null);
      }),
    );
    renderPanel("claude", { route: provider("route"), kimi: provider("kimi") });
    fireEvent.click(
      await screen.findByRole("button", { name: "mode.stackSettings.title" }),
    );
    fireEvent.click(await screen.findByRole("combobox", { name: "Opus" }));
    fireEvent.click(await screen.findByRole("option", { name: "K3" }));
    fireEvent.click(screen.getByRole("button", { name: "common.save" }));
    await waitFor(() => expect(resolveRefresh).toBeDefined());
    expect(screen.getByText("mode.roleBindingsTitle")).toBeInTheDocument();
    // 保存完面板就关，这时再改会丢
    for (const select of screen.getAllByRole("combobox")) {
      expect(select).toBeDisabled();
    }
    resolveRefresh?.();
    await waitFor(() =>
      expect(
        screen.queryByText("mode.roleBindingsTitle"),
      ).not.toBeInTheDocument(),
    );
    fireEvent.click(
      screen.getByRole("button", { name: "mode.stackSettings.title" }),
    );
    expect(
      await screen.findByRole("combobox", { name: "Opus" }),
    ).toHaveTextContent("K3（Kimi）");
  });

  it("preserves saved tiers when refreshing the stack fails before reopening", async () => {
    mockMode("stack", "route");
    const target = { providerId: "kimi", modelId: "ccs-claude-kimi--k3" };
    const calls: Record<string, unknown>[] = [];
    let savedBindings: Record<string, typeof target> = {};
    let failRefresh = false;
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_proxy_stack`, () =>
        failRefresh
          ? HttpResponse.json({ error: "read failed" }, { status: 500 })
          : HttpResponse.json({
              active: true,
              members: [
                { providerId: "route", modelIds: [], route: true },
                {
                  providerId: "kimi",
                  modelIds: [target.modelId],
                  route: false,
                },
              ],
              roleBindings: savedBindings,
              roleCandidates: [
                {
                  ...target,
                  providerName: "Kimi",
                  name: "K3",
                  displayName: "K3（Kimi）",
                },
              ],
            }),
      ),
      http.post(
        `${TAURI_ENDPOINT}/set_proxy_stack_role_bindings`,
        async ({ request }) => {
          const call = (await request.json()) as {
            bindings: Record<string, typeof target>;
          };
          calls.push(call);
          savedBindings = call.bindings;
          failRefresh = true;
          return HttpResponse.json(null);
        },
      ),
    );
    renderPanel("claude", { route: provider("route"), kimi: provider("kimi") });
    fireEvent.click(
      await screen.findByRole("button", { name: "mode.stackSettings.title" }),
    );
    fireEvent.click(await screen.findByRole("combobox", { name: "Opus" }));
    fireEvent.click(await screen.findByRole("option", { name: "K3" }));
    fireEvent.click(screen.getByRole("button", { name: "common.save" }));
    await waitFor(() =>
      expect(
        screen.queryByText("mode.roleBindingsTitle"),
      ).not.toBeInTheDocument(),
    );
    fireEvent.click(
      screen.getByRole("button", { name: "mode.stackSettings.title" }),
    );
    expect(
      await screen.findByRole("combobox", { name: "Opus" }),
    ).toHaveTextContent("K3（Kimi）");
    fireEvent.click(screen.getByRole("combobox", { name: "Sonnet" }));
    fireEvent.click(await screen.findByRole("option", { name: "K3" }));
    fireEvent.click(screen.getByRole("button", { name: "common.save" }));
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[1]).toMatchObject({
      bindings: { opus: target, sonnet: target },
    });
    expect(savedBindings).toEqual({ opus: target, sonnet: target });
  });

  it("adds and removes Stack members through the backend", async () => {
    mockMode("stack", "route");
    const setCalls: unknown[] = [];
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_proxy_stack`, () =>
        HttpResponse.json({
          active: true,
          members: [
            {
              providerId: "route",
              modelIds: ["m-route"],
              route: true,
              memberModels: 1,
            },
            {
              providerId: "kimi",
              modelIds: ["m-kimi"],
              route: false,
              memberModels: 1,
            },
          ],
        }),
      ),
      http.post(
        `${TAURI_ENDPOINT}/set_proxy_stack_member`,
        async ({ request }) => {
          setCalls.push(await request.json());
          return HttpResponse.json(null);
        },
      ),
    );

    renderPanel("claude", {
      route: provider("route"),
      kimi: provider("kimi"),
      other: provider("other"),
    });

    fireEvent.click(await screen.findByTestId("remove-kimi"));
    fireEvent.click(await screen.findByTestId("add-other"));
    await waitFor(() => expect(setCalls).toHaveLength(2));
    expect(setCalls).toEqual([
      { appType: "claude", providerId: "kimi", enabled: false },
      { appType: "claude", providerId: "other", enabled: true },
    ]);
  });

  it("says why the Codex model list could not be read", async () => {
    mockMode("stack", "route");
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_proxy_stack`, () =>
        HttpResponse.json({
          active: true,
          members: [
            {
              providerId: "route",
              modelIds: [],
              route: true,
              memberModels: 0,
            },
          ],
          notice: "officialModelsUnavailable",
          noticeReasons: ["loginStale", "noCli"],
        }),
      ),
    );
    renderPanel("codex", { route: provider("route") });

    expect(
      await screen.findByText("provider.officialModelsUnavailable"),
    ).toBeInTheDocument();
    expect(
      screen.getByText("provider.officialModelsReason.loginStale"),
    ).toBeInTheDocument();
    expect(
      screen.getByText("provider.officialModelsReason.noCli"),
    ).toBeInTheDocument();
  });

  it("warns about Codex clients on an old model list in every mode", async () => {
    const stack = (active: boolean) =>
      http.post(`${TAURI_ENDPOINT}/get_proxy_stack`, () =>
        HttpResponse.json({
          active,
          members: [
            {
              providerId: "route",
              modelIds: [],
              route: true,
              memberModels: 0,
            },
          ],
          staleClients: { daemon: true, others: false },
        }),
      );

    mockMode("stack", "route");
    server.use(stack(true));
    const view = renderPanel("codex", { route: provider("route") });
    expect(
      await screen.findByText("proxy.stackMode.codexStale.title"),
    ).toBeInTheDocument();
    view.unmount();

    mockMode("route", "route");
    server.use(stack(false));
    renderPanel("codex", { route: provider("route") });
    expect(
      await screen.findByText("proxy.stackMode.codexStale.title"),
    ).toBeInTheDocument();
  });

  it("shows a dismissed Codex stale notice again once the model list changes again", async () => {
    let revision = "r1";
    mockMode("direct", "route");
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_proxy_stack`, () =>
        HttpResponse.json({
          active: false,
          members: [],
          staleClients: { daemon: false, others: true },
          staleRevision: revision,
        }),
      ),
    );
    const { queryClient } = renderPanel("codex", { route: provider("route") });
    await screen.findByText("proxy.stackMode.codexStale.title");
    fireEvent.click(screen.getByRole("button", { name: "common.close" }));
    expect(
      screen.queryByText("proxy.stackMode.codexStale.title"),
    ).not.toBeInTheDocument();

    // 同一份：再拉一次还是关着。
    await queryClient.invalidateQueries({ queryKey: ["providers", "codex"] });
    expect(
      screen.queryByText("proxy.stackMode.codexStale.title"),
    ).not.toBeInTheDocument();

    // 同一个供应商又改了一次目录：同样的客户端，但已经是新的一份。
    revision = "r2";
    await queryClient.invalidateQueries({ queryKey: ["providers", "codex"] });
    expect(
      await screen.findByText("proxy.stackMode.codexStale.title"),
    ).toBeInTheDocument();
  });

  it("keeps a dismissed Codex stale notice dismissed after leaving and reopening Codex", async () => {
    let revision = "r1";
    let acknowledged = 0;
    mockMode("direct", "route");
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_proxy_stack`, () =>
        HttpResponse.json({
          active: false,
          members: [],
          staleClients: { daemon: false, others: true },
          staleRevision: revision,
        }),
      ),
      http.post(`${TAURI_ENDPOINT}/acknowledge_codex_stale_clients`, () => {
        acknowledged += 1;
        return HttpResponse.json(null);
      }),
    );
    const first = renderPanel("codex", { route: provider("route") });
    await screen.findByText("proxy.stackMode.codexStale.title");
    fireEvent.click(screen.getByRole("button", { name: "common.close" }));
    expect(acknowledged).toBe(0);
    first.unmount();

    const again = renderPanel("codex", { route: provider("route") });
    await waitFor(() => {
      expect(
        again.queryClient.getQueryData(["providers", "codex", "stack"]),
      ).toEqual(expect.objectContaining({ staleRevision: "r1" }));
      expect(
        screen.queryByText("proxy.stackMode.codexStale.title"),
      ).not.toBeInTheDocument();
    });

    revision = "r2";
    await again.queryClient.invalidateQueries({
      queryKey: ["providers", "codex"],
    });
    expect(
      await screen.findByText("proxy.stackMode.codexStale.title"),
    ).toBeInTheDocument();
    expect(acknowledged).toBe(0);
  });

  it("keeps a dismissed Codex stale notice dismissed when the mode changes on the same list", async () => {
    let mode: AppMode = "direct";
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_app_mode`, () =>
        HttpResponse.json({
          mode,
          attached: mode !== "direct",
          routeProviderId: "route",
          directProviderId: "route",
        }),
      ),
      http.post(`${TAURI_ENDPOINT}/get_proxy_status`, () =>
        HttpResponse.json({ running: true }),
      ),
      http.post(`${TAURI_ENDPOINT}/get_proxy_stack`, () =>
        HttpResponse.json({
          active: mode === "stack",
          members: [],
          staleClients: { daemon: false, others: true },
          staleRevision: "r1",
        }),
      ),
    );
    const { queryClient } = renderPanel("codex", { route: provider("route") });
    await screen.findByText("proxy.stackMode.codexStale.title");
    fireEvent.click(screen.getByRole("button", { name: "common.close" }));

    mode = "route";
    await queryClient.invalidateQueries({ queryKey: ["providers", "codex"] });
    expect(
      await screen.findByLabelText(/mode\.status\.routeLead/),
    ).toBeInTheDocument();
    expect(
      screen.queryByText("proxy.stackMode.codexStale.title"),
    ).not.toBeInTheDocument();
  });

  it("shows a dismissed Codex stale notice again after a config round trip and restart", async () => {
    let mode: AppMode = "direct";
    let revision = "direct-1";
    let stale = true;
    let acknowledged = 0;
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_app_mode`, () =>
        HttpResponse.json({
          mode,
          attached: mode !== "direct",
          routeProviderId: "route",
          directProviderId: "route",
        }),
      ),
      http.post(`${TAURI_ENDPOINT}/get_proxy_status`, () =>
        HttpResponse.json({ running: true }),
      ),
      http.post(`${TAURI_ENDPOINT}/get_proxy_stack`, () =>
        HttpResponse.json({
          active: mode === "stack",
          members: [],
          ...(stale
            ? {
                staleClients: { daemon: true, others: false },
                staleRevision: revision,
              }
            : {}),
        }),
      ),
      http.post(`${TAURI_ENDPOINT}/acknowledge_codex_stale_clients`, () => {
        acknowledged += 1;
        return HttpResponse.json(null);
      }),
    );
    const { queryClient } = renderPanel("codex", { route: provider("route") });
    await screen.findByText("proxy.stackMode.codexStale.title");
    fireEvent.click(screen.getByRole("button", { name: "common.close" }));
    expect(
      screen.queryByText("proxy.stackMode.codexStale.title"),
    ).not.toBeInTheDocument();

    // 进路由：目录换代，提示又出现。按提示重启之后自己消失，不再点一次 X。
    mode = "route";
    revision = "route-1";
    await queryClient.invalidateQueries({ queryKey: ["providers", "codex"] });
    expect(
      await screen.findByText("proxy.stackMode.codexStale.title"),
    ).toBeInTheDocument();
    stale = false;
    await queryClient.invalidateQueries({ queryKey: ["providers", "codex"] });
    await waitFor(() =>
      expect(
        screen.queryByText("proxy.stackMode.codexStale.title"),
      ).not.toBeInTheDocument(),
    );

    // 回到直连：守护进程还拿着路由的目录，是新的一代，提示和重启按钮都要回来。
    mode = "direct";
    revision = "direct-2";
    stale = true;
    await queryClient.invalidateQueries({ queryKey: ["providers", "codex"] });
    expect(
      await screen.findByText("proxy.stackMode.codexStale.title"),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("button", {
        name: "proxy.stackMode.codexStale.restart",
      }),
    ).toBeInTheDocument();
    expect(acknowledged).toBe(0);
  });

  it("clears the Codex stale notice when the still visible window regains focus", async () => {
    let stale = true;
    mockMode("stack", "route");
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_proxy_stack`, () =>
        HttpResponse.json({
          active: true,
          members: [],
          staleClients: { daemon: false, others: stale },
          staleRevision: "r1",
        }),
      ),
    );
    renderPanel("codex", { route: provider("route") });
    await screen.findByText("proxy.stackMode.codexStale.title");

    // 用户退出并重启了 Codex，再切回一直没被隐藏的 CC Switch：只有 focus，没有 visibilitychange。
    stale = false;
    fireEvent.focus(window);
    await waitFor(() =>
      expect(
        screen.queryByText("proxy.stackMode.codexStale.title"),
      ).not.toBeInTheDocument(),
    );
  });

  it.each(["direct", "route", "stack"] as const)(
    "shows a cached account notice in %s mode",
    async (mode) => {
      mockMode(mode, "route");
      server.use(
        http.post(`${TAURI_ENDPOINT}/get_proxy_stack`, () =>
          HttpResponse.json({
            active: mode === "stack",
            members: [],
            staleClients: { daemon: true, others: false, auth: true },
          }),
        ),
      );
      renderPanel("codex", { route: provider("route") });
      expect(
        await screen.findByText("proxy.stackMode.codexStale.authTitle"),
      ).toBeInTheDocument();
      expect(
        screen.queryByText("proxy.stackMode.codexStale.title"),
      ).not.toBeInTheDocument();
    },
  );

  it("does not read the Stack list for apps without Stack mode", async () => {
    mockMode("route", "a");
    let stackReads = 0;
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_proxy_stack`, () => {
        stackReads += 1;
        return HttpResponse.json({ active: false, members: [] });
      }),
    );

    renderPanel("gemini", { a: provider("a") });
    await screen.findByTestId("card-a");
    expect(stackReads).toBe(0);
    expect(
      screen.queryByRole("tab", { name: /mode\.stack/ }),
    ).not.toBeInTheDocument();
  });
});

describe("SwitchModePanel — Claude Desktop", () => {
  it("offers all three modes, without failover or route settings", async () => {
    mockMode("route", "map", "direct");
    let failoverReads = 0;
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_auto_failover_enabled`, () => {
        failoverReads += 1;
        return HttpResponse.json(false);
      }),
      http.post(`${TAURI_ENDPOINT}/get_failover_queue`, () => {
        failoverReads += 1;
        return HttpResponse.json([]);
      }),
    );

    renderPanel("claude-desktop", {
      direct: provider("direct"),
      map: provider("map"),
    });

    expect(
      await screen.findByLabelText("mode.status.routeLead map"),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: /mode\.names\.stack/ }),
    ).toBeInTheDocument();
    expect(screen.queryByRole("switch")).not.toBeInTheDocument();
    expect(failoverReads).toBe(0);
  });

  it("enters Stack with Desktop's own notes and asks for a restart", async () => {
    const user = userEvent.setup();
    mockMode("route", "map", "direct");
    const calls: unknown[] = [];
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_proxy_stack`, () =>
        HttpResponse.json({
          active: false,
          members: [
            { providerId: "map", modelIds: [], route: true, memberModels: 1 },
            {
              providerId: "kimi",
              modelIds: ["claude-fable-ccs-473908"],
              route: false,
              memberModels: 1,
            },
          ],
        }),
      ),
      http.post(
        `${TAURI_ENDPOINT}/set_proxy_takeover_for_app`,
        async ({ request }) => {
          calls.push(await request.json());
          return HttpResponse.json(null);
        },
      ),
    );

    renderPanel("claude-desktop", {
      direct: provider("direct"),
      map: provider("map"),
      kimi: provider("kimi"),
    });

    await user.click(
      await screen.findByRole("button", { name: /mode\.names\.stack/ }),
    );
    await user.click(
      screen.getByRole("button", { name: "mode.activate.stack" }),
    );
    expect(
      await screen.findByText("mode.dialog.desktopStackNoteMembers"),
    ).toBeVisible();
    expect(
      screen.getByText("mode.dialog.desktopRouteNoteRestart"),
    ).toBeVisible();
    // Claude Code 的 /model 说明和故障转移说明不适用于 Desktop
    expect(
      screen.queryByText("mode.dialog.stackNoteMembers"),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByText("mode.dialog.stackNoteNoFailover"),
    ).not.toBeInTheDocument();

    await user.click(screen.getByText("mode.dialog.confirmStack"));
    await waitFor(() =>
      expect(calls).toEqual([
        { appType: "claude-desktop", enabled: true, stack: true, route: "map" },
      ]),
    );
    await waitFor(() =>
      expect(toast.success).toHaveBeenCalledWith(
        "mode.toast.enteredStackDesktop",
        expect.anything(),
      ),
    );
  });

  it("shows the Desktop config check in the notice slot", async () => {
    mockMode("route", "map", "direct");
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_claude_desktop_status`, () =>
        HttpResponse.json({
          supported: true,
          configured: true,
          mode: "proxy",
          missingRouteMappings: true,
          staleRawModels: false,
          gatewayTokenConfigured: true,
          proxyRunning: true,
        }),
      ),
    );

    renderPanel("claude-desktop", { map: provider("map") });

    expect(
      await screen.findByText("claudeDesktop.statusMissingRouteMappings"),
    ).toBeInTheDocument();
  });
});

describe("SwitchModePanel — Antigravity system-wide gateway", () => {
  const mockAdminGateway = (path: string | null) => {
    let reads = 0;
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_agy_admin_gateway_path`, () => {
        reads += 1;
        return HttpResponse.json(path);
      }),
    );
    return () => reads;
  };

  it("warns that the system-wide file wins", async () => {
    mockMode("direct", null, "a");
    mockAdminGateway("/etc/antigravity/admin_settings.json");
    renderPanel("agy", { a: provider("a") });

    expect(
      await screen.findByText("mode.notice.agyAdminGateway"),
    ).toBeInTheDocument();
  });

  it("stays quiet without one", async () => {
    mockMode("direct", null, "a");
    const reads = mockAdminGateway(null);
    renderPanel("agy", { a: provider("a") });

    await waitFor(() => expect(reads()).toBeGreaterThan(0));
    await screen.findByLabelText("mode.status.directLead a");
    expect(
      screen.queryByText("mode.notice.agyAdminGateway"),
    ).not.toBeInTheDocument();
  });

  it("is not checked for other apps", async () => {
    mockMode("direct", null, "a");
    const reads = mockAdminGateway("/etc/antigravity/admin_settings.json");
    renderPanel("gemini", { a: provider("a") });

    await screen.findByLabelText("mode.status.directLead a");
    expect(reads()).toBe(0);
    expect(
      screen.queryByText("mode.notice.agyAdminGateway"),
    ).not.toBeInTheDocument();
  });
});

describe("SwitchModePanel — mode layer", () => {
  function captureTakeover() {
    const calls: unknown[] = [];
    server.use(
      http.post(
        `${TAURI_ENDPOINT}/set_proxy_takeover_for_app`,
        async ({ request }) => {
          calls.push(await request.json());
          return HttpResponse.json(null);
        },
      ),
    );
    return calls;
  }

  it("picks the Codex sub-agent model in the enter-Stack dialog and saves it before entering", async () => {
    const user = userEvent.setup();
    mockMode("direct", null, "a");
    const order: string[] = [];
    const saved: Record<string, unknown>[] = [];
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_proxy_stack`, () =>
        HttpResponse.json({
          active: false,
          members: [
            { providerId: "deepseek", modelIds: ["x"], route: false },
            { providerId: "kimi", modelIds: ["y"], route: false },
          ],
          subagentModels: [
            {
              id: "ccs-deepseek/deepseek-v4-flash",
              providerId: "deepseek",
              displayName: "DeepSeek V4 Flash（deepseek）",
              efforts: ["high"],
            },
            {
              id: "ccs-kimi/kimi-k3",
              providerId: "kimi",
              displayName: "Kimi K3（kimi）",
              efforts: ["medium"],
            },
          ],
        }),
      ),
      http.post(`${TAURI_ENDPOINT}/save_settings`, async ({ request }) => {
        const { settings } = (await request.json()) as {
          settings: Record<string, unknown>;
        };
        order.push("save");
        saved.push(settings);
        return HttpResponse.json(true);
      }),
      http.post(`${TAURI_ENDPOINT}/set_proxy_takeover_for_app`, () => {
        order.push("enter");
        return HttpResponse.json(null);
      }),
    );
    renderPanel("codex", {
      a: provider("a"),
      deepseek: provider("deepseek"),
      kimi: provider("kimi"),
    });

    await user.click(
      await screen.findByRole("button", { name: /mode\.names\.stack/ }),
    );
    await user.click(
      screen.getByRole("button", { name: "mode.activate.stack" }),
    );
    expect(await screen.findByText("mode.dialog.stackTitle")).toBeVisible();

    // 经典工具默认开着：选了别家的模型也不用提醒
    const classic = screen.getByRole("switch", {
      name: "settings.codexStackClassicSubagents",
    });
    expect(classic).toBeChecked();
    const model = screen.getByRole("combobox", {
      name: "mode.stackSettings.subagentModel",
    });
    expect(model).toHaveTextContent("mode.stackSettings.followMain");
    await user.click(model);
    await user.click(
      await screen.findByRole("option", { name: "Kimi K3（kimi）" }),
    );
    expect(classic).toBeChecked();
    expect(
      screen.queryByTestId("stack-subagent-classic-off"),
    ).not.toBeInTheDocument();
    // 关掉经典工具：子代理收不到任务，提醒必须打开（不替用户勾回去）
    await user.click(classic);
    expect(classic).not.toBeChecked();
    expect(
      await screen.findByTestId("stack-subagent-classic-off"),
    ).toBeInTheDocument();
    await user.click(classic);

    // 换成 Kimi 当默认：它自己的模型不能当子代理，选过的那个标成已不在聚合里
    const pick = screen.getByRole("combobox", {
      name: "mode.dialog.stackDefault",
    });
    await user.click(pick);
    await user.click(await screen.findByRole("option", { name: "kimi" }));
    expect(
      await screen.findByTestId("stack-subagent-unavailable"),
    ).toBeInTheDocument();
    await user.click(pick);
    await user.click(await screen.findByRole("option", { name: "a" }));
    expect(
      screen.queryByTestId("stack-subagent-unavailable"),
    ).not.toBeInTheDocument();

    await user.click(screen.getByText("mode.dialog.confirmStack"));
    await waitFor(() => expect(order).toEqual(["save", "enter"]));
    expect(saved[0]).toMatchObject({
      codexStackSubagentModel: "ccs-kimi/kimi-k3",
      codexStackClassicTools: true,
    });
  });

  it("enters Stack without saving settings when the dialog's sub-agent choice is unchanged", async () => {
    const user = userEvent.setup();
    mockMode("direct", null, "a");
    let saves = 0;
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_proxy_stack`, () =>
        HttpResponse.json({ active: false, members: [] }),
      ),
      http.post(`${TAURI_ENDPOINT}/save_settings`, () => {
        saves += 1;
        return HttpResponse.json(true);
      }),
    );
    const calls = captureTakeover();
    renderPanel("codex", { a: provider("a") });

    await user.click(
      await screen.findByRole("button", { name: /mode\.names\.stack/ }),
    );
    await user.click(
      screen.getByRole("button", { name: "mode.activate.stack" }),
    );
    await screen.findByRole("combobox", {
      name: "mode.stackSettings.subagentModel",
    });
    await user.click(screen.getByText("mode.dialog.confirmStack"));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(saves).toBe(0);
  });

  it("enters Stack from the notice and picks the default in the dialog", async () => {
    const user = userEvent.setup();
    mockMode("direct", null, "a");
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_proxy_stack`, () =>
        HttpResponse.json({ active: false, members: [] }),
      ),
    );
    const calls = captureTakeover();
    renderPanel("claude", { a: provider("a"), kimi: provider("kimi") });

    await user.click(
      await screen.findByRole("button", { name: /mode\.names\.stack/ }),
    );
    // 行上只有名单的添加，「设为默认」在「更多」菜单里；没有会切模式的按钮
    const row = await screen.findByTestId("card-kimi");
    expect(
      Array.from(row.querySelectorAll("button")).map((b) => b.dataset.testid),
    ).toEqual(["add-kimi", "menu-setDefault-kimi"]);
    expect(screen.getByTestId("add-kimi")).not.toBeDisabled();

    await user.click(
      screen.getByRole("button", { name: "mode.activate.stack" }),
    );
    expect(await screen.findByText("mode.dialog.stackTitle")).toBeVisible();
    // 预选直连那家，可以在框里换
    const select = screen.getByRole("combobox", {
      name: "mode.dialog.stackDefault",
    });
    expect(select).toHaveTextContent("a");
    await user.click(select);
    await user.click(await screen.findByRole("option", { name: "kimi" }));
    expect(select).toHaveTextContent("kimi");
    // Claude 官方订阅进不了聚合，没有「官方只能做默认」的提示
    expect(screen.queryByTestId("stack-official-note")).not.toBeInTheDocument();

    await user.click(screen.getByText("mode.dialog.confirmStack"));
    await waitFor(() =>
      expect(calls).toEqual([
        { appType: "claude", enabled: true, stack: true, route: "kimi" },
      ]),
    );
  });

  it("records the Stack default from the card menu while direct, without entering the mode", async () => {
    const user = userEvent.setup();
    let route: string | null = null;
    const routeCalls: unknown[] = [];
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_app_mode`, () =>
        HttpResponse.json({
          mode: "direct",
          attached: false,
          routeProviderId: route,
          directProviderId: "a",
        }),
      ),
      http.post(`${TAURI_ENDPOINT}/get_proxy_stack`, () =>
        HttpResponse.json({ active: false, members: [] }),
      ),
      http.post(`${TAURI_ENDPOINT}/set_proxy_route`, async ({ request }) => {
        const body = (await request.json()) as { providerId: string };
        routeCalls.push(body);
        route = body.providerId;
        return HttpResponse.json({
          kind: "remembered",
          clientConfigChanged: false,
        });
      }),
    );
    const takeover = captureTakeover();
    const onSwitch = vi.fn();
    renderPanel(
      "claude",
      { a: provider("a"), kimi: provider("kimi") },
      onSwitch,
    );

    await user.click(
      await screen.findByRole("button", { name: /mode\.names\.stack/ }),
    );
    await user.click(await screen.findByTestId("menu-setDefault-kimi"));

    // 只记下选择：不进聚合、不走切换供应商
    await waitFor(() =>
      expect(routeCalls).toEqual([{ appType: "claude", providerId: "kimi" }]),
    );
    expect(takeover).toEqual([]);
    expect(onSwitch).not.toHaveBeenCalled();
    await waitFor(() =>
      expect(toast.success).toHaveBeenCalledWith(
        "已记住供应商 kimi，客户端接入路由或聚合后使用。",
        expect.anything(),
      ),
    );
    // 记下的那家成了「切换后的默认」：自己不再有「设为默认」，原来那家有了
    await screen.findByTestId("menu-setDefault-a");
    expect(
      screen.queryByTestId("menu-setDefault-kimi"),
    ).not.toBeInTheDocument();

    // 确认框预选它
    await user.click(
      screen.getByRole("button", { name: "mode.activate.stack" }),
    );
    expect(
      await screen.findByRole("combobox", { name: "mode.dialog.stackDefault" }),
    ).toHaveTextContent("kimi");
  });

  it("changes the Stack default right away once Stack mode is on", async () => {
    mockMode("stack", "route");
    const routeCalls: unknown[] = [];
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_proxy_stack`, () =>
        HttpResponse.json({
          active: true,
          members: [
            {
              providerId: "route",
              modelIds: ["m-route"],
              route: true,
              memberModels: 1,
            },
            {
              providerId: "kimi",
              modelIds: ["m-kimi"],
              route: false,
              memberModels: 1,
            },
          ],
        }),
      ),
      http.post(`${TAURI_ENDPOINT}/set_proxy_route`, async ({ request }) => {
        routeCalls.push(await request.json());
        return HttpResponse.json(null);
      }),
    );
    const onSwitch = vi.fn();
    const kimi = provider("kimi");
    const other = provider("other");
    renderPanel("claude", { route: provider("route"), kimi, other }, onSwitch);

    // 已添加的、还没添加的都能直接设为默认，走的是切换供应商（当场生效）
    fireEvent.click(await screen.findByTestId("menu-setDefault-kimi"));
    fireEvent.click(screen.getByTestId("menu-setDefault-other"));
    expect(onSwitch.mock.calls.map(([p]) => p)).toEqual([kimi, other]);
    expect(
      screen.queryByTestId("menu-setDefault-route"),
    ).not.toBeInTheDocument();
    expect(routeCalls).toEqual([]);
  });

  it("cannot change the Stack default from the preview while routing", async () => {
    mockMode("route", "a");
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_proxy_stack`, () =>
        HttpResponse.json({ active: false, members: [] }),
      ),
    );
    renderPanel("claude", { a: provider("a"), kimi: provider("kimi") });

    // 等模式读到了再换页签：生效的模式一变，查看的那格会跳回生效的那格
    await screen.findByLabelText("mode.status.routeLead a");
    fireEvent.click(screen.getByRole("button", { name: /mode\.names\.stack/ }));
    // 默认和路由目标是同一个指针：路由中改它就是当场换路由，只能在切换时的确认框里选
    expect(await screen.findByTestId("menu-setDefault-kimi")).toBeDisabled();
  });

  it("warns that a Codex official account drops out of the Stack unless it is the default", async () => {
    const user = userEvent.setup();
    mockMode("direct", null, "kimi");
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_proxy_stack`, () =>
        HttpResponse.json({ active: false, members: [] }),
      ),
    );
    const account: Provider = {
      ...provider("account"),
      category: "official",
      settingsConfig: { auth: {}, config: "" },
    };
    renderPanel("codex", { account, kimi: provider("kimi") });

    await user.click(
      await screen.findByRole("button", { name: /mode\.names\.stack/ }),
    );
    await user.click(
      await screen.findByRole("button", { name: "mode.activate.stack" }),
    );
    const select = await screen.findByRole("combobox", {
      name: "mode.dialog.stackDefault",
    });
    expect(select).toHaveTextContent("kimi");
    expect(screen.getByTestId("stack-official-note")).toHaveTextContent(
      "mode.dialog.stackOfficialNote",
    );

    await user.click(select);
    await user.click(
      await screen.findByRole("option", { name: "mode.dialog.officialOption" }),
    );
    expect(screen.queryByTestId("stack-official-note")).not.toBeInTheDocument();
  });

  it("enters routing from the notice with the direct provider preselected, without an acknowledgement checkbox", async () => {
    mockMode("direct", null, "b");
    const calls = captureTakeover();
    renderPanel("claude", { a: provider("a"), b: provider("b") });

    fireEvent.click(
      await screen.findByRole("button", { name: /mode\.names\.route/ }),
    );
    // 行上没有进入路由的按钮，入口只有通知条
    await screen.findByTestId("card-b");
    expect(screen.getByTestId("card-b").querySelector("button")).toBeNull();
    fireEvent.click(
      screen.getByRole("button", { name: "mode.activate.route" }),
    );
    expect(await screen.findByText("mode.dialog.routeTitle")).toBeVisible();
    // 没有上次的路由目标时，预选直连那家
    expect(
      screen.getByRole("combobox", { name: "mode.dialog.routeTo" }),
    ).toHaveTextContent("b");
    expect(screen.queryByRole("checkbox")).not.toBeInTheDocument();
    const confirm = screen.getByText("mode.dialog.confirmRoute");
    expect(confirm.closest("button")).not.toBeDisabled();
    fireEvent.click(confirm);
    await waitFor(() =>
      expect(calls).toEqual([
        { appType: "claude", enabled: true, stack: false, route: "b" },
      ]),
    );
  });

  it.each(["route", "stack"] as const)(
    "keeps %s status gray when the service runs but the app is detached",
    async (mode) => {
      mockMode(mode, "a");
      server.use(
        http.post(`${TAURI_ENDPOINT}/get_app_mode`, () =>
          HttpResponse.json({
            mode,
            attached: false,
            routeProviderId: "a",
            directProviderId: "a",
          }),
        ),
      );
      renderPanel("claude", { a: provider("a") });
      await screen.findByLabelText(new RegExp(`mode.status.${mode}Lead`));
      expect(
        screen.getByTestId("connection-header").querySelector(".bg-fg-3"),
      ).not.toBeNull();
      expect(
        screen.getByTestId("connection-header").querySelector(`.bg-${mode}`),
      ).toBeNull();
    },
  );

  it("shows only the route target in the status line, not the local address", async () => {
    mockMode("route", "route");
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_proxy_status`, () =>
        HttpResponse.json({ running: true, address: "127.0.0.1", port: 15721 }),
      ),
    );
    renderPanel("gemini", { route: provider("route") });

    expect(
      await screen.findByLabelText("mode.status.routeLead route"),
    ).toHaveTextContent("route");
    expect(screen.getByTestId("connection-header")).toHaveTextContent("route");
    fireEvent.click(screen.getByRole("button", { name: "mode.names.direct" }));
    expect(
      screen.getByLabelText("mode.status.routeLead route"),
    ).toBeInTheDocument();
    expect(screen.queryByText(/15721/)).not.toBeInTheDocument();
  });
});

describe("SwitchModePanel — tray needs-route request", () => {
  it("opens the same needs-routing dialog once the provider is there", async () => {
    mockMode("direct", null);
    const onHandled = vi.fn();
    const copilot: Provider = {
      ...provider("copilot"),
      meta: { providerType: "github_copilot" },
    };
    const queryClient = createTestQueryClient();
    render(
      <QueryClientProvider client={queryClient}>
        <SwitchModePanel
          app="claude"
          providers={{ kimi: provider("kimi"), copilot }}
          currentProviderId="kimi"
          isLoading={false}
          onSwitch={vi.fn()}
          onOpenRoutingSettings={vi.fn()}
          onEdit={vi.fn()}
          onDelete={vi.fn()}
          onDuplicate={vi.fn()}
          onOpenWebsite={vi.fn()}
          needsRouteRequest={{ providerId: "copilot", nonce: 1 }}
          onNeedsRouteHandled={onHandled}
        />
      </QueryClientProvider>,
    );

    expect(
      await screen.findByText("mode.dialog.needsRouteTitle"),
    ).toBeInTheDocument();
    expect(onHandled).toHaveBeenCalledTimes(1);
  });
});

describe("SwitchModePanel — pause the Codex official login", () => {
  const PAUSED_TITLE = "mode.notice.officialLoginPaused";
  const TOGGLE = "settings.codexPauseOfficialLogin.title";

  it("keeps a notice up while paused in route mode and resumes from it", async () => {
    const user = userEvent.setup();
    setSettings({ codexProxyWithoutOfficialLogin: true });
    mockMode("route", "route");
    renderPanel("codex", { route: provider("route") });

    expect(await screen.findByText(PAUSED_TITLE)).toBeInTheDocument();
    await user.click(
      screen.getByRole("button", { name: "mode.notice.resumeOfficialLogin" }),
    );

    await waitFor(() =>
      expect(screen.queryByText(PAUSED_TITLE)).not.toBeInTheDocument(),
    );
    expect(getSettings().codexProxyWithoutOfficialLogin).toBe(false);
  });

  it("shows no notice in direct mode, where the pause has no effect", async () => {
    setSettings({ codexProxyWithoutOfficialLogin: true });
    mockMode("direct", "route");
    renderPanel("codex", { route: provider("route") });

    await screen.findByTestId("card-route");
    expect(screen.queryByText(PAUSED_TITLE)).not.toBeInTheDocument();
  });

  it("offers the switch in the route settings for Codex only", async () => {
    const user = userEvent.setup();
    mockMode("route", "route");
    const codex = renderPanel("codex", { route: provider("route") });
    await user.click(
      await screen.findByRole("button", { name: "mode.routeSettings" }),
    );
    expect(
      await screen.findByRole("switch", { name: TOGGLE }),
    ).toBeInTheDocument();
    codex.unmount();

    renderPanel("claude", { route: provider("route") });
    await user.click(
      await screen.findByRole("button", { name: "mode.routeSettings" }),
    );
    await screen.findByText("mode.routeSettingsTitle");
    expect(
      screen.queryByRole("switch", { name: TOGGLE }),
    ).not.toBeInTheDocument();
  });
});

describe("SwitchModePanel — CLAUDE_CONFIG_DIR env hint", () => {
  const envHint = {
    dir: "/Users/alice/custom-claude",
    settingsPath: "/Users/alice/custom-claude/settings.json",
    hasThirdPartyConfig: true,
  };

  const officialClaude: Provider = {
    id: "claude-official",
    name: "Claude Official",
    category: "official",
    settingsConfig: { env: {} },
  };

  beforeEach(() => {
    window.localStorage.clear();
    vi.mocked(toast.error).mockClear();
    vi.mocked(toast.success).mockClear();
    setSettings({ claudeConfigDir: undefined });
  });
  afterEach(() => {
    window.localStorage.clear();
  });

  it("shows notice for Claude, saves override, imports, and syncs MCP/Skills", async () => {
    const user = userEvent.setup();
    mockMode("direct", "claude-official");
    let importCalled = false;
    let syncCalled = false;
    const callOrder: string[] = [];
    server.use(
      http.post(`${TAURI_ENDPOINT}/detect_claude_config_dir_env`, () =>
        HttpResponse.json(getSettings().claudeConfigDir ? null : envHint),
      ),
      http.post(`${TAURI_ENDPOINT}/import_claude_live_config`, () => {
        importCalled = true;
        callOrder.push("import");
        return HttpResponse.json(true);
      }),
      http.post(`${TAURI_ENDPOINT}/sync_current_providers_live`, () => {
        syncCalled = true;
        callOrder.push("sync");
        return HttpResponse.json({ success: true });
      }),
    );

    renderPanel("claude", { [officialClaude.id]: officialClaude });

    expect(
      await screen.findByText("provider.claudeEnvDir.title"),
    ).toBeInTheDocument();
    expect(
      screen.getByText("provider.claudeEnvDir.bodyThirdParty"),
    ).toBeInTheDocument();

    await user.click(
      screen.getByRole("button", {
        name: "provider.claudeEnvDir.useAndImport",
      }),
    );

    await waitFor(() =>
      expect(getSettings().claudeConfigDir).toBe(envHint.dir),
    );
    await waitFor(() =>
      expect(toast.success).toHaveBeenCalledWith(
        "provider.claudeEnvDir.importedSuccess",
      ),
    );
    expect(importCalled).toBe(true);
    expect(syncCalled).toBe(true);
    expect(callOrder).toEqual(["import", "sync"]);
    await waitFor(() =>
      expect(
        screen.queryByText("provider.claudeEnvDir.title"),
      ).not.toBeInTheDocument(),
    );
  });

  it("imports as new card and syncs even when third-party or demo providers exist in direct mode", async () => {
    const user = userEvent.setup();
    mockMode("direct", "default");
    let importCalled = false;
    let syncCalled = false;
    server.use(
      http.post(`${TAURI_ENDPOINT}/detect_claude_config_dir_env`, () =>
        HttpResponse.json(getSettings().claudeConfigDir ? null : envHint),
      ),
      http.post(`${TAURI_ENDPOINT}/import_claude_live_config`, () => {
        importCalled = true;
        return HttpResponse.json(true);
      }),
      http.post(`${TAURI_ENDPOINT}/sync_current_providers_live`, () => {
        syncCalled = true;
        return HttpResponse.json({ success: true });
      }),
    );

    renderPanel("claude", {
      [officialClaude.id]: officialClaude,
      default: provider("default"),
      __cc_switch_tour_demo__: {
        ...provider("__cc_switch_tour_demo__"),
        name: "DeepSeek (Demo)",
      },
    });

    expect(
      await screen.findByText("provider.claudeEnvDir.title"),
    ).toBeInTheDocument();
    await user.click(
      screen.getByRole("button", {
        name: "provider.claudeEnvDir.useAndImport",
      }),
    );

    await waitFor(() =>
      expect(getSettings().claudeConfigDir).toBe(envHint.dir),
    );
    await waitFor(() =>
      expect(toast.success).toHaveBeenCalledWith(
        "provider.claudeEnvDir.importedSuccess",
      ),
    );
    expect(importCalled).toBe(true);
    expect(syncCalled).toBe(true);
  });

  it("asks to exit route or stack mode before changing Claude config dir", async () => {
    const user = userEvent.setup();
    mockMode("route", "default");
    let importCalled = false;
    let saveCalled = false;
    server.use(
      http.post(`${TAURI_ENDPOINT}/detect_claude_config_dir_env`, () =>
        HttpResponse.json(envHint),
      ),
      http.post(`${TAURI_ENDPOINT}/save_settings`, () => {
        saveCalled = true;
        return HttpResponse.json(true);
      }),
      http.post(`${TAURI_ENDPOINT}/import_claude_live_config`, () => {
        importCalled = true;
        return HttpResponse.json(true);
      }),
    );

    renderPanel("claude", {
      [officialClaude.id]: officialClaude,
      default: provider("default"),
    });

    expect(
      await screen.findByText("provider.claudeEnvDir.bodyNeedsDirect"),
    ).toBeInTheDocument();
    const actionButton = screen.getByRole("button", {
      name: "mode.notice.backToDirect",
    });
    await user.click(actionButton);

    expect(saveCalled).toBe(false);
    expect(importCalled).toBe(false);
    expect(
      await screen.findByText("mode.dialog.exitTitle"),
    ).toBeInTheDocument();
  });

  it("reports directory-only wording and no-import success when settings.json is absent", async () => {
    const user = userEvent.setup();
    mockMode("direct", "claude-official");
    let syncCalled = false;
    server.use(
      http.post(`${TAURI_ENDPOINT}/detect_claude_config_dir_env`, () =>
        HttpResponse.json(
          getSettings().claudeConfigDir
            ? null
            : {
                dir: "/Users/alice/.claude-alt",
                settingsPath: "/Users/alice/.claude-alt/claude.json",
                hasThirdPartyConfig: false,
              },
        ),
      ),
      http.post(`${TAURI_ENDPOINT}/import_claude_live_config`, () =>
        HttpResponse.json(false),
      ),
      http.post(`${TAURI_ENDPOINT}/sync_current_providers_live`, () => {
        syncCalled = true;
        return HttpResponse.json({ success: true });
      }),
    );

    renderPanel("claude", { [officialClaude.id]: officialClaude });

    expect(
      await screen.findByText("provider.claudeEnvDir.bodyDirectoryOnly"),
    ).toBeInTheDocument();
    await user.click(
      screen.getByRole("button", {
        name: "provider.claudeEnvDir.useDirectory",
      }),
    );

    await waitFor(() =>
      expect(getSettings().claudeConfigDir).toBe("/Users/alice/.claude-alt"),
    );
    await waitFor(() =>
      expect(toast.success).toHaveBeenCalledWith(
        "provider.claudeEnvDir.appliedNoImport",
      ),
    );
    expect(syncCalled).toBe(true);
  });

  it("rolls back claudeConfigDir and shows error toast when import fails", async () => {
    const user = userEvent.setup();
    mockMode("direct", "claude-official");
    const savedDirs: Array<string | undefined> = [];
    server.use(
      http.post(`${TAURI_ENDPOINT}/detect_claude_config_dir_env`, () =>
        HttpResponse.json(envHint),
      ),
      http.post(`${TAURI_ENDPOINT}/save_settings`, async ({ request }) => {
        const body = (await request.json()) as {
          settings: { claudeConfigDir?: string };
        };
        savedDirs.push(body.settings.claudeConfigDir);
        setSettings({
          ...body.settings,
          claudeConfigDir: body.settings.claudeConfigDir,
        });
        return HttpResponse.json(true);
      }),
      http.post(`${TAURI_ENDPOINT}/import_claude_live_config`, () =>
        HttpResponse.json("invalid json", { status: 500 }),
      ),
    );

    renderPanel("claude", { [officialClaude.id]: officialClaude });

    expect(
      await screen.findByText("provider.claudeEnvDir.title"),
    ).toBeInTheDocument();

    await user.click(
      screen.getByRole("button", {
        name: "provider.claudeEnvDir.useAndImport",
      }),
    );

    await waitFor(() => expect(toast.error).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(savedDirs).toEqual([envHint.dir, undefined]));
  });

  it("stays hidden when claudeConfigDir is set, when dismissed, or for other apps with pre-warmed cache", async () => {
    const user = userEvent.setup();
    mockMode("direct", "claude-official");
    server.use(
      http.post(`${TAURI_ENDPOINT}/detect_claude_config_dir_env`, () =>
        HttpResponse.json(envHint),
      ),
    );

    setSettings({ claudeConfigDir: "/already/set" });
    const withOverride = renderPanel("claude", {
      [officialClaude.id]: officialClaude,
    });
    await screen.findByTestId("card-claude-official");
    expect(
      screen.queryByText("provider.claudeEnvDir.title"),
    ).not.toBeInTheDocument();
    withOverride.unmount();

    // Non-Claude app must not leak a pre-warmed cache entry
    setSettings({ claudeConfigDir: undefined });
    const codexClient = createTestQueryClient();
    codexClient.setQueryData(["claudeEnvConfigHint", ""], envHint);
    const statusSlot = document.createElement("div");
    const codexView = render(
      <QueryClientProvider client={codexClient}>
        <div
          ref={(node) => {
            node?.appendChild(statusSlot);
          }}
        />
        <SwitchModePanel
          app="codex"
          statusSlot={statusSlot}
          providers={{ route: provider("route") }}
          currentProviderId="route"
          isLoading={false}
          onSwitch={vi.fn()}
          onOpenRoutingSettings={vi.fn()}
          onEdit={vi.fn()}
          onDelete={vi.fn()}
          onDuplicate={vi.fn()}
          onOpenWebsite={vi.fn()}
        />
      </QueryClientProvider>,
    );
    await screen.findByTestId("card-route");
    expect(
      screen.queryByText("provider.claudeEnvDir.title"),
    ).not.toBeInTheDocument();
    codexView.unmount();

    // Dismiss persists in localStorage
    renderPanel("claude", { [officialClaude.id]: officialClaude });
    expect(
      await screen.findByText("provider.claudeEnvDir.title"),
    ).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "common.close" }));
    expect(
      screen.queryByText("provider.claudeEnvDir.title"),
    ).not.toBeInTheDocument();
    expect(
      window.localStorage.getItem("cc-switch:dismissed-claude-env-dir"),
    ).toBe(envHint.dir);
  });
});
