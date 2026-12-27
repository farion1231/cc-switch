import {
  render,
  renderHook,
  screen,
  fireEvent,
  waitFor,
} from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { useState, type ReactElement } from "react";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";
import type { Provider } from "@/types";
import {
  ProviderList,
  type SwitchModeProps,
} from "@/components/providers/ProviderList";
import { FullScreenPanel } from "@/components/common/FullScreenPanel";
import { hermesKeys } from "@/hooks/useHermes";
import {
  TOUR_DEMO_PROVIDER_ID,
  createTourDemoProvider,
} from "@/lib/onboardingTour";
import { server } from "../msw/server";
import { createTestQueryClient } from "../utils/testQueryClient";

vi.mock("sonner", () => ({
  toast: {
    success: vi.fn(),
    info: vi.fn(),
    warning: vi.fn(),
    error: vi.fn(),
  },
}));

const TAURI_ENDPOINT = "http://tauri.local";

const useDragSortMock = vi.fn();
const useSortableMock = vi.fn();
const providerCardRenderSpy = vi.fn();

/** 某张卡片最近一次渲染拿到的 props。 */
const lastProps = (id: string) =>
  providerCardRenderSpy.mock.calls
    .map((call) => call[0])
    .filter((props) => props.provider.id === id)
    .at(-1);

const dshAccountStatusMock = vi.fn();

vi.mock("@/components/providers/DshAccount", () => ({
  useDshAccountStatus: (enabled: boolean) =>
    enabled ? dshAccountStatusMock() : { data: undefined },
  accountName: (status: any, fallback: string) =>
    status.profile?.name ?? fallback,
  DshAccountCard: ({ status }: any) => (
    <div data-testid="dsh-account-card">{status.profile?.name}</div>
  ),
}));

vi.mock("@/hooks/useDragSort", () => ({
  useDragSort: (...args: unknown[]) => useDragSortMock(...args),
}));

vi.mock("@/components/providers/ProviderCard", () => ({
  ProviderCard: (props: any) => {
    providerCardRenderSpy(props);
    const { provider, presentation, onEdit, onDelete, onDuplicate } = props;

    return (
      <div data-testid={`provider-card-${provider.id}`}>
        {presentation.status && (
          <span data-testid={`status-${provider.id}`}>
            {presentation.status.label}
          </span>
        )}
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
        <button
          data-testid={`edit-${provider.id}`}
          onClick={() => onEdit(provider)}
        >
          edit
        </button>
        <button
          data-testid={`duplicate-${provider.id}`}
          onClick={() => onDuplicate(provider)}
        >
          duplicate
        </button>
        <button
          data-testid={`delete-${provider.id}`}
          onClick={() => onDelete(provider)}
        >
          delete
        </button>
        <span data-testid={`drag-attr-${provider.id}`}>
          {props.dragHandleProps?.attributes?.["data-dnd-id"] ?? "none"}
        </span>
      </div>
    );
  },
}));

vi.mock("@/components/UsageFooter", () => ({
  default: () => <div data-testid="usage-footer" />,
}));

vi.mock("@dnd-kit/sortable", async () => {
  const actual = await vi.importActual<any>("@dnd-kit/sortable");

  return {
    ...actual,
    useSortable: (...args: unknown[]) => useSortableMock(...args),
  };
});

// Mock hooks that use QueryClient
vi.mock("@/hooks/useStreamCheck", () => ({
  useStreamCheck: () => ({
    checkProvider: vi.fn(),
    isChecking: () => false,
  }),
}));

function createProvider(overrides: Partial<Provider> = {}): Provider {
  return {
    id: overrides.id ?? "provider-1",
    name: overrides.name ?? "Test Provider",
    settingsConfig: overrides.settingsConfig ?? {},
    category: overrides.category,
    createdAt: overrides.createdAt,
    sortIndex: overrides.sortIndex,
    meta: overrides.meta,
    websiteUrl: overrides.websiteUrl,
  };
}

function renderWithQueryClient(ui: ReactElement) {
  const queryClient = createTestQueryClient();

  return {
    ...render(
      <QueryClientProvider client={queryClient}>{ui}</QueryClientProvider>,
    ),
    queryClient,
  };
}

beforeEach(() => {
  useDragSortMock.mockReset();
  useSortableMock.mockReset();
  providerCardRenderSpy.mockClear();

  useSortableMock.mockImplementation(({ id }: { id: string }) => ({
    setNodeRef: vi.fn(),
    attributes: { "data-dnd-id": id },
    listeners: { onPointerDown: vi.fn() },
    transform: null,
    transition: null,
    isDragging: false,
  }));

  useDragSortMock.mockReturnValue({
    sortedProviders: [],
    sensors: [],
    handleDragEnd: vi.fn(),
  });
});

