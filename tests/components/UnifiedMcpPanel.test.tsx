import {
  QueryClient,
  QueryClientProvider,
  useMutation,
} from "@tanstack/react-query";
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { http, HttpResponse } from "msw";
import UnifiedMcpPanel from "@/components/mcp/UnifiedMcpPanel";
import { APP_IDS_WITH } from "@/config/appSpecs";
import { useMcpConnectivity } from "@/hooks/useMcpConnectivity";
import { settingsApi } from "@/lib/api";
import type { McpApps, McpServer, McpServerSpec } from "@/types";
import { server } from "../msw/server";
import { waitForOverlayTransition } from "../utils/overlayTransition";

const mocks = vi.hoisted(() => ({
  discovery: {
    servers: [] as { id: string; apps: string[] }[],
    failedApps: [] as string[],
  },
  discoveryError: false,
  scan: vi.fn(),
  serversMap: {} as Record<string, McpServer>,
  isLoading: false,
  isError: false,
  toggle: vi.fn(),
  pendingToggle: false,
  bulkToggle: vi.fn(),
  deleteServer: vi.fn(),
  importServers: vi.fn(),
  resync: vi.fn(),
  refetch: vi.fn(),
  toastError: vi.fn(),
  toastSuccess: vi.fn(),
  toastWarning: vi.fn(),
  visibleApps: ["claude", "codex", "gemini"] as string[],
  connectivity: {
    states: { alpha: "connected", beta: "disconnected" } as Record<
      string,
      string
    >,
    checking: false,
    canCheck: true,
    checkAll: vi.fn(),
    checkServer: vi.fn(),
  },
}));

vi.mock("@/hooks/useMcp", () => ({
  MCP_UPSERT_MUTATION_KEY: ["mcp", "upsert"],
  useAllMcpServers: () => ({
    data: mocks.serversMap,
    isLoading: mocks.isLoading,
    isError: mocks.isError,
    error: mocks.isError ? new Error("database is locked") : null,
    refetch: mocks.refetch,
  }),
  useMcpDiscovery: () => ({
    data: mocks.discovery,
    isError: mocks.discoveryError,
    isFetching: false,
    refetch: mocks.scan,
  }),
  useToggleMcpApp: () => ({
    mutateAsync: mocks.toggle,
    isPending: mocks.pendingToggle,
    variables: { serverId: "alpha", app: "claude", enabled: true },
  }),
  useBulkToggleMcpApp: () => ({
    mutateAsync: mocks.bulkToggle,
    isPending: false,
  }),
  useDeleteMcpServer: () => ({
    mutateAsync: mocks.deleteServer,
    isPending: false,
  }),
  useImportMcpFromApps: () => ({
    mutateAsync: mocks.importServers,
    isPending: false,
  }),
  useResyncMcpToApps: () => ({
    mutateAsync: mocks.resync,
    isPending: false,
  }),
}));

vi.mock("@/components/mcp/useVisibleAppIds", () => ({
  useVisibleAppIds: (ids: string[]) =>
    ids.filter((id) => mocks.visibleApps.includes(id)),
}));

vi.mock("@/hooks/useMcpConnectivity", () => ({
  useMcpConnectivity: vi.fn(() => mocks.connectivity),
}));

vi.mock("@/components/mcp/McpFormModal", () => ({
  default: ({ editingId }: { editingId?: string }) => (
    <div data-testid="mcp-drawer">{editingId ?? "add"}</div>
  ),
}));

vi.mock("sonner", () => ({
  toast: {
    error: mocks.toastError,
    success: mocks.toastSuccess,
    warning: mocks.toastWarning,
    info: vi.fn(),
  },
}));

type ServerOverrides = Partial<Omit<McpServer, "apps" | "server">> & {
  apps?: Partial<McpApps>;
  server?: Partial<McpServerSpec>;
};

function makeServer(id: string, overrides: ServerOverrides = {}): McpServer {
  const { apps, server, ...metadata } = overrides;
  return {
    id,
    name: id,
    ...metadata,
    server: { type: "stdio", command: "default-command", ...server },
    apps: {
      claude: false,
      codex: false,
      gemini: false,
      grokbuild: false,
      opencode: false,
      openclaw: false,
      hermes: false,
      ...apps,
    },
  } as McpServer;
}

const renderPanel = (
  onBlocked?: (blocked: boolean) => void,
  extra?: React.ReactNode,
) =>
  render(
    <QueryClientProvider client={new QueryClient()}>
      <UnifiedMcpPanel onInteractionBlockedChange={onBlocked} />
      {extra}
    </QueryClientProvider>,
  );

/** 模拟编辑页发起、一直没完成的保存 */
function PendingEditorSave() {
  const save = useMutation({
    mutationKey: ["mcp", "upsert"],
    mutationFn: () => new Promise<void>(() => {}),
  });
  return (
    <button type="button" onClick={() => save.mutate()}>
      start-editor-save
    </button>
  );
}

const rowNames = () =>
  within(screen.getByRole("list", { name: "mcpPage.listLabel" }))
    .getAllByRole("listitem")
    .map((item) => item.querySelector("span[title].truncate")?.textContent);