describe("ProviderList Component", () => {
  const baseProps = {
    currentProviderId: "",
    onSwitch: vi.fn(),
    onEdit: vi.fn(),
    onDelete: vi.fn(),
    onDuplicate: vi.fn(),
    onOpenWebsite: vi.fn(),
  };

  it.each([false, true])(
    "keeps account login inside the add-provider flow with existing providers: %s",
    (hasProvider) => {
      const providers: Record<string, Provider> = hasProvider
        ? {
            custom: {
              id: "custom",
              name: "Custom",
              settingsConfig: {},
              meta: { liveConfigManaged: true },
            },
          }
        : {};
      renderWithQueryClient(
        <ProviderList {...baseProps} appId="kimi" providers={providers} />,
      );
      expect(screen.queryByText("kimi.oauth.title")).not.toBeInTheDocument();
    },
  );

  function switchMode(
    overrides: Partial<SwitchModeProps> = {},
  ): SwitchModeProps {
    return {
      active: "direct",
      view: "direct",
      directId: null,
      routeId: null,
      failoverOn: false,
      queue: [],
      stackMembers: new Map(),
      routingReason: () => "",
      serviceRunning: false,
      actions: {
        switchDirect: vi.fn(),
        needsRouteDialog: vi.fn(),
        exitAndUse: vi.fn(),
        routeTo: vi.fn(),
        queueAdd: vi.fn(),
        queueRemove: vi.fn(),
        queueMove: vi.fn(),
        stackAdd: vi.fn(),
        stackRemove: vi.fn(),
        stackSetDefault: vi.fn(),
      },
      ...overrides,
    };
  }

  it("should render skeleton placeholders when loading", () => {
    const { container } = renderWithQueryClient(
      <ProviderList {...baseProps} providers={{}} appId="claude" isLoading />,
    );

    expect(container.querySelectorAll(".border-dashed")).toHaveLength(3);
  });

  it("should show empty state and trigger create callback when no providers exist", () => {
    const handleCreate = vi.fn();

    renderWithQueryClient(
      <ProviderList
        {...baseProps}
        providers={{}}
        appId="claude"
        onCreate={handleCreate}
      />,
    );

    expect(
      screen.getByRole("heading", { name: "provider.noProviders" }),
    ).toBeInTheDocument();
    // 页头已经有实心的「添加供应商」，空状态里的两个按钮都是描边
    const importButton = screen.getByRole("button", {
      name: "provider.importCurrent",
    });
    const addButton = screen.getByRole("button", {
      name: "provider.addProvider",
    });
    for (const button of [importButton, addButton]) {
      expect(button.className).toContain("border-border-strong");
      expect(button.className).not.toContain("bg-action");
    }

    fireEvent.click(addButton);
    expect(handleCreate).toHaveBeenCalledTimes(1);
  });

  const serveOneUnreadableProvider = () =>
    server.use(
      http.post("http://tauri.local/get_unreadable_providers", () =>
        HttpResponse.json([
          {
            id: "broken",
            name: "Broken",
            error: "供应商 broken 的 meta 无法解析",
          },
        ]),
      ),
    );

  it("lists unreadable providers apart, even when no readable one is left", async () => {
    serveOneUnreadableProvider();
    renderWithQueryClient(
      <ProviderList {...baseProps} providers={{}} appId="claude" />,
    );

    expect(
      await screen.findByText("「Broken」的数据无法读取"),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("heading", { name: "provider.noProviders" }),
    ).toBeInTheDocument();
  });

  it("lists unreadable providers apart next to the readable ones", async () => {
    serveOneUnreadableProvider();
    const provider = createProvider({ id: "a", name: "A" });
    useDragSortMock.mockReturnValue({
      sortedProviders: [provider],
      sensors: [],
      handleDragEnd: vi.fn(),
    });
    renderWithQueryClient(
      <ProviderList
        {...baseProps}
        providers={{ a: provider }}
        appId="claude"
      />,
    );

    expect(
      await screen.findByText("「Broken」的数据无法读取"),
    ).toBeInTheDocument();
    expect(
      providerCardRenderSpy.mock.calls.map(([p]) => p.provider.id),
    ).toEqual(expect.arrayContaining(["a"]));
  });

  it("renders in the order returned by useDragSort and wires the mode actions", () => {
    const providerA = createProvider({ id: "a", name: "A" });
    const providerB = createProvider({ id: "b", name: "B" });
    const handleEdit = vi.fn();
    const handleDelete = vi.fn();
    const handleDuplicate = vi.fn();
    const mode = switchMode({ directId: "b" });

    useDragSortMock.mockReturnValue({
      sortedProviders: [providerB, providerA],
      sensors: [],
      handleDragEnd: vi.fn(),
    });

    renderWithQueryClient(
      <ProviderList
        {...baseProps}
        providers={{ a: providerA, b: providerB }}
        currentProviderId="b"
        appId="claude"
        onEdit={handleEdit}
        onDelete={handleDelete}
        onDuplicate={handleDuplicate}
        switchMode={mode}
      />,
    );

    expect(providerCardRenderSpy).toHaveBeenCalledTimes(2);
    expect(providerCardRenderSpy.mock.calls[0][0].provider.id).toBe("b");
    expect(providerCardRenderSpy.mock.calls[1][0].provider.id).toBe("a");
    expect(lastProps("b")?.isCurrent).toBe(true);
    expect(screen.getByTestId("drag-attr-b")).toHaveTextContent("b");
    expect(screen.getByTestId("drag-attr-a")).toHaveTextContent("a");

    // 直连那家显示「使用中」，其余是「切换」
    expect(screen.getByTestId("status-b")).toHaveTextContent(
      "providerCard.status.inUse",
    );
    fireEvent.click(screen.getByTestId("switch-a"));
    expect(mode.actions.switchDirect).toHaveBeenCalledWith(providerA);

    fireEvent.click(screen.getByTestId("edit-b"));
    fireEvent.click(screen.getByTestId("duplicate-b"));
    fireEvent.click(screen.getByTestId("delete-a"));
    expect(handleEdit).toHaveBeenCalledWith(providerB);
    expect(handleDuplicate).toHaveBeenCalledWith(providerB);
    expect(handleDelete).toHaveBeenCalledWith(providerA);
    expect(useDragSortMock).toHaveBeenCalledWith(
      { a: providerA, b: providerB },
      "claude",
    );
  });

  it("shows queue sections while failover is on", () => {
    const providerA = createProvider({ id: "a", name: "A" });
    const providerB = createProvider({ id: "b", name: "B" });
    useDragSortMock.mockReturnValue({
      sortedProviders: [providerA, providerB],
      sensors: [],
      handleDragEnd: vi.fn(),
    });

    renderWithQueryClient(
      <ProviderList
        {...baseProps}
        providers={{ a: providerA, b: providerB }}
        appId="claude"
        switchMode={switchMode({
          active: "route",
          view: "route",
          routeId: "b",
          failoverOn: true,
          queue: ["b"],
        })}
      />,
    );

    expect(
      screen.getByRole("heading", { name: "providerCard.section.queue" }),
    ).toBeInTheDocument();
    expect(screen.getByTestId("queueRemove-b")).toBeInTheDocument();
    expect(screen.getByTestId("queueAdd-a")).toBeInTheDocument();
  });

  it("uses the additive layout for apps that keep several providers", async () => {
    const providerA = createProvider({ id: "a", name: "A" });
    const live = createProvider({ id: "live", name: "Live" });
    const onSwitch = vi.fn();
    const onRemoveFromConfig = vi.fn();
    useDragSortMock.mockReturnValue({
      sortedProviders: [providerA, live],
      sensors: [],
      handleDragEnd: vi.fn(),
    });
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_opencode_live_provider_ids`, () =>
        HttpResponse.json(["live"]),
      ),
    );

    renderWithQueryClient(
      <ProviderList
        {...baseProps}
        providers={{ a: providerA, live }}
        appId="opencode"
        onSwitch={onSwitch}
        onRemoveFromConfig={onRemoveFromConfig}
      />,
    );

    fireEvent.click(await screen.findByTestId("remove-live"));
    expect(onRemoveFromConfig).toHaveBeenCalledWith(live);
    fireEvent.click(screen.getByTestId("add-a"));
    expect(onSwitch).toHaveBeenCalledWith(providerA);
  });

  it.each(["mcode"] as const)(
    "uses native membership to add and remove %s providers",
    async (appId) => {
      const saved = createProvider({
        id: "saved",
        name: "Saved",
        meta: { liveConfigManaged: false },
      });
      const live = createProvider({
        id: "live",
        name: "Live",
        meta: { liveConfigManaged: true },
      });
      const onSwitch = vi.fn();
      const onRemoveFromConfig = vi.fn();
      useDragSortMock.mockReturnValue({
        sortedProviders: [saved, live],
        sensors: [],
        handleDragEnd: vi.fn(),
      });
      renderWithQueryClient(
        <ProviderList
          {...baseProps}
          providers={{ saved, live }}
          appId={appId}
          onSwitch={onSwitch}
          onRemoveFromConfig={onRemoveFromConfig}
        />,
      );
      fireEvent.click(await screen.findByTestId("remove-live"));
      expect(onRemoveFromConfig).toHaveBeenCalledWith(live);
      fireEvent.click(screen.getByTestId("add-saved"));
      expect(onSwitch).toHaveBeenCalledWith(saved);
    },
  );

  it("adds, switches and removes Kimi providers and marks only the native default-model owner as in use", () => {
    const current = createProvider({
      id: "current",
      name: "Current",
      meta: { liveConfigManaged: true },
    });
    const other = createProvider({
      id: "other",
      name: "Other",
      meta: { liveConfigManaged: true },
    });
    const saved = createProvider({
      id: "saved",
      name: "Saved",
      meta: { liveConfigManaged: false },
    });
    const onSwitch = vi.fn();
    const onSetAsDefault = vi.fn();
    const onRemoveFromConfig = vi.fn();
    useDragSortMock.mockReturnValue({
      sortedProviders: [current, other, saved],
      sensors: [],
      handleDragEnd: vi.fn(),
    });
    const props = {
      ...baseProps,
      appId: "kimi" as const,
      providers: { current, other, saved },
      onSwitch,
      onSetAsDefault,
      onRemoveFromConfig,
    };
    const client = createTestQueryClient();
    const { rerender } = render(
      <QueryClientProvider client={client}>
        <ProviderList {...props} currentProviderId="current" />
      </QueryClientProvider>,
    );
    expect(screen.getByTestId("status-current")).toHaveTextContent(
      "providerCard.status.default",
    );
    expect(lastProps("current")?.presentation.tone).toBe("direct");
    expect(lastProps("current")?.isCurrent).toBe(true);
    expect(screen.queryByTestId("switch-current")).not.toBeInTheDocument();
    expect(
      lastProps("current")?.presentation.deleteDisabledReason,
    ).toBeTruthy();
    expect(
      lastProps("current")?.presentation.buttons.find(
        (button: { key: string }) => button.key === "remove",
      )?.disabledReason,
    ).toBeTruthy();
    // 已添加的卡在「更多」菜单里「设为默认」；未添加的卡「添加」只写进配置
    expect(screen.queryByTestId("switch-other")).not.toBeInTheDocument();
    lastProps("other")
      ?.presentation.menuItems.find(
        (action: { key: string }) => action.key === "setDefault",
      )
      .onSelect();
    expect(onSetAsDefault).toHaveBeenLastCalledWith(other, undefined);
    expect(screen.queryByTestId("switch-saved")).not.toBeInTheDocument();
    fireEvent.click(screen.getByTestId("add-saved"));
    expect(onSwitch).toHaveBeenLastCalledWith(saved);
    fireEvent.click(screen.getByTestId("remove-other"));
    expect(onRemoveFromConfig).toHaveBeenCalledWith(other);
    rerender(
      <QueryClientProvider client={client}>
        <ProviderList {...props} currentProviderId="other" />
      </QueryClientProvider>,
    );
    expect(screen.queryByTestId("status-current")).not.toBeInTheDocument();
    expect(screen.getByTestId("status-other")).toHaveTextContent(
      "providerCard.status.default",
    );
    expect(
      lastProps("current")?.presentation.menuItems.map(
        (action: { key: string }) => action.key,
      ),
    ).toEqual(["setDefault"]);
  });

  describe("WorkBuddy official sign-in cards", () => {
    const bound = (id: string, accountId: string) =>
      createProvider({
        id,
        name: id,
        category: "official",
        meta: {
          authBinding: {
            source: "managed_account",
            authProvider: "workbuddy_account",
            accountId,
          },
        },
      });
    const wbAccount = (id: string) => ({
      id,
      provider: "workbuddy_account",
      login: id,
      avatar_url: null,
      authenticated_at: 0,
      is_default: id === "u-1",
      github_domain: "workbuddy",
      requires_reauth: false,
    });

    function setup(running: boolean) {
      const switched: unknown[] = [];
      server.use(
        http.post(`${TAURI_ENDPOINT}/auth_get_status`, () =>
          HttpResponse.json({
            provider: "workbuddy_account",
            authenticated: true,
            default_account_id: "u-1",
            accounts: [wbAccount("u-1"), wbAccount("u-2")],
          }),
        ),
        http.post(`${TAURI_ENDPOINT}/workbuddy_account_live_state`, () =>
          HttpResponse.json({
            running,
            signedIn: true,
            recognized: true,
            imported: true,
          }),
        ),
        http.post(
          `${TAURI_ENDPOINT}/auth_set_default_account`,
          async ({ request }) => {
            switched.push(await request.json());
            return HttpResponse.json(null);
          },
        ),
      );
      const a = bound("card-a", "u-1");
      const b = bound("card-b", "u-2");
      const custom = createProvider({
        id: "custom",
        meta: { liveConfigManaged: true },
      });
      useDragSortMock.mockReturnValue({
        sortedProviders: [a, b, custom],
        sensors: [],
        handleDragEnd: vi.fn(),
      });
      const onSwitch = vi.fn();
      renderWithQueryClient(
        <ProviderList
          {...baseProps}
          appId="workbuddy"
          providers={{ "card-a": a, "card-b": b, custom }}
          onSwitch={onSwitch}
          onRemoveFromConfig={vi.fn()}
        />,
      );
      return { switched, onSwitch };
    }

    it("adds another official card through the account switch, never through models.json", async () => {
      const { switched, onSwitch } = setup(false);
      const remove = await screen.findByTestId("remove-card-a");
      await waitFor(() => expect(remove).toBeDisabled());
      expect(lastProps("card-a")?.presentation.buttons[0].disabledReason).toBe(
        "workbuddy.official.onlyOne",
      );
      const button = screen.getByTestId("add-card-b");
      await waitFor(() => expect(button).toBeEnabled());
      fireEvent.click(button);
      await waitFor(() =>
        expect(switched).toEqual([
          { authProvider: "workbuddy_account", accountId: "u-2" },
        ]),
      );
      // 官方卡不走「添加到配置」；自定义模型卡照旧可以移除
      expect(onSwitch).not.toHaveBeenCalled();
      expect(screen.getByTestId("remove-custom")).toBeEnabled();
    });

    it("disables adding while WorkBuddy is running", async () => {
      const { switched } = setup(true);
      const button = await screen.findByTestId("add-card-b");
      await waitFor(() => expect(button).toBeDisabled());
      expect(lastProps("card-b")?.presentation.buttons[0].disabledReason).toBe(
        "workbuddy.official.quitFirst",
      );
      expect(switched).toEqual([]);
    });
  });

  it("does not mark any Kimi provider as current when the native selection is missing", () => {
    const provider = createProvider({
      id: "live",
      meta: { liveConfigManaged: true },
    });
    useDragSortMock.mockReturnValue({
      sortedProviders: [provider],
      sensors: [],
      handleDragEnd: vi.fn(),
    });
    renderWithQueryClient(
      <ProviderList
        {...baseProps}
        appId="kimi"
        providers={{ live: provider }}
      />,
    );
    expect(screen.queryByTestId("status-live")).not.toBeInTheDocument();
    expect(
      lastProps("live")?.presentation.menuItems.map(
        (action: { key: string }) => action.key,
      ),
    ).toEqual(["setDefault"]);
  });

  it("marks the native Kimi OAuth card as official without marking API-key presets", () => {
    const official = createProvider({
      id: "managed:kimi-code",
      name: "Kimi Official",
      icon: "kimi",
      settingsConfig: {
        provider: { type: "kimi", oauth: { key: "oauth/kimi-code" } },
        models: {},
      },
      meta: { liveConfigManaged: true },
    });
    const apiKey = createProvider({
      id: "kimi-coding",
      name: "Kimi For Coding",
      category: "cn_official",
      meta: { liveConfigManaged: true },
    });
    useDragSortMock.mockReturnValue({
      sortedProviders: [official, apiKey],
      sensors: [],
      handleDragEnd: vi.fn(),
    });
    renderWithQueryClient(
      <ProviderList
        {...baseProps}
        appId="kimi"
        currentProviderId={official.id}
        providers={{ [official.id]: official, [apiKey.id]: apiKey }}
      />,
    );
    expect(lastProps(official.id)?.presentation.chips).toContainEqual({
      key: "official",
      label: "providerCard.chip.official",
      tone: "outline",
    });
    expect(lastProps(official.id)?.presentation.status.label).toBe(
      "providerCard.status.default",
    );
    expect(lastProps(apiKey.id)?.presentation.chips).toEqual([]);
  });

  it.each([{ ctrlKey: true }, { metaKey: true }])(
    "keeps search in the list flow and restores cards on close (%o)",
    async (shortcut) => {
      const alpha = createProvider({ id: "alpha", name: "Alpha Labs" });
      const beta = createProvider({ id: "beta", name: "Beta Works" });
      const onEdit = vi.fn();
      useDragSortMock.mockReturnValue({
        sortedProviders: [alpha, beta],
        sensors: [],
        handleDragEnd: vi.fn(),
      });

      const { container } = renderWithQueryClient(
        <ProviderList
          {...baseProps}
          providers={{ alpha, beta }}
          appId="codex"
          switchMode={switchMode()}
          onEdit={onEdit}
        />,
      );

      fireEvent.keyDown(window, { key: "f", ...shortcut });
      const input = screen.getByRole("textbox", { name: "Search providers" });
      // A body portal with fixed positioning covers the first card's actions.
      // Keep the panel before the cards in the list's normal document flow.
      expect(container).toContainElement(input);
      const list = container.firstElementChild!;
      const panel = list.firstElementChild!;
      expect(panel).toContainElement(input);
      expect(panel).not.toHaveClass("fixed");
      expect(panel).not.toHaveClass("absolute");
      expect(panel.nextElementSibling).toContainElement(
        screen.getByTestId("provider-card-alpha"),
      );
      await waitFor(() => expect(input).toHaveFocus());

      fireEvent.change(input, { target: { value: "beta" } });
      expect(
        screen.queryByTestId("provider-card-alpha"),
      ).not.toBeInTheDocument();
      fireEvent.click(screen.getByTestId("edit-beta"));
      expect(onEdit).toHaveBeenCalledWith(beta);

      fireEvent.keyDown(window, { key: "Escape" });
      await waitFor(() => expect(input).not.toBeInTheDocument());
      expect(screen.getByTestId("provider-card-alpha")).toBeInTheDocument();

      fireEvent.keyDown(window, { key: "f", ...shortcut });
      const reopened = screen.getByRole("textbox", {
        name: "Search providers",
      });
      expect(reopened).toHaveValue("beta");
      fireEvent.click(screen.getByRole("button", { name: "Clear" }));
      expect(screen.getByTestId("provider-card-alpha")).toBeInTheDocument();
      fireEvent.click(
        screen.getByRole("button", { name: "Close provider search" }),
      );
      await waitFor(() => expect(reopened).not.toBeInTheDocument());
    },
  );

  it.each([
    { shortcut: { ctrlKey: true }, controlled: false },
    { shortcut: { metaKey: true }, controlled: false },
    { shortcut: { ctrlKey: true }, controlled: true },
    { shortcut: { metaKey: true }, controlled: true },
  ])(
    "refocuses an already open search panel (%o)",
    async ({ shortcut, controlled }) => {
      const providers = Array.from({ length: 30 }, (_, index) =>
        createProvider({ id: `provider-${index}`, name: `Provider ${index}` }),
      );
      useDragSortMock.mockReturnValue({
        sortedProviders: providers,
        sensors: [],
        handleDragEnd: vi.fn(),
      });
      function SearchList() {
        const [open, setOpen] = useState(false);
        return (
          <div
            data-testid="scroll-container"
            style={{ height: 200, overflowY: "auto" }}
          >
            <ProviderList
              {...baseProps}
              providers={Object.fromEntries(
                providers.map((provider) => [provider.id, provider]),
              )}
              appId="claude"
              {...(controlled
                ? { searchOpen: open, onSearchOpenChange: setOpen }
                : {})}
            />
          </div>
        );
      }
      renderWithQueryClient(<SearchList />);
      fireEvent.keyDown(window, { key: "f", ...shortcut });
      const input = screen.getByRole("textbox", {
        name: "Search providers",
      }) as HTMLInputElement;
      await waitFor(() => expect(input).toHaveFocus());
      fireEvent.change(input, { target: { value: "Provider" } });
      const scrollIntoView = vi.fn();
      input.scrollIntoView = scrollIntoView;

      // jsdom has no layout: model scrolling away and assert the browser scroll request.
      const scrollContainer = screen.getByTestId("scroll-container");
      for (let invocation = 1; invocation <= 2; invocation++) {
        scrollContainer.scrollTop = 1000;
        screen.getByTestId("edit-provider-29").focus();
        expect(input).not.toHaveFocus();
        const event = new KeyboardEvent("keydown", {
          key: "f",
          ...shortcut,
          cancelable: true,
        });
        fireEvent(window, event);
        expect(event.defaultPrevented).toBe(true);
        await waitFor(() => expect(input).toHaveFocus());
        expect(input.selectionStart).toBe(0);
        expect(input.selectionEnd).toBe("Provider".length);
        expect(scrollIntoView).toHaveBeenCalledTimes(invocation);
        expect(scrollIntoView).toHaveBeenLastCalledWith({ block: "nearest" });
      }
    },
  );

  it.each(["input", "textarea", "select", "contenteditable"])(
    "does not steal the search shortcut from another %s",
    async (targetType) => {
      const provider = createProvider();
      useDragSortMock.mockReturnValue({
        sortedProviders: [provider],
        sensors: [],
        handleDragEnd: vi.fn(),
      });
      renderWithQueryClient(
        <ProviderList
          {...baseProps}
          providers={{ [provider.id]: provider }}
          appId="claude"
        />,
      );
      fireEvent.keyDown(window, { key: "f", ctrlKey: true });
      const input = screen.getByRole("textbox", { name: "Search providers" });
      await waitFor(() => expect(input).toHaveFocus());
      const scrollIntoView = vi.fn();
      input.scrollIntoView = scrollIntoView;
      const target = document.createElement(
        targetType === "contenteditable" ? "div" : targetType,
      );
      if (targetType === "contenteditable") {
        target.tabIndex = 0;
        // jsdom does not implement isContentEditable.
        Object.defineProperty(target, "isContentEditable", { value: true });
      }
      document.body.appendChild(target);
      try {
        target.focus();
        const event = new KeyboardEvent("keydown", {
          key: "f",
          ctrlKey: true,
          cancelable: true,
        });
        fireEvent(window, event);
        expect(event.defaultPrevented).toBe(false);
        expect(target).toHaveFocus();
        expect(scrollIntoView).not.toHaveBeenCalled();
      } finally {
        target.remove();
      }
    },
  );

  it("renders the search field into the mode row slot instead of the list", async () => {
    const alpha = createProvider({ id: "alpha", name: "Alpha Labs" });
    useDragSortMock.mockReturnValue({
      sortedProviders: [alpha],
      sensors: [],
      handleDragEnd: vi.fn(),
    });
    const slot = document.createElement("div");
    document.body.appendChild(slot);
    try {
      const { container } = renderWithQueryClient(
        <ProviderList
          {...baseProps}
          providers={{ alpha }}
          appId="codex"
          switchMode={switchMode()}
          searchSlot={slot}
        />,
      );

      fireEvent.keyDown(window, { key: "f", ctrlKey: true });
      const input = screen.getByRole("textbox", { name: "Search providers" });
      expect(slot).toContainElement(input);
      expect(container).not.toContainElement(input);
      await waitFor(() => expect(input).toHaveFocus());
    } finally {
      slot.remove();
    }
  });

  it("renders nothing for a mode row slot that is not mounted yet", () => {
    const alpha = createProvider({ id: "alpha", name: "Alpha Labs" });
    useDragSortMock.mockReturnValue({
      sortedProviders: [alpha],
      sensors: [],
      handleDragEnd: vi.fn(),
    });
    renderWithQueryClient(
      <ProviderList
        {...baseProps}
        providers={{ alpha }}
        appId="codex"
        switchMode={switchMode()}
        searchSlot={null}
        searchOpen
      />,
    );

    expect(
      screen.queryByRole("textbox", { name: "Search providers" }),
    ).not.toBeInTheDocument();
    expect(screen.getByTestId("provider-card-alpha")).toBeInTheDocument();
  });

  it("puts the search field beside the first section title and keeps it while no provider matches", async () => {
    const live = createProvider({ id: "live", name: "Live Labs" });
    const other = createProvider({ id: "other", name: "Other Works" });
    useDragSortMock.mockReturnValue({
      sortedProviders: [live, other],
      sensors: [],
      handleDragEnd: vi.fn(),
    });
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_opencode_live_provider_ids`, () =>
        HttpResponse.json(["live"]),
      ),
    );

    renderWithQueryClient(
      <ProviderList
        {...baseProps}
        providers={{ live, other }}
        appId="opencode"
      />,
    );

    const heading = await screen.findByRole("heading", {
      name: "providerCard.section.added",
    });
    fireEvent.keyDown(window, { key: "f", ctrlKey: true });
    const input = screen.getByRole("textbox", { name: "Search providers" });
    // 同一行：标题和搜索框共用列表的第一行，第一个分组里不再重复画标题
    const header = input.closest("div.min-h-8");
    expect(header).toContainElement(heading);
    expect(
      screen.getAllByRole("heading", { name: "providerCard.section.added" }),
    ).toHaveLength(1);
    await waitFor(() => expect(input).toHaveFocus());

    fireEvent.change(input, { target: { value: "nothing-matches" } });
    expect(screen.getByText("No providers match your search.")).toBeVisible();
    // 结果清空时输入框还是同一个节点，焦点不丢
    expect(screen.getByRole("textbox", { name: "Search providers" })).toBe(
      input,
    );
    expect(input).toHaveFocus();
  });

  it("adds the search row only while searching when the list has no section title", async () => {
    const desk = createProvider({ id: "desk", name: "Desk Relay" });
    useDragSortMock.mockReturnValue({
      sortedProviders: [desk],
      sensors: [],
      handleDragEnd: vi.fn(),
    });

    const { container } = renderWithQueryClient(
      <ProviderList
        {...baseProps}
        providers={{ desk }}
        appId="claude-desktop"
        switchMode={switchMode()}
      />,
    );

    const list = container.firstElementChild!;
    expect(list.firstElementChild).toContainElement(
      screen.getByTestId("provider-card-desk"),
    );

    fireEvent.keyDown(window, { key: "f", ctrlKey: true });
    const input = screen.getByRole("textbox", { name: "Search providers" });
    expect(list.firstElementChild).toContainElement(input);
    expect(list.firstElementChild?.nextElementSibling).toContainElement(
      screen.getByTestId("provider-card-desk"),
    );

    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() => expect(input).not.toBeInTheDocument());
    expect(list.firstElementChild).toContainElement(
      screen.getByTestId("provider-card-desk"),
    );
  });

  it("filters providers with the search input", () => {
    const providerAlpha = createProvider({ id: "alpha", name: "Alpha Labs" });
    const providerBeta = createProvider({ id: "beta", name: "Beta Works" });

    useDragSortMock.mockReturnValue({
      sortedProviders: [providerAlpha, providerBeta],
      sensors: [],
      handleDragEnd: vi.fn(),
    });

    renderWithQueryClient(
      <ProviderList
        providers={{ alpha: providerAlpha, beta: providerBeta }}
        currentProviderId=""
        appId="claude"
        onSwitch={vi.fn()}
        onEdit={vi.fn()}
        onDelete={vi.fn()}
        onDuplicate={vi.fn()}
        onOpenWebsite={vi.fn()}
      />,
    );

    fireEvent.keyDown(window, { key: "f", metaKey: true });
    const searchInput = screen.getByPlaceholderText(
      "Search name, notes, or URL...",
    );
    // Initially both providers are rendered
    expect(screen.getByTestId("provider-card-alpha")).toBeInTheDocument();
    expect(screen.getByTestId("provider-card-beta")).toBeInTheDocument();

    fireEvent.change(searchInput, { target: { value: "beta" } });
    expect(screen.queryByTestId("provider-card-alpha")).not.toBeInTheDocument();
    expect(screen.getByTestId("provider-card-beta")).toBeInTheDocument();

    fireEvent.change(searchInput, { target: { value: "gamma" } });
    expect(screen.queryByTestId("provider-card-alpha")).not.toBeInTheDocument();
    expect(screen.queryByTestId("provider-card-beta")).not.toBeInTheDocument();
    expect(
      screen.getByText("No providers match your search."),
    ).toBeInTheDocument();
  });

  it("matches the API address and stops filtering once the panel closes", () => {
    const relay = createProvider({
      id: "relay",
      name: "My Relay",
      settingsConfig: {
        env: { ANTHROPIC_BASE_URL: "https://api.relay-example.com" },
      },
    });
    const other = createProvider({ id: "other", name: "Other" });

    useDragSortMock.mockReturnValue({
      sortedProviders: [relay, other],
      sensors: [],
      handleDragEnd: vi.fn(),
    });

    const props = {
      providers: { relay, other },
      currentProviderId: "",
      appId: "claude" as const,
      onSwitch: vi.fn(),
      onEdit: vi.fn(),
      onDelete: vi.fn(),
      onDuplicate: vi.fn(),
      onOpenWebsite: vi.fn(),
    };
    const onSearchOpenChange = vi.fn();
    const queryClient = createTestQueryClient();
    const ui = (searchOpen: boolean) => (
      <QueryClientProvider client={queryClient}>
        <ProviderList
          {...props}
          searchOpen={searchOpen}
          onSearchOpenChange={onSearchOpenChange}
        />
      </QueryClientProvider>
    );
    const { rerender } = render(ui(true));

    fireEvent.change(
      screen.getByPlaceholderText("Search name, notes, or URL..."),
      { target: { value: "relay-example" } },
    );
    expect(screen.getByTestId("provider-card-relay")).toBeInTheDocument();
    expect(screen.queryByTestId("provider-card-other")).not.toBeInTheDocument();

    fireEvent.keyDown(window, { key: "Escape" });
    expect(onSearchOpenChange).toHaveBeenCalledWith(false);

    rerender(ui(false));
    expect(screen.getByTestId("provider-card-other")).toBeInTheDocument();
  });

  it("ignores list search shortcuts while a full-screen panel is open", () => {
    const provider = createProvider({ id: "alpha", name: "Alpha Labs" });
    useDragSortMock.mockReturnValue({
      sortedProviders: [provider],
      sensors: [],
      handleDragEnd: vi.fn(),
    });

    renderWithQueryClient(
      <>
        <ProviderList
          providers={{ alpha: provider }}
          currentProviderId=""
          appId="claude"
          onSwitch={vi.fn()}
          onEdit={vi.fn()}
          onDelete={vi.fn()}
          onDuplicate={vi.fn()}
          onOpenWebsite={vi.fn()}
        />
        <FullScreenPanel isOpen title="Edit provider" onClose={vi.fn()}>
          <input aria-label="Provider name" />
        </FullScreenPanel>
      </>,
    );

    fireEvent.keyDown(window, { key: "f", metaKey: true });

    expect(
      screen.queryByPlaceholderText("Search name, notes, or URL..."),
    ).not.toBeInTheDocument();
    expect(screen.getByTestId("provider-card-alpha")).toBeInTheDocument();
  });

  it("does not manufacture a Pi selection summary card", async () => {
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_pi_current_state`, () =>
        HttpResponse.json({
          enabledProviderIds: [],
        }),
      ),
    );

    renderWithQueryClient(
      <ProviderList
        providers={{}}
        currentProviderId=""
        appId="pi"
        onSwitch={vi.fn()}
        onEdit={vi.fn()}
        onDelete={vi.fn()}
        onDuplicate={vi.fn()}
        onOpenWebsite={vi.fn()}
        onCreate={vi.fn()}
      />,
    );

    expect(await screen.findByText("pi.empty.title")).toBeInTheDocument();
    expect(providerCardRenderSpy).not.toHaveBeenCalled();
    expect(
      screen.queryByRole("button", { name: "provider.addProvider" }),
    ).not.toBeInTheDocument();
  });

  it("does not expose proxy or failover actions on Pi provider cards", async () => {
    const currentProvider = createProvider({
      id: "current-pi",
      name: "Current Pi",
    });
    const inactiveProvider = createProvider({
      id: "inactive-pi",
      name: "Inactive Pi",
    });
    useDragSortMock.mockReturnValue({
      sortedProviders: [currentProvider, inactiveProvider],
      sensors: [],
      handleDragEnd: vi.fn(),
    });
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_pi_current_state`, () =>
        HttpResponse.json({
          enabledProviderIds: ["current-pi", "inactive-pi"],
        }),
      ),
    );

    renderWithQueryClient(
      <ProviderList
        providers={{
          [currentProvider.id]: currentProvider,
          [inactiveProvider.id]: inactiveProvider,
        }}
        currentProviderId="current-pi"
        appId="pi"
        onSwitch={vi.fn()}
        onEdit={vi.fn()}
        onDelete={vi.fn()}
        onDuplicate={vi.fn()}
        onOpenWebsite={vi.fn()}
      />,
    );

    await waitFor(() => {
      const currentCards = providerCardRenderSpy.mock.calls
        .map(([props]) => props)
        .filter((props) => props.provider.id === "current-pi");
      const inactiveCards = providerCardRenderSpy.mock.calls
        .map(([props]) => props)
        .filter((props) => props.provider.id === "inactive-pi");
      expect(currentCards).not.toHaveLength(0);
      expect(inactiveCards).not.toHaveLength(0);
      // Pi 只有启用 / 停用，没有路由、队列、健康状态
      for (const props of [currentCards.at(-1), inactiveCards.at(-1)]) {
        expect(props.isCurrent).toBe(false);
        expect(props.presentation.showHealth).toBeFalsy();
        expect(props.presentation.move).toBeUndefined();
        expect(
          props.presentation.buttons.map((button: any) => button.key),
        ).toEqual(["remove"]);
      }
    });
  });

  it("derives Pi membership only from the native provider ID list", async () => {
    const provider = createProvider({
      id: "drifted-pi",
      name: "Saved Pi",
      settingsConfig: { models: [{ id: "saved-model" }] },
    });
    useDragSortMock.mockReturnValue({
      sortedProviders: [provider],
      sensors: [],
      handleDragEnd: vi.fn(),
    });
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_pi_current_state`, () =>
        HttpResponse.json({
          enabledProviderIds: ["drifted-pi"],
        }),
      ),
    );

    renderWithQueryClient(
      <ProviderList
        providers={{ [provider.id]: provider }}
        currentProviderId=""
        appId="pi"
        onSwitch={vi.fn()}
        onEdit={vi.fn()}
        onDelete={vi.fn()}
        onDuplicate={vi.fn()}
        onOpenWebsite={vi.fn()}
      />,
    );

    await waitFor(() => {
      const latestCardProps = providerCardRenderSpy.mock.calls
        .map(([props]) => props)
        .filter((props) => props.provider.id === provider.id)
        .at(-1);
      expect(latestCardProps).toMatchObject({
        isCurrent: false,
        presentation: { buttons: [{ key: "remove" }] },
      });
      expect(latestCardProps.presentation.deleteDisabledReason).toBeUndefined();
    });
  });

  it("sets an inactive Pi provider through the ordinary provider action", async () => {
    const provider = createProvider({
      id: "inactive-pi",
      name: "Inactive Pi",
      settingsConfig: {
        models: [
          { id: "model-a", name: "Model A" },
          { id: "model-b", name: "Model B" },
        ],
      },
    });
    const onSwitch = vi.fn();
    useDragSortMock.mockReturnValue({
      sortedProviders: [provider],
      sensors: [],
      handleDragEnd: vi.fn(),
    });
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_pi_current_state`, () =>
        HttpResponse.json({
          enabledProviderIds: ["other-pi"],
        }),
      ),
    );

    renderWithQueryClient(
      <ProviderList
        providers={{ [provider.id]: provider }}
        currentProviderId=""
        appId="pi"
        onSwitch={onSwitch}
        onEdit={vi.fn()}
        onDelete={vi.fn()}
        onDuplicate={vi.fn()}
        onOpenWebsite={vi.fn()}
      />,
    );

    // 读到 Pi 当前配置之前不能改
    const enable = await screen.findByTestId("enable-inactive-pi");
    await waitFor(() => expect(enable).toBeEnabled());
    fireEvent.click(enable);
    expect(onSwitch).toHaveBeenCalledWith(provider);
  });

  it("does not use legacy metadata when Pi's authoritative state is unavailable", async () => {
    const provider = createProvider({
      id: "legacy-pi",
      name: "Legacy Pi",
      meta: { liveConfigManaged: true },
    });
    useDragSortMock.mockReturnValue({
      sortedProviders: [provider],
      sensors: [],
      handleDragEnd: vi.fn(),
    });
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_pi_current_state`, () =>
        HttpResponse.json("current state unavailable", { status: 500 }),
      ),
    );

    renderWithQueryClient(
      <ProviderList
        providers={{ [provider.id]: provider }}
        currentProviderId=""
        appId="pi"
        onSwitch={vi.fn()}
        onEdit={vi.fn()}
        onDelete={vi.fn()}
        onDuplicate={vi.fn()}
        onOpenWebsite={vi.fn()}
      />,
    );

    await screen.findByText("无法读取 Pi 当前配置");
    await waitFor(() => {
      const latestCardProps = providerCardRenderSpy.mock.calls
        .map(([props]) => props)
        .filter((props) => props.provider.id === provider.id)
        .at(-1);
      expect(latestCardProps).toMatchObject({
        isCurrent: false,
        presentation: { buttons: [{ key: "enable" }] },
      });
      expect(latestCardProps.presentation.deleteDisabledReason).toBe(
        "pi.current.stateUnavailableHint",
      );
    });
  });

  describe("Hermes providers from the providers: dict", () => {
    const dictProvider = createProvider({
      id: "dict-provider",
      name: "Dict Provider",
      settingsConfig: { _cc_source: "providers_dict" },
    });
    const latestPresentation = () =>
      providerCardRenderSpy.mock.calls
        .map(([props]) => props)
        .filter((props) => props.provider.id === dictProvider.id)
        .at(-1)?.presentation;

    function renderHermes(liveIds: () => Response) {
      useDragSortMock.mockReturnValue({
        sortedProviders: [dictProvider],
        sensors: [],
        handleDragEnd: vi.fn(),
      });
      server.use(
        http.post(`${TAURI_ENDPOINT}/get_hermes_live_provider_ids`, liveIds),
      );
      return renderWithQueryClient(
        <ProviderList
          providers={{ [dictProvider.id]: dictProvider }}
          currentProviderId=""
          appId="hermes"
          onSwitch={vi.fn()}
          onEdit={vi.fn()}
          onDelete={vi.fn()}
          onDuplicate={vi.fn()}
          onOpenWebsite={vi.fn()}
        />,
      );
    }

    it("can be deleted once Hermes no longer defines them", async () => {
      renderHermes(() => HttpResponse.json([]));

      await waitFor(() =>
        expect(latestPresentation()).toMatchObject({
          editDisabledReason: undefined,
          deleteDisabledReason: undefined,
        }),
      );
    });

    it("stay read-only while Hermes still defines them", async () => {
      renderHermes(() => HttpResponse.json([dictProvider.id]));

      await waitFor(() =>
        expect(latestPresentation()?.deleteDisabledReason).toBe(
          "provider.managedByHermesHint",
        ),
      );
    });

    it("stay read-only when the Hermes config cannot be read", async () => {
      renderHermes(() =>
        HttpResponse.json("Failed to parse Hermes config as YAML", {
          status: 500,
        }),
      );

      await screen.findByText("无法读取 apps.hermes 配置文件");
      await waitFor(() =>
        expect(latestPresentation()?.deleteDisabledReason).toBe(
          "provider.managedByHermesHint",
        ),
      );
    });

    it("lock again when re-reading the Hermes config fails", async () => {
      const { queryClient } = renderHermes(() => HttpResponse.json([]));
      await waitFor(() =>
        expect(latestPresentation()).toMatchObject({
          deleteDisabledReason: undefined,
        }),
      );

      // 刷新失败时 React Query 保留旧的 []，不能据此继续放开
      server.use(
        http.post(`${TAURI_ENDPOINT}/get_hermes_live_provider_ids`, () =>
          HttpResponse.json("Failed to parse Hermes config as YAML", {
            status: 500,
          }),
        ),
      );
      await queryClient.invalidateQueries({
        queryKey: hermesKeys.liveProviderIds,
      });

      await waitFor(() =>
        expect(latestPresentation()?.deleteDisabledReason).toBe(
          "provider.managedByHermesHint",
        ),
      );
    });
  });

  it("warns when an additive app's live config cannot be read", async () => {
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_hermes_live_provider_ids`, () =>
        HttpResponse.json("Failed to parse Hermes config as YAML", {
          status: 500,
        }),
      ),
    );

    renderWithQueryClient(
      <ProviderList
        providers={{}}
        currentProviderId=""
        appId="hermes"
        onSwitch={vi.fn()}
        onEdit={vi.fn()}
        onDelete={vi.fn()}
        onDuplicate={vi.fn()}
        onOpenWebsite={vi.fn()}
      />,
    );

    await screen.findByText("无法读取 apps.hermes 配置文件");
    expect(
      screen.getByText(/Failed to parse Hermes config as YAML/),
    ).toBeInTheDocument();
  });

  it("keeps Pi provider creation on the page-level add action", async () => {
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_pi_current_state`, () =>
        HttpResponse.json({
          enabledProviderIds: [],
        }),
      ),
    );

    renderWithQueryClient(
      <ProviderList
        providers={{}}
        currentProviderId=""
        appId="pi"
        onSwitch={vi.fn()}
        onEdit={vi.fn()}
        onDelete={vi.fn()}
        onDuplicate={vi.fn()}
        onOpenWebsite={vi.fn()}
        onCreate={vi.fn()}
      />,
    );

    await screen.findByText("pi.empty.title");
    expect(
      screen.queryByRole("button", { name: "provider.importCurrent" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "provider.addProvider" }),
    ).not.toBeInTheDocument();
  });

  it("does not tell MiniMax Code users to click a missing import button", async () => {
    renderWithQueryClient(
      <ProviderList
        providers={{}}
        currentProviderId=""
        appId="mcode"
        onSwitch={vi.fn()}
        onEdit={vi.fn()}
        onDelete={vi.fn()}
        onDuplicate={vi.fn()}
        onOpenWebsite={vi.fn()}
        onCreate={vi.fn()}
      />,
    );

    await screen.findByText("mcode.empty.title");
    expect(screen.getByText("mcode.empty.description")).toBeInTheDocument();
    expect(
      screen.queryByText("provider.noProvidersDescription"),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "provider.importCurrent" }),
    ).not.toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "provider.addProvider" }),
    ).toBeInTheDocument();
  });

  it("shows the signed-in DeepSeek account as an official card under Added", async () => {
    dshAccountStatusMock.mockReturnValue({
      data: { signedIn: true, expired: false, profile: { name: "Jason" } },
    });
    renderWithQueryClient(
      <ProviderList
        providers={{}}
        currentProviderId=""
        appId="dsh"
        onSwitch={vi.fn()}
        onEdit={vi.fn()}
        onDelete={vi.fn()}
        onDuplicate={vi.fn()}
        onOpenWebsite={vi.fn()}
        onCreate={vi.fn()}
      />,
    );

    expect(await screen.findByTestId("dsh-account-card")).toHaveTextContent(
      "Jason",
    );
    expect(screen.getByText("providerCard.section.added")).toBeInTheDocument();
    expect(
      screen.queryByText("providerCard.section.addedEmpty"),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "provider.addProvider" }),
    ).not.toBeInTheDocument();
  });

  it("keeps the empty state and no account card while signed out of DeepSeek", async () => {
    dshAccountStatusMock.mockReturnValue({
      data: { signedIn: false, expired: false, profile: null },
    });
    renderWithQueryClient(
      <ProviderList
        providers={{}}
        currentProviderId=""
        appId="dsh"
        onSwitch={vi.fn()}
        onEdit={vi.fn()}
        onDelete={vi.fn()}
        onDuplicate={vi.fn()}
        onOpenWebsite={vi.fn()}
        onCreate={vi.fn()}
      />,
    );

    expect(
      await screen.findByRole("button", { name: "provider.addProvider" }),
    ).toBeInTheDocument();
    expect(screen.queryByTestId("dsh-account-card")).not.toBeInTheDocument();
  });
});

describe("ProviderList official-only quick-start guide", () => {
  beforeEach(() => {
    window.localStorage.clear();
  });
  afterEach(() => {
    window.localStorage.clear();
  });

  const makeSwitchMode = (
    view: "direct" | "route" | "stack" = "direct",
  ): SwitchModeProps => ({
    active: view,
    view,
    directId: "claude-official",
    routeId: null,
    failoverOn: false,
    queue: [],
    stackMembers: new Map(),
    serviceRunning: false,
    routingReason: () => "",
    actions: {
      switchDirect: vi.fn(),
      needsRouteDialog: vi.fn(),
      exitAndUse: vi.fn(),
      routeTo: vi.fn(),
      queueAdd: vi.fn(),
      queueRemove: vi.fn(),
      queueMove: vi.fn(),
      stackAdd: vi.fn(),
      stackRemove: vi.fn(),
      stackSetDefault: vi.fn(),
    },
  });

  it("renders guide with live config path and actions when only official providers exist", async () => {
    const official = createProvider({
      id: "claude-official",
      name: "Claude Official",
      category: "official",
    });
    useDragSortMock.mockReturnValue({
      sortedProviders: [official],
      sensors: [],
      handleDragEnd: vi.fn(),
    });
    const onCreate = vi.fn();
    const onOpenAppConfigSettings = vi.fn();
    let importCalled = false;
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_config_status`, () =>
        HttpResponse.json({
          exists: true,
          path: "/Users/alice/.claude/settings.json",
        }),
      ),
      http.post(`${TAURI_ENDPOINT}/import_default_config`, () => {
        importCalled = true;
        return HttpResponse.json(true);
      }),
    );

    renderWithQueryClient(
      <ProviderList
        providers={{ [official.id]: official }}
        currentProviderId={official.id}
        appId="claude"
        switchMode={makeSwitchMode("direct")}
        onSwitch={vi.fn()}
        onEdit={vi.fn()}
        onDelete={vi.fn()}
        onDuplicate={vi.fn()}
        onOpenWebsite={vi.fn()}
        onCreate={onCreate}
        onOpenAppConfigSettings={onOpenAppConfigSettings}
      />,
    );

    expect(
      await screen.findByTestId("official-only-guide"),
    ).toBeInTheDocument();
    expect(
      await screen.findByText("provider.officialOnlyGuide.liveConfigFound"),
    ).toBeInTheDocument();

    fireEvent.click(
      screen.getByRole("button", { name: "provider.openDirectorySettings" }),
    );
    expect(onOpenAppConfigSettings).toHaveBeenCalledTimes(1);

    fireEvent.click(
      screen.getByRole("button", { name: "provider.addProvider" }),
    );
    expect(onCreate).toHaveBeenCalledTimes(1);

    fireEvent.click(
      screen.getByRole("button", { name: "provider.importCurrent" }),
    );
    await waitFor(() => expect(importCalled).toBe(true));
  });

  it("hides the guide when a non-official provider exists, when searching, or outside direct view", () => {
    const official = createProvider({
      id: "claude-official",
      name: "Claude Official",
      category: "official",
    });
    const thirdParty = createProvider({
      id: "deepseek",
      name: "DeepSeek",
      category: "third_party",
    });

    useDragSortMock.mockReturnValue({
      sortedProviders: [official, thirdParty],
      sensors: [],
      handleDragEnd: vi.fn(),
    });
    const mixed = renderWithQueryClient(
      <ProviderList
        providers={{ [official.id]: official, [thirdParty.id]: thirdParty }}
        currentProviderId={official.id}
        appId="claude"
        switchMode={makeSwitchMode("direct")}
        onSwitch={vi.fn()}
        onEdit={vi.fn()}
        onDelete={vi.fn()}
        onDuplicate={vi.fn()}
        onOpenWebsite={vi.fn()}
        onCreate={vi.fn()}
      />,
    );
    expect(screen.queryByTestId("official-only-guide")).not.toBeInTheDocument();
    mixed.unmount();

    useDragSortMock.mockReturnValue({
      sortedProviders: [official],
      sensors: [],
      handleDragEnd: vi.fn(),
    });
    const routeView = renderWithQueryClient(
      <ProviderList
        providers={{ [official.id]: official }}
        currentProviderId={official.id}
        appId="claude"
        switchMode={makeSwitchMode("route")}
        onSwitch={vi.fn()}
        onEdit={vi.fn()}
        onDelete={vi.fn()}
        onDuplicate={vi.fn()}
        onOpenWebsite={vi.fn()}
        onCreate={vi.fn()}
      />,
    );
    expect(screen.queryByTestId("official-only-guide")).not.toBeInTheDocument();
    routeView.unmount();

    renderWithQueryClient(
      <ProviderList
        providers={{ [official.id]: official }}
        currentProviderId={official.id}
        appId="claude"
        switchMode={makeSwitchMode("direct")}
        searchOpen
        onSwitch={vi.fn()}
        onEdit={vi.fn()}
        onDelete={vi.fn()}
        onDuplicate={vi.fn()}
        onOpenWebsite={vi.fn()}
        onCreate={vi.fn()}
      />,
    );
    fireEvent.change(
      screen.getByPlaceholderText("Search name, notes, or URL..."),
      { target: { value: "claude" } },
    );
    expect(screen.queryByTestId("official-only-guide")).not.toBeInTheDocument();
  });

  it("persists dismissal per app in localStorage", async () => {
    const official = createProvider({
      id: "claude-official",
      name: "Claude Official",
      category: "official",
    });
    useDragSortMock.mockReturnValue({
      sortedProviders: [official],
      sensors: [],
      handleDragEnd: vi.fn(),
    });

    const first = renderWithQueryClient(
      <ProviderList
        providers={{ [official.id]: official }}
        currentProviderId={official.id}
        appId="claude"
        switchMode={makeSwitchMode("direct")}
        onSwitch={vi.fn()}
        onEdit={vi.fn()}
        onDelete={vi.fn()}
        onDuplicate={vi.fn()}
        onOpenWebsite={vi.fn()}
        onCreate={vi.fn()}
      />,
    );

    expect(
      await screen.findByTestId("official-only-guide"),
    ).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "common.close" }));
    expect(screen.queryByTestId("official-only-guide")).not.toBeInTheDocument();
    expect(
      window.localStorage.getItem(
        "cc-switch:dismissed-official-only-guide:claude",
      ),
    ).toBe("1");
    first.unmount();

    const reopened = renderWithQueryClient(
      <ProviderList
        providers={{ [official.id]: official }}
        currentProviderId={official.id}
        appId="claude"
        switchMode={makeSwitchMode("direct")}
        onSwitch={vi.fn()}
        onEdit={vi.fn()}
        onDelete={vi.fn()}
        onDuplicate={vi.fn()}
        onOpenWebsite={vi.fn()}
        onCreate={vi.fn()}
      />,
    );
    expect(screen.queryByTestId("official-only-guide")).not.toBeInTheDocument();
    reopened.unmount();

    const codexOfficial = createProvider({
      id: "codex-official",
      name: "OpenAI Official",
      category: "official",
    });
    useDragSortMock.mockReturnValue({
      sortedProviders: [codexOfficial],
      sensors: [],
      handleDragEnd: vi.fn(),
    });
    renderWithQueryClient(
      <ProviderList
        providers={{ [codexOfficial.id]: codexOfficial }}
        currentProviderId={codexOfficial.id}
        appId="codex"
        switchMode={makeSwitchMode("direct")}
        onSwitch={vi.fn()}
        onEdit={vi.fn()}
        onDelete={vi.fn()}
        onDuplicate={vi.fn()}
        onOpenWebsite={vi.fn()}
        onCreate={vi.fn()}
      />,
    );
    expect(
      await screen.findByTestId("official-only-guide"),
    ).toBeInTheDocument();
  });

  it("omits drag handles for the tour demo card and ignores dragging it", async () => {
    const official = createProvider({
      id: "claude-official",
      name: "Claude Official",
      category: "official",
    });
    const demo = createTourDemoProvider("claude", "DeepSeek (Demo)");
    useDragSortMock.mockReturnValue({
      sortedProviders: [official, demo],
      sensors: [],
      handleDragEnd: vi.fn(),
    });

    renderWithQueryClient(
      <ProviderList
        providers={{ [official.id]: official, [demo.id]: demo }}
        currentProviderId={official.id}
        appId="claude"
        onSwitch={vi.fn()}
        onEdit={vi.fn()}
        onDelete={vi.fn()}
        onDuplicate={vi.fn()}
        onOpenWebsite={vi.fn()}
      />,
    );

    expect(lastProps(official.id)?.dragHandleProps).toBeDefined();
    expect(lastProps(TOUR_DEMO_PROVIDER_ID)?.dragHandleProps).toBeUndefined();

    // Real useDragSort must never call update_provider_sort_order for demo cards
    let sortCalled = false;
    server.use(
      http.post(`${TAURI_ENDPOINT}/update_providers_sort_order`, () => {
        sortCalled = true;
        return HttpResponse.json(true);
      }),
    );
    const { useDragSort: realUseDragSort } = await vi.importActual<
      typeof import("@/hooks/useDragSort")
    >("@/hooks/useDragSort");
    const client = createTestQueryClient();
    const { result } = renderHook(
      () =>
        realUseDragSort({ [official.id]: official, [demo.id]: demo }, "claude"),
      {
        wrapper: ({ children }) => (
          <QueryClientProvider client={client}>{children}</QueryClientProvider>
        ),
      },
    );
    await result.current.handleDragEnd({
      active: { id: TOUR_DEMO_PROVIDER_ID },
      over: { id: official.id },
    } as any);
    expect(sortCalled).toBe(false);
  });

  it("hides import button on official-only guide when Codex has an auto-imported official default card", async () => {
    const codexOfficial = createProvider({
      id: "codex-official",
      name: "OpenAI Official",
      category: "official",
    });
    const importedOfficial = createProvider({
      id: "default",
      name: "default",
      category: "official",
    });
    useDragSortMock.mockReturnValue({
      sortedProviders: [codexOfficial, importedOfficial],
      sensors: [],
      handleDragEnd: vi.fn(),
    });
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_config_status`, () =>
        HttpResponse.json({
          exists: true,
          path: "/Users/alice/.codex/auth.json",
        }),
      ),
    );

    renderWithQueryClient(
      <ProviderList
        providers={{
          [codexOfficial.id]: codexOfficial,
          [importedOfficial.id]: importedOfficial,
        }}
        currentProviderId={importedOfficial.id}
        appId="codex"
        switchMode={makeSwitchMode("direct")}
        onSwitch={vi.fn()}
        onEdit={vi.fn()}
        onDelete={vi.fn()}
        onDuplicate={vi.fn()}
        onOpenWebsite={vi.fn()}
        onCreate={vi.fn()}
      />,
    );

    expect(
      await screen.findByText("provider.officialOnlyGuide.title"),
    ).toBeInTheDocument();
    expect(
      await screen.findByText("provider.officialOnlyGuide.liveConfigFound"),
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "provider.importCurrent" }),
    ).not.toBeInTheDocument();
  });

  it("shows importSkipped toast instead of noProviders when importDefault returns false", async () => {
    vi.mocked(toast.info).mockClear();
    const official = createProvider({
      id: "claude-official",
      name: "Claude Official",
      category: "official",
    });
    useDragSortMock.mockReturnValue({
      sortedProviders: [official],
      sensors: [],
      handleDragEnd: vi.fn(),
    });
    server.use(
      http.post(`${TAURI_ENDPOINT}/import_default_config`, () =>
        HttpResponse.json(false),
      ),
    );

    renderWithQueryClient(
      <ProviderList
        providers={{ [official.id]: official }}
        currentProviderId={official.id}
        appId="claude"
        switchMode={makeSwitchMode("direct")}
        onSwitch={vi.fn()}
        onEdit={vi.fn()}
        onDelete={vi.fn()}
        onDuplicate={vi.fn()}
        onOpenWebsite={vi.fn()}
        onCreate={vi.fn()}
      />,
    );

    fireEvent.click(
      await screen.findByRole("button", { name: "provider.importCurrent" }),
    );
    await waitFor(() =>
      expect(toast.info).toHaveBeenCalledWith("provider.importSkipped"),
    );
    expect(toast.info).not.toHaveBeenCalledWith("provider.noProviders");
  });
});