describe("UnifiedMcpPanel", () => {
  beforeEach(() => {
    sessionStorage.clear();
    mocks.discovery = { servers: [], failedApps: [] };
    mocks.discoveryError = false;
    mocks.scan.mockReset().mockResolvedValue({ data: mocks.discovery });
    mocks.serversMap = {};
    mocks.isLoading = false;
    mocks.isError = false;
    mocks.visibleApps = ["claude", "codex", "gemini"];
    mocks.connectivity.states = { alpha: "connected", beta: "disconnected" };
    mocks.connectivity.checking = false;
    mocks.connectivity.canCheck = true;
    mocks.connectivity.checkAll.mockReset();
    mocks.connectivity.checkServer.mockReset();
    mocks.pendingToggle = false;
    mocks.toggle.mockReset().mockResolvedValue(true);
    mocks.bulkToggle.mockReset().mockImplementation(async ({ serverIds }) => ({
      succeeded: serverIds,
      failed: [],
    }));
    mocks.deleteServer.mockReset().mockResolvedValue(true);
    mocks.importServers.mockReset().mockResolvedValue(0);
    mocks.resync.mockReset().mockImplementation(async (apps?: string[]) =>
      (apps ?? ["claude", "codex", "gemini"]).map((app) => ({
        app,
        ok: true,
      })),
    );
    mocks.toastWarning.mockReset();
    mocks.refetch.mockReset().mockResolvedValue({ data: mocks.serversMap });
    mocks.toastError.mockReset();
    mocks.toastSuccess.mockReset();
  });

  it("searches the allow-listed fields but never env or header values", async () => {
    mocks.serversMap = {
      alpha: makeServer("alpha", {
        server: { command: "uvx", args: ["fetch-tool"] },
      }),
      beta: makeServer("beta", {
        server: {
          type: "http",
          url: "https://beta.example.com/mcp",
          headers: { Authorization: "secret-token" },
          env: { API_KEY: "hidden-value" },
        },
      }),
    };
    renderPanel();
    expect(rowNames()).toEqual(["alpha", "beta"]);
    // 第二行显示命令 / 去掉协议的 URL，不显示请求头
    expect(screen.getByText("uvx fetch-tool")).toBeInTheDocument();
    expect(screen.getByText("beta.example.com/mcp")).toBeInTheDocument();
    expect(screen.queryByText(/secret-token/)).not.toBeInTheDocument();

    const search = screen.getByRole("textbox", {
      name: "mcp.unifiedPanel.searchAriaLabel",
    });
    await userEvent.type(search, "fetch-tool");
    expect(rowNames()).toEqual(["alpha"]);
    await userEvent.clear(search);
    await userEvent.type(search, "secret-token");
    expect(screen.getByText("mcpPage.noMatch")).toBeInTheDocument();
    await userEvent.clear(search);
    await userEvent.type(search, "hidden-value");
    expect(screen.getByText("mcpPage.noMatch")).toBeInTheDocument();
  });

  it("lists unreadable servers apart from the table", async () => {
    server.use(
      http.post("http://tauri.local/get_unreadable_mcp_servers", () =>
        HttpResponse.json([
          {
            id: "broken",
            name: "Broken",
            error: "MCP 服务器 broken 的 server_config 无法解析",
          },
        ]),
      ),
    );
    renderPanel();
    expect(
      await screen.findByText("「Broken」的数据无法读取"),
    ).toBeInTheDocument();
    expect(screen.getByText("mcpPage.emptyTitle")).toBeInTheDocument();
  });

  it("shows the empty state, not a search miss, when there are no servers", () => {
    renderPanel();
    expect(screen.getByText("mcpPage.emptyTitle")).toBeInTheDocument();
    expect(screen.queryByText("mcpPage.noMatch")).not.toBeInTheDocument();
  });

  it("shows compact connectivity lights separately from app enablement", () => {
    mocks.serversMap = {
      alpha: makeServer("alpha", { apps: { claude: true } }),
      beta: makeServer("beta", { apps: { codex: true } }),
      pending: makeServer("pending", { apps: { claude: true } }),
      oauth: makeServer("oauth", { apps: { claude: true } }),
      disabled: makeServer("disabled"),
    };
    mocks.connectivity.states.oauth = "authRequired";
    renderPanel();
    expect(
      screen.getByRole("img", { name: "mcpPage.connection.connected" }),
    ).toHaveClass("bg-success", "rounded-full");
    expect(
      screen.getByRole("img", { name: "mcpPage.connection.disconnected" }),
    ).toHaveClass("bg-danger", "rounded-full");
    expect(
      screen.getByRole("img", { name: "mcpPage.connection.authRequired" }),
    ).toHaveClass("bg-warning", "rounded-full");
    expect(
      screen.getByRole("img", { name: "mcpPage.connection.unchecked" }),
    ).toHaveClass("bg-fg-3");
    expect(
      screen.queryByRole("img", { name: "mcpPage.connection.checking" }),
    ).not.toBeInTheDocument();
    expect(
      screen.getByRole("img", { name: "mcpPage.connection.disabled" }),
    ).toHaveClass("bg-fg-3");
  });

  it("checks connectivity only when asked, for the page or a single row", async () => {
    mocks.serversMap = {
      alpha: makeServer("alpha", { apps: { claude: true } }),
      disabled: makeServer("disabled"),
    };
    renderPanel();
    expect(mocks.connectivity.checkAll).not.toHaveBeenCalled();
    expect(mocks.connectivity.checkServer).not.toHaveBeenCalled();

    await userEvent.click(
      screen.getByRole("button", { name: "mcpPage.checkConnectivity" }),
    );
    expect(mocks.connectivity.checkAll).toHaveBeenCalledTimes(1);

    const [alphaMore, disabledMore] = screen.getAllByRole("button", {
      name: "mcpPage.rowMoreAria",
    });
    await userEvent.click(alphaMore);
    await userEvent.click(
      await screen.findByRole("menuitem", { name: "mcpPage.testConnection" }),
    );
    expect(mocks.connectivity.checkServer).toHaveBeenCalledWith("alpha");

    await userEvent.click(disabledMore);
    await screen.findByRole("menuitem", { name: "mcpPage.copyJson" });
    expect(
      screen.queryByRole("menuitem", { name: "mcpPage.testConnection" }),
    ).not.toBeInTheDocument();
  });

  it("only allows automatic checks after opting in for this session", async () => {
    mocks.serversMap = {
      alpha: makeServer("alpha", { apps: { claude: true } }),
    };
    const openSetting = async () => {
      await userEvent.click(
        screen.getByRole("button", { name: "mcpPage.moreActions" }),
      );
      return screen.findByRole("menuitemcheckbox", {
        name: /mcpPage.autoCheck/,
      });
    };
    const expectAutoCheck = (autoCheck: boolean) =>
      expect(useMcpConnectivity).toHaveBeenLastCalledWith(mocks.serversMap, {
        autoCheck,
      });

    const initial = renderPanel();
    expectAutoCheck(false);
    const checkbox = await openSetting();
    expect(checkbox).not.toBeChecked();
    expect(checkbox).toHaveTextContent("mcpPage.autoCheckHint");
    await userEvent.click(checkbox);
    expectAutoCheck(true);
    initial.unmount();

    const reloaded = renderPanel();
    expectAutoCheck(true);
    const optedIn = await openSetting();
    expect(optedIn).toBeChecked();
    await userEvent.click(optedIn);
    expectAutoCheck(false);
    reloaded.unmount();
    renderPanel();
    expectAutoCheck(false);
  });

  it("disables the page check while a check runs or nothing is enabled", () => {
    mocks.serversMap = {
      alpha: makeServer("alpha", { apps: { claude: true } }),
    };
    mocks.connectivity.checking = true;
    const { unmount } = renderPanel();
    expect(
      screen.getByRole("button", { name: "mcpPage.checkConnectivity" }),
    ).toBeDisabled();
    unmount();
    mocks.connectivity.checking = false;
    mocks.connectivity.canCheck = false;
    renderPanel();
    expect(
      screen.getByRole("button", { name: "mcpPage.checkConnectivity" }),
    ).toBeDisabled();
  });

  it("shows the load error instead of the empty state", () => {
    mocks.isError = true;
    renderPanel();
    expect(screen.getByText("mcpPage.loadFailed")).toBeInTheDocument();
    expect(screen.getByText("database is locked")).toBeInTheDocument();
    expect(screen.queryByText("mcpPage.emptyTitle")).not.toBeInTheDocument();
  });

  it("only renders columns for apps shown on the Apps page", () => {
    mocks.serversMap = { alpha: makeServer("alpha") };
    renderPanel();
    const header = screen.getByTestId("mcp-matrix");
    expect(
      within(header).getAllByRole("button", { name: /appMatrix.columnAria/ }),
    ).toHaveLength(3);
  });

  it("keeps name and action columns outside the horizontal scroll viewport", () => {
    mocks.serversMap = { alpha: makeServer("alpha") };
    mocks.visibleApps = [...APP_IDS_WITH.mcp];
    renderPanel();

    const matrix = screen.getByTestId("mcp-matrix");
    expect(matrix).toHaveClass("overflow-hidden");

    const verticalScroll = matrix.firstElementChild as HTMLElement;
    expect(verticalScroll).toHaveClass("overflow-y-auto", "overflow-x-hidden");

    const appsViewport = screen.getByTestId("mcp-apps-viewport");
    expect(appsViewport).toHaveClass("overflow-x-clip");
    expect(appsViewport.style.flex).toBe(
      `0 1 ${APP_IDS_WITH.mcp.length * 36}px`,
    );

    const headerRow = appsViewport.parentElement as HTMLElement;
    const headerName = headerRow.firstElementChild as HTMLElement;
    expect(headerName.style.flex).toBe("1 0 256px");

    const row = within(
      screen.getByRole("list", { name: "mcpPage.listLabel" }),
    ).getByRole("listitem");
    const rowName = row.firstElementChild as HTMLElement;
    const rowAppsViewport = within(row).getByTestId("mcp-row-apps-viewport");
    const rowActions = row.lastElementChild as HTMLElement;
    expect(rowName.style.flex).toBe("1 0 256px");
    expect(rowAppsViewport).toHaveClass(
      "no-scrollbar",
      "overflow-x-auto",
      "overflow-y-hidden",
    );
    expect(rowActions).toHaveClass("w-20", "shrink-0");
    expect(
      within(rowActions).getByRole("button", { name: "mcpPage.editAria" }),
    ).toBeInTheDocument();
    expect(
      within(rowActions).getByRole("button", { name: "mcpPage.rowMoreAria" }),
    ).toBeInTheDocument();
  });

  function mockOverflow() {
    const viewportWidth = 300;
    class MockResizeObserver {
      private callback: ResizeObserverCallback;
      constructor(callback: ResizeObserverCallback) {
        this.callback = callback;
      }
      observe(target: Element) {
        Object.defineProperty(target, "clientWidth", {
          configurable: true,
          get: () => viewportWidth,
        });
        this.callback([], this as unknown as ResizeObserver);
      }
      unobserve() {}
      disconnect() {}
    }

    vi.stubGlobal("ResizeObserver", MockResizeObserver);
  }

  it("ignores echoed scroll events and focus from a portalled column menu", async () => {
    mockOverflow();
    try {
      mocks.serversMap = {
        alpha: makeServer("alpha"),
        beta: makeServer("beta"),
      };
      mocks.visibleApps = [...APP_IDS_WITH.mcp];
      renderPanel();
      const viewport = screen.getByTestId("mcp-apps-viewport");
      const scrollbar = screen.getByTestId("mcp-apps-scrollbar");
      const [first, second] = screen.getAllByTestId("mcp-row-apps-viewport");
      Object.defineProperties(scrollbar, {
        clientWidth: { value: 300 },
        scrollWidth: { value: 612 },
      });
      scrollbar.scrollLeft = 200;
      fireEvent.scroll(scrollbar);
      expect(first.scrollLeft).toBe(200);
      expect(second.scrollLeft).toBe(200);
      const read = vi.fn(() => 200);
      Object.defineProperty(second, "scrollLeft", {
        configurable: true,
        get: read,
      });
      fireEvent.scroll(first);
      expect(read).not.toHaveBeenCalled();
      Reflect.deleteProperty(second, "scrollLeft");

      vi.spyOn(viewport, "getBoundingClientRect").mockReturnValue(
        new DOMRect(280, 0, 300, 44),
      );
      const columns = within(viewport).getAllByRole("button", {
        name: /appMatrix.columnAria/,
      });
      await userEvent.click(columns[6]);
      const action = screen.getByRole("button", {
        name: "appMatrix.pop.enableRest",
      });
      vi.spyOn(action, "getBoundingClientRect").mockReturnValue(
        new DOMRect(20, 48, 120, 32),
      );
      fireEvent.focusIn(action);
      expect(scrollbar.scrollLeft).toBe(200);
      expect(first.scrollLeft).toBe(200);

      vi.spyOn(columns[0], "getBoundingClientRect").mockReturnValue(
        new DOMRect(80, 0, 34, 40),
      );
      fireEvent.focusIn(columns[0]);
      expect(scrollbar.scrollLeft).toBe(0);
      expect(second.scrollLeft).toBe(0);
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("shows a scoped horizontal scrollbar, syncs row native scroll, and supports middle-button header drag", () => {
    mockOverflow();
    try {
      mocks.serversMap = { alpha: makeServer("alpha") };
      mocks.visibleApps = [...APP_IDS_WITH.mcp];
      const { unmount } = renderPanel();

      const matrix = screen.getByTestId("mcp-matrix");
      const headerViewport = screen.getByTestId("mcp-apps-viewport");
      const rowViewport = screen.getByTestId("mcp-row-apps-viewport");
      const scrollbar = screen.getByTestId("mcp-apps-scrollbar");
      const barRow = scrollbar.parentElement as HTMLElement;
      expect((barRow.firstElementChild as HTMLElement).style.flex).toBe(
        "1 0 256px",
      );
      expect(barRow.lastElementChild).toHaveClass("w-20", "shrink-0");
      expect((scrollbar.firstElementChild as HTMLElement).style.width).toBe(
        `${APP_IDS_WITH.mcp.length * 36}px`,
      );

      scrollbar.scrollLeft = 120;
      fireEvent.scroll(scrollbar);
      expect(matrix.style.getPropertyValue("--matrix-apps-scroll-x")).toBe(
        "120px",
      );
      expect(rowViewport.scrollLeft).toBe(120);

      rowViewport.scrollLeft = 180;
      fireEvent.scroll(rowViewport);
      expect(matrix.style.getPropertyValue("--matrix-apps-scroll-x")).toBe(
        "180px",
      );
      expect(scrollbar.scrollLeft).toBe(180);

      fireEvent.mouseDown(headerViewport, { button: 1, clientX: 200 });
      fireEvent.mouseMove(window, { clientX: 250 });
      fireEvent.mouseUp(window, { button: 1 });
      expect(matrix.style.getPropertyValue("--matrix-apps-scroll-x")).toBe(
        "230px",
      );
      expect(scrollbar.scrollLeft).toBe(230);
      expect(rowViewport.scrollLeft).toBe(230);

      unmount();

      mocks.visibleApps = ["claude", "codex", "gemini"];
      renderPanel();
      expect(
        screen.queryByTestId("mcp-apps-scrollbar"),
      ).not.toBeInTheDocument();
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("highlights a column for its cells but shows the app name only when hovering the header", async () => {
    const user = userEvent.setup();
    mocks.serversMap = { alpha: makeServer("alpha") };
    renderPanel();
    const columns = screen.getAllByRole("button", {
      name: /appMatrix.columnAria/,
    });
    const cell = screen.getAllByRole("button", { name: /appMatrix.cell/ })[1];
    act(() => cell.focus());
    expect(columns[1]).toHaveAttribute("data-highlighted");
    expect(screen.queryByTestId("matrix-column-name")).not.toBeInTheDocument();
    act(() => cell.blur());
    expect(columns[1]).not.toHaveAttribute("data-highlighted");

    await user.hover(cell);
    expect(columns[1]).toHaveAttribute("data-highlighted");
    expect(screen.queryByTestId("matrix-column-name")).not.toBeInTheDocument();
    expect(await screen.findByRole("tooltip")).toHaveTextContent(
      "appMatrix.cell.off",
    );
    await user.click(cell);
    expect(screen.queryByTestId("matrix-column-name")).not.toBeInTheDocument();

    await user.hover(columns[1]);
    const name = screen.getByTestId("matrix-column-name");
    expect(name).toHaveTextContent("Codex");
    expect(screen.getByTestId("mcp-apps-viewport")).not.toContainElement(name);
    await user.unhover(columns[1]);
    expect(screen.queryByTestId("matrix-column-name")).not.toBeInTheDocument();

    await user.hover(columns[1]);
    await user.hover(cell);
    expect(columns[1]).toHaveAttribute("data-highlighted");
    expect(screen.queryByTestId("matrix-column-name")).not.toBeInTheDocument();
  });

  it("bulk-enables only the rows left by the search and offers undo", async () => {
    mocks.serversMap = {
      "alpha-one": makeServer("alpha-one"),
      "alpha-two": makeServer("alpha-two", { apps: { codex: true } }),
      beta: makeServer("beta"),
    };
    renderPanel();
    await userEvent.type(
      screen.getByRole("textbox", { name: "mcp.unifiedPanel.searchAriaLabel" }),
      "alpha",
    );
    const codexColumn = screen.getAllByRole("button", {
      name: /appMatrix.columnAria/,
    })[1];
    await userEvent.click(codexColumn);
    expect(screen.getByText("appMatrix.pop.scopeSearch")).toBeInTheDocument();
    await userEvent.click(
      screen.getByRole("button", { name: "appMatrix.pop.enableRest" }),
    );

    await waitFor(() => expect(mocks.bulkToggle).toHaveBeenCalledTimes(1));
    expect(mocks.bulkToggle).toHaveBeenCalledWith({
      serverIds: ["alpha-one"],
      app: "codex",
      enabled: true,
    });
    await waitFor(() => expect(mocks.toastSuccess).toHaveBeenCalled());
    const [, options] = mocks.toastSuccess.mock.calls[0];
    expect(options.action.label).toBe("appMatrix.undo");

    options.action.onClick();
    await waitFor(() => expect(mocks.bulkToggle).toHaveBeenCalledTimes(2));
    expect(mocks.bulkToggle).toHaveBeenLastCalledWith({
      serverIds: ["alpha-one"],
      app: "codex",
      enabled: false,
    });
  });

  it.each<["error" | "warning", string[]]>([
    ["error", ["alpha", "beta"]],
    ["warning", ["beta"]],
  ])("shows a %s toast when bulk writes fail", async (level, failedIds) => {
    mocks.serversMap = {
      alpha: makeServer("alpha"),
      beta: makeServer("beta"),
    };
    mocks.bulkToggle.mockImplementationOnce(async ({ serverIds }) => ({
      succeeded: serverIds.filter((id: string) => !failedIds.includes(id)),
      failed: failedIds.map((item) => ({ item, error: "write failed" })),
    }));
    renderPanel();
    await userEvent.click(
      screen.getAllByRole("button", { name: /appMatrix.columnAria/ })[1],
    );
    await userEvent.click(
      screen.getByRole("button", { name: "appMatrix.pop.enableRest" }),
    );

    const expected = level === "error" ? mocks.toastError : mocks.toastWarning;
    await waitFor(() =>
      expect(expected).toHaveBeenCalledWith(
        expect.stringContaining("appMatrix.toast.partialFail"),
        expect.objectContaining({ closeButton: true }),
      ),
    );
    // 全部失败没有可撤销的，部分失败只撤销写成功的那些
    expect(Boolean(expected.mock.calls[0][1].action)).toBe(level === "warning");
    expect(mocks.toastSuccess).not.toHaveBeenCalled();
    expect(
      screen.getAllByRole("button", { name: "appMatrix.cell.fail" }),
    ).toHaveLength(failedIds.length);
  });

  it.each(["success", "partial", "total", "rejected"] as const)(
    "reports the real result of a bulk undo (%s)",
    async (outcome) => {
      mocks.serversMap = {
        alpha: makeServer("alpha"),
        beta: makeServer("beta"),
      };
      renderPanel();
      await userEvent.click(
        screen.getAllByRole("button", { name: /appMatrix.columnAria/ })[1],
      );
      await userEvent.click(
        screen.getByRole("button", { name: "appMatrix.pop.enableRest" }),
      );
      await waitFor(() => expect(mocks.toastSuccess).toHaveBeenCalledTimes(1));
      const [, options] = mocks.toastSuccess.mock.calls[0];
      mocks.toastSuccess.mockClear();

      const failedIds =
        outcome === "success"
          ? []
          : outcome === "partial"
            ? ["beta"]
            : ["alpha", "beta"];
      if (outcome === "rejected") {
        mocks.bulkToggle.mockRejectedValueOnce(new Error("undo failed"));
      } else {
        mocks.bulkToggle.mockImplementationOnce(async ({ serverIds }) => ({
          succeeded: serverIds.filter((id: string) => !failedIds.includes(id)),
          failed: failedIds.map((item) => ({ item, error: "undo failed" })),
        }));
      }
      act(() => options.action.onClick());

      const expected =
        outcome === "success"
          ? mocks.toastSuccess
          : outcome === "partial"
            ? mocks.toastWarning
            : mocks.toastError;
      await waitFor(() =>
        expect(expected).toHaveBeenCalledWith(
          outcome === "success"
            ? "appMatrix.toast.undone"
            : "common.bulkToggleFailed",
          { closeButton: true },
        ),
      );
      for (const other of [
        mocks.toastSuccess,
        mocks.toastWarning,
        mocks.toastError,
      ]) {
        if (other !== expected) expect(other).not.toHaveBeenCalled();
      }
      expect(mocks.bulkToggle).toHaveBeenLastCalledWith({
        serverIds: ["alpha", "beta"],
        app: "codex",
        enabled: false,
      });
    },
  );

  it("shows a pending enablement only in the matrix, not in connectivity", () => {
    mocks.serversMap = { alpha: makeServer("alpha") };
    mocks.pendingToggle = true;
    renderPanel();

    expect(
      screen.getByRole("button", { name: "appMatrix.cell.on" }),
    ).toBeInTheDocument();
    expect(useMcpConnectivity).toHaveBeenLastCalledWith(
      { alpha: makeServer("alpha") },
      { autoCheck: false },
    );
  });

  it("marks a failed write with a warning and retries the wanted state", async () => {
    mocks.serversMap = { serena: makeServer("serena") };
    mocks.toggle.mockRejectedValueOnce(new Error("config.toml line 12"));
    renderPanel();

    await userEvent.click(
      screen.getAllByRole("button", { name: "appMatrix.cell.off" })[1],
    );
    await waitFor(() =>
      expect(screen.getByText("mcpPage.failNoticeTitle")).toBeInTheDocument(),
    );
    expect(mocks.toggle).toHaveBeenCalledWith({
      serverId: "serena",
      app: "codex",
      enabled: true,
    });
    const failCell = screen.getByRole("button", {
      name: "appMatrix.cell.fail",
    });

    await userEvent.click(failCell);
    await waitFor(() => expect(mocks.toggle).toHaveBeenCalledTimes(2));
    expect(mocks.toggle).toHaveBeenLastCalledWith({
      serverId: "serena",
      app: "codex",
      enabled: true,
    });
    await waitFor(() =>
      expect(
        screen.queryByText("mcpPage.failNoticeTitle"),
      ).not.toBeInTheDocument(),
    );
  });

  it("retries a failed app from the notice by resyncing that app", async () => {
    mocks.serversMap = { serena: makeServer("serena") };
    mocks.toggle.mockRejectedValueOnce(new Error("config.toml line 12"));
    renderPanel();

    await userEvent.click(
      screen.getAllByRole("button", { name: "appMatrix.cell.off" })[1],
    );
    await waitFor(() =>
      expect(screen.getByText("mcpPage.failNoticeTitle")).toBeInTheDocument(),
    );

    await userEvent.click(screen.getByRole("button", { name: "common.retry" }));

    await waitFor(() => expect(mocks.resync).toHaveBeenCalledWith(["codex"]));
    expect(mocks.toggle).toHaveBeenCalledTimes(1);
    await waitFor(() =>
      expect(
        screen.queryByText("mcpPage.failNoticeTitle"),
      ).not.toBeInTheDocument(),
    );
    expect(mocks.toastSuccess).toHaveBeenCalledWith(
      "mcpPage.toast.written",
      expect.anything(),
    );
  });

  it("rewrites Oh My Pi cell by cell on retry, because the toggle never reached the DB", async () => {
    // omp commits only after the config write succeeds (`sync_and_commit`), so a
    // failed write leaves the row's flag unset: the retry must re-write that
    // value instead of resyncing from the (unchanged) database state.
    mocks.visibleApps = ["omp"];
    mocks.serversMap = { serena: makeServer("serena") };
    mocks.toggle.mockRejectedValueOnce(new Error("models.yml line 3"));
    renderPanel();

    await userEvent.click(
      screen.getByRole("button", { name: "appMatrix.cell.off" }),
    );
    await waitFor(() =>
      expect(screen.getByText("mcpPage.failNoticeTitle")).toBeInTheDocument(),
    );

    await userEvent.click(screen.getByRole("button", { name: "common.retry" }));

    await waitFor(() =>
      expect(mocks.bulkToggle).toHaveBeenCalledWith({
        serverIds: ["serena"],
        app: "omp",
        enabled: true,
      }),
    );
    expect(mocks.toggle).toHaveBeenCalledTimes(1);
    expect(mocks.resync).not.toHaveBeenCalled();
  });

  it("explains Oh My Pi's discovery in its column popover only", async () => {
    const openExternal = vi
      .spyOn(settingsApi, "openExternal")
      .mockResolvedValue(undefined);
    mocks.visibleApps = ["codex", "omp"];
    mocks.serversMap = { serena: makeServer("serena") };
    renderPanel();
    const [codexColumn, ompColumn] = screen.getAllByRole("button", {
      name: /appMatrix.columnAria/,
    });

    await userEvent.click(codexColumn);
    expect(
      screen.queryByRole("button", { name: "appMatrix.ompDiscovery.docsLink" }),
    ).not.toBeInTheDocument();
    await userEvent.keyboard("{Escape}");

    await userEvent.click(ompColumn);
    expect(
      screen.getByRole("button", { name: "appMatrix.ompDiscovery.title" }),
    ).toBeInTheDocument();
    await userEvent.click(
      screen.getByRole("button", { name: "appMatrix.ompDiscovery.docsLink" }),
    );
    expect(openExternal).toHaveBeenCalledWith(
      expect.stringContaining("oh-my-pi/blob/main/docs/context-files.md"),
    );
    openExternal.mockRestore();
  });

  it("keeps the notice when the resync retry fails again", async () => {
    mocks.serversMap = { serena: makeServer("serena") };
    mocks.toggle.mockRejectedValueOnce(new Error("config.toml line 12"));
    mocks.resync.mockResolvedValueOnce([
      { app: "codex", ok: false, error: "still broken" },
    ]);
    renderPanel();

    await userEvent.click(
      screen.getAllByRole("button", { name: "appMatrix.cell.off" })[1],
    );
    await userEvent.click(
      await screen.findByRole("button", { name: "common.retry" }),
    );

    await waitFor(() => expect(mocks.resync).toHaveBeenCalledTimes(1));
    expect(screen.getByText("mcpPage.failNoticeTitle")).toBeInTheDocument();
    expect(mocks.toastSuccess).not.toHaveBeenCalled();
  });

  it("resyncs every app from the more menu and reports the ones that failed", async () => {
    mocks.serversMap = {
      serena: makeServer("serena", { apps: { codex: true } }),
    };
    mocks.resync.mockResolvedValueOnce([
      { app: "claude", ok: true },
      { app: "codex", ok: false, error: "config.toml line 12" },
    ]);
    renderPanel();

    await userEvent.click(
      screen.getByRole("button", { name: "mcpPage.moreActions" }),
    );
    await userEvent.click(
      await screen.findByRole("menuitem", { name: "mcpPage.resync" }),
    );

    await waitFor(() => expect(mocks.resync).toHaveBeenCalledWith(undefined));
    await waitFor(() =>
      expect(screen.getByText("mcpPage.failNoticeTitle")).toBeInTheDocument(),
    );
    expect(mocks.toastWarning).toHaveBeenCalledWith(
      "mcpPage.toast.resyncPartial",
      expect.anything(),
    );

    // 再来一次全部成功：通知条消失
    await waitForOverlayTransition();
    await userEvent.click(
      screen.getByRole("button", { name: "mcpPage.moreActions" }),
    );
    await userEvent.click(
      await screen.findByRole("menuitem", { name: "mcpPage.resync" }),
    );
    await waitFor(() =>
      expect(
        screen.queryByText("mcpPage.failNoticeTitle"),
      ).not.toBeInTheDocument(),
    );
    expect(mocks.toastSuccess).toHaveBeenCalledWith(
      "mcpPage.toast.resynced",
      expect.anything(),
    );
  });

  it("opens the edit drawer from the pencil button", async () => {
    mocks.serversMap = {
      serena: makeServer("serena", { apps: { claude: true, hermes: true } }),
    };
    renderPanel();
    await userEvent.click(
      screen.getByRole("button", { name: "mcpPage.editAria" }),
    );
    expect(screen.getByTestId("mcp-drawer")).toHaveTextContent("serena");
  });

  it("deletes after confirming in the dialog", async () => {
    mocks.serversMap = {
      serena: makeServer("serena", { apps: { claude: true } }),
    };
    renderPanel();
    await userEvent.click(
      screen.getByRole("button", { name: "mcpPage.rowMoreAria" }),
    );
    await userEvent.click(
      await screen.findByRole("menuitem", { name: "mcpPage.deleteEllipsis" }),
    );
    expect(screen.getByText("mcpPage.deleteBodyApps")).toBeInTheDocument();
    await userEvent.click(
      screen.getByRole("button", { name: "common.delete" }),
    );
    await waitFor(() =>
      expect(mocks.deleteServer).toHaveBeenCalledWith("serena"),
    );
  });

  it("reports which servers an import added", async () => {
    mocks.serversMap = {};
    mocks.refetch.mockResolvedValue({
      data: {
        context7: makeServer("context7"),
        fetch: makeServer("fetch"),
      },
    });
    renderPanel();
    await userEvent.click(
      screen.getAllByRole("button", { name: "mcpPage.importFromApps" })[0],
    );
    await waitFor(() =>
      expect(screen.getByText("mcpPage.import.title")).toBeInTheDocument(),
    );
    expect(mocks.importServers).toHaveBeenCalled();
    expect(screen.getByText("mcpPage.import.added")).toBeInTheDocument();
  });

  it("locks navigation while the editor page is saving", async () => {
    const onBlocked = vi.fn();
    renderPanel(onBlocked, <PendingEditorSave />);
    expect(onBlocked).toHaveBeenLastCalledWith(false);
    await userEvent.click(
      screen.getByRole("button", { name: "start-editor-save" }),
    );
    await waitFor(() => expect(onBlocked).toHaveBeenLastCalledWith(true));
  });

  it("does not lock navigation just because the editor page is open", async () => {
    const onBlocked = vi.fn();
    mocks.serversMap = { alpha: makeServer("alpha") };
    renderPanel(onBlocked);
    expect(onBlocked).toHaveBeenLastCalledWith(false);
    await userEvent.click(screen.getByRole("button", { name: "mcpPage.add" }));
    expect(onBlocked).toHaveBeenLastCalledWith(false);
  });
});

describe("MCP local discovery", () => {
  const unmanaged = [
    { id: "alpha-local", apps: ["claude", "codex"] },
    { id: "beta-local", apps: ["gemini"] },
  ];

  beforeEach(() => {
    mocks.serversMap = { managed: makeServer("managed") };
    mocks.isLoading = false;
    mocks.isError = false;
    mocks.discoveryError = false;
    mocks.discovery = { servers: unmanaged, failedApps: [] };
    mocks.scan.mockReset().mockResolvedValue({ data: mocks.discovery });
    mocks.importServers.mockReset().mockResolvedValue(1);
    mocks.refetch.mockReset().mockResolvedValue({ data: mocks.serversMap });
  });

  it("discovers local MCPs and imports only the ones ticked in the dialog", async () => {
    renderPanel();
    expect(screen.getByText("mcpPage.discovery.available")).toBeInTheDocument();
    expect(rowNames()).toEqual(["managed"]);
    expect(
      screen.queryByRole("button", { name: /expand|group/i }),
    ).not.toBeInTheDocument();
    expect(mocks.importServers).not.toHaveBeenCalled();

    await userEvent.click(
      screen.getByRole("button", { name: "mcpPage.discovery.review" }),
    );
    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getByText("alpha-local")).toBeInTheDocument();
    expect(within(dialog).getByText("beta-local")).toBeInTheDocument();
    expect(mocks.importServers).not.toHaveBeenCalled();

    await userEvent.click(within(dialog).getByLabelText(/beta-local/));
    await userEvent.click(
      within(dialog).getByRole("button", { name: "mcpPage.discovery.submit" }),
    );
    await waitFor(() =>
      expect(mocks.importServers).toHaveBeenCalledWith(["alpha-local"]),
    );
    await waitFor(() => expect(mocks.refetch).toHaveBeenCalled());
  });

  it("hides the notice after Ignore until the unmanaged list changes", async () => {
    const view = renderPanel();
    await userEvent.click(
      screen.getByRole("button", { name: "mcpPage.discovery.ignore" }),
    );
    expect(
      screen.queryByText("mcpPage.discovery.available"),
    ).not.toBeInTheDocument();

    mocks.discovery = {
      servers: [...unmanaged, { id: "gamma-local", apps: ["claude"] }],
      failedApps: [],
    };
    view.rerender(
      <QueryClientProvider client={new QueryClient()}>
        <UnifiedMcpPanel />
      </QueryClientProvider>,
    );
    expect(screen.getByText("mcpPage.discovery.available")).toBeInTheDocument();
  });

  it("shows partial source failures while keeping local discovery available", () => {
    mocks.discovery = { servers: unmanaged, failedApps: ["codex"] };
    renderPanel();
    expect(screen.getByText("mcpPage.discovery.available")).toBeInTheDocument();
    expect(screen.getByText("mcpPage.discovery.partial")).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "mcpPage.discovery.retry" }),
    ).toBeEnabled();
  });

  it("allows retrying a discovery failure without importing", async () => {
    mocks.discovery = { servers: [], failedApps: [] };
    mocks.discoveryError = true;
    renderPanel();
    expect(screen.getByText("mcpPage.discovery.failed")).toBeInTheDocument();
    await userEvent.click(
      screen.getByRole("button", { name: "mcpPage.discovery.retry" }),
    );
    expect(mocks.scan).toHaveBeenCalledTimes(1);
    expect(mocks.importServers).not.toHaveBeenCalled();
  });

  it("does not add discovery notices when everything is already managed", () => {
    mocks.discovery = { servers: [], failedApps: [] };
    renderPanel();
    expect(
      screen.queryByText("mcpPage.discovery.available"),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByText("mcpPage.discovery.partial"),
    ).not.toBeInTheDocument();
    expect(rowNames()).toEqual(["managed"]);
  });
});
