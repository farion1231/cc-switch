import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ReactNode } from "react";
import { AppTargetsEditor } from "@/components/settings/AppTargetsEditor";
import type { AppTargetsView, WslInventory } from "@/lib/api/appTargets";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, options?: Record<string, unknown>) =>
      options?.target ? `${key}:${options.target}` : key,
  }),
}));

const inspectMock = vi.fn();
const saveMock = vi.fn();
vi.mock("@/lib/api/appTargets", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/api/appTargets")>();
  return {
    ...actual,
    appTargetsApi: {
      inspect: (...args: unknown[]) => inspectMock(...args),
      save: (...args: unknown[]) => saveMock(...args),
      overview: vi.fn(),
      sync: vi.fn(),
    },
  };
});

const toastMock = vi.hoisted(() => ({
  success: vi.fn(),
  error: vi.fn(),
  warning: vi.fn(),
  info: vi.fn(),
}));
vi.mock("@/lib/toast", () => ({ toast: toastMock }));

const inventory: WslInventory = {
  hostWindows: true,
  wslAvailable: true,
  distros: [
    {
      distro: "Ubuntu",
      available: true,
      running: true,
      home: "/home/me",
      cached: false,
    },
  ],
};

const legacyView: AppTargetsView = {
  app: "claude",
  source: "legacy",
  config: {
    primary: "windows",
    windows: { enabled: true, dir: null },
    wsl: [],
  },
  resolvedDirs: {
    windows: "C:\\Users\\me\\.claude",
    "wsl:Ubuntu": "\\\\wsl.localhost\\Ubuntu\\home\\me\\.claude",
  },
  records: {},
};

function renderEditor(view: AppTargetsView = legacyView) {
  const client = new QueryClient();
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={client}>{children}</QueryClientProvider>
  );
  return render(
    <AppTargetsEditor
      app="claude"
      appName="Claude Code"
      view={view}
      inventory={inventory}
      detecting={false}
      onDetect={vi.fn()}
      renderBlock={(actions, body) => (
        <div>
          {actions}
          {body}
        </div>
      )}
    />,
    { wrapper },
  );
}

describe("AppTargetsEditor", () => {
  beforeEach(() => {
    inspectMock.mockReset();
    saveMock.mockReset();
    Object.values(toastMock).forEach((fn) => fn.mockReset());
  });

  it("lists detected distros unchecked and keeps the last target", () => {
    renderEditor();
    const boxes = screen.getAllByRole("checkbox");
    expect(boxes).toHaveLength(2);
    expect(boxes[0]).toBeChecked();
    expect(boxes[1]).not.toBeChecked();

    // 取消最后一个：保持选择并提示
    fireEvent.click(boxes[0]);
    expect(boxes[0]).toBeChecked();
    expect(boxes[0]).toBeDisabled();
    // 未改动时不显示已保存 / 撤销 / 保存栏
    expect(screen.queryByText("appTargets.saved")).toBeNull();
    expect(screen.queryByText("appTargets.unsaved")).toBeNull();
    expect(screen.queryByText("appTargets.undo")).toBeNull();
    expect(screen.queryByText("common.save")).toBeNull();

    // 勾选 WSL 目标后显示未保存提示及可用的撤销 / 保存按钮
    fireEvent.click(boxes[1]);
    expect(boxes[1]).toBeChecked();
    expect(screen.getByText("appTargets.unsaved")).toBeInTheDocument();
    expect(screen.getByText("appTargets.undo").closest("button")).toBeEnabled();
    expect(screen.getByText("common.save").closest("button")).toBeEnabled();

    // 撤销后恢复原状并重新隐藏操作栏
    fireEvent.click(screen.getByText("appTargets.undo"));
    expect(boxes[1]).not.toBeChecked();
    expect(screen.queryByText("appTargets.saved")).toBeNull();
    expect(screen.queryByText("appTargets.unsaved")).toBeNull();
    expect(screen.queryByText("appTargets.undo")).toBeNull();
    expect(screen.queryByText("common.save")).toBeNull();
  });

  it("keeps Windows as the source when a WSL target is enabled", async () => {
    inspectMock.mockResolvedValue({
      errors: [],
      resolvedDirs: {},
      conflicts: [],
      primaryTarget: "windows",
    });
    saveMock.mockResolvedValue({
      saved: true,
      needsResolution: false,
      errors: [],
      resolvedDirs: {},
      conflicts: [],
      primaryTarget: "windows",
      imported: [],
      targets: [],
    });
    renderEditor();
    const boxes = screen.getAllByRole("checkbox");
    fireEvent.click(boxes[1]);
    expect(screen.queryAllByRole("radio")).toHaveLength(0);
    // 取消 Windows：主环境自动落到 Ubuntu，不再提示用户选择
    fireEvent.click(boxes[0]);
    await act(async () => {
      fireEvent.click(screen.getByText("common.save"));
    });
    await waitFor(() => expect(saveMock).toHaveBeenCalled());
    expect(saveMock.mock.calls[0][1].primary).toBe("windows");
  });

  it("offers import or overwrite (no defer) for the new primary", async () => {
    inspectMock.mockResolvedValue({
      errors: [],
      resolvedDirs: {},
      primaryTarget: "wsl:Ubuntu",
      conflicts: [
        { target: "wsl:Ubuntu", dir: "x", existingHost: "other.example" },
      ],
    });
    renderEditor();
    const boxes = screen.getAllByRole("checkbox");
    fireEvent.click(boxes[1]);
    fireEvent.click(boxes[0]);
    await act(async () => {
      fireEvent.click(screen.getByText("common.save"));
    });
    await screen.findByText(/appTargets.conflict.title/);
    expect(
      screen.getByRole("radio", { name: /^appTargets.conflict.import / }),
    ).toBeChecked();
    expect(
      screen.queryByRole("radio", { name: /^appTargets.conflict.defer / }),
    ).not.toBeInTheDocument();
  });

  it("asks per conflict and cancelling saves nothing", async () => {
    inspectMock.mockResolvedValue({
      errors: [],
      resolvedDirs: {},
      primaryTarget: "windows",
      conflicts: [
        {
          target: "wsl:Ubuntu",
          dir: "\\\\wsl.localhost\\Ubuntu\\home\\me\\.claude",
          existingHost: "other.example",
          incomingProviderName: "A",
        },
      ],
    });
    renderEditor();
    fireEvent.click(screen.getAllByRole("checkbox")[1]);
    await act(async () => {
      fireEvent.click(screen.getByText("common.save"));
    });
    await screen.findByText(/appTargets.conflict.title/);
    // 默认「暂不写入」
    expect(
      screen.getByRole("radio", { name: /^appTargets.conflict.defer / }),
    ).toBeChecked();
    await act(async () => {
      fireEvent.click(screen.getByText("common.cancel"));
    });
    expect(saveMock).not.toHaveBeenCalled();
    expect(toastMock.info).toHaveBeenCalledWith("appTargets.toast.cancelled");
  });

  it("sends the chosen resolution and reports unsynced targets", async () => {
    inspectMock.mockResolvedValue({
      errors: [],
      resolvedDirs: {},
      primaryTarget: "windows",
      conflicts: [
        { target: "wsl:Ubuntu", dir: "x", incomingProviderName: "A" },
      ],
    });
    saveMock.mockResolvedValue({
      saved: true,
      needsResolution: false,
      errors: [],
      resolvedDirs: {},
      conflicts: [],
      imported: [],
      targets: [
        { target: "wsl:Ubuntu", status: "error", at: 1, detail: "boom" },
      ],
    });
    renderEditor();
    fireEvent.click(screen.getAllByRole("checkbox")[1]);
    await act(async () => {
      fireEvent.click(screen.getByText("common.save"));
    });
    await screen.findByText(/appTargets.conflict.title/);
    fireEvent.click(
      screen.getByRole("radio", { name: /^appTargets.conflict.overwrite / }),
    );
    await act(async () => {
      fireEvent.click(screen.getByText("appTargets.conflict.confirm"));
    });
    await waitFor(() => expect(saveMock).toHaveBeenCalled());
    const [app, config, resolutions] = saveMock.mock.calls[0];
    expect(app).toBe("claude");
    expect(config.wsl).toEqual([
      { distro: "Ubuntu", enabled: true, dir: null },
    ]);
    expect(resolutions).toEqual({ "wsl:Ubuntu": "overwrite" });
    await waitFor(() => expect(toastMock.warning).toHaveBeenCalled());
  });

  it("shows backend field errors on the row", async () => {
    inspectMock.mockResolvedValue({
      errors: [{ target: "wsl:Ubuntu", code: "wslDistroMismatch" }],
      resolvedDirs: {},
      conflicts: [],
    });
    renderEditor();
    fireEvent.click(screen.getAllByRole("checkbox")[1]);
    await act(async () => {
      fireEvent.click(screen.getByText("common.save"));
    });
    expect(
      await screen.findByText("appTargets.errors.wslDistroMismatch"),
    ).toBeInTheDocument();
    expect(saveMock).not.toHaveBeenCalled();
  });

  it("keeps the removal draft available when restoring the old route fails", async () => {
    inspectMock.mockResolvedValue({
      errors: [],
      resolvedDirs: {},
      conflicts: [],
      primaryTarget: "windows",
    });
    saveMock.mockResolvedValue({
      saved: false,
      needsResolution: false,
      errors: [],
      resolvedDirs: {},
      conflicts: [],
      imported: [],
      targets: [
        {
          target: "wsl:Ubuntu",
          status: "error",
          reason: "route_failed",
          detail: "permission denied",
          at: 1,
        },
      ],
    });
    renderEditor({
      ...legacyView,
      source: "saved",
      config: {
        primary: "windows",
        windows: { enabled: true },
        wsl: [{ distro: "Ubuntu", enabled: true, route: true }],
      },
    });
    fireEvent.click(screen.getAllByRole("checkbox")[1]);
    await act(async () => {
      fireEvent.click(screen.getByText("common.save"));
    });
    expect(toastMock.error).toHaveBeenCalledWith(
      "appTargets.toast.detachFailed",
      {
        description: "permission denied",
        duration: 8000,
      },
    );
    expect(screen.getAllByRole("checkbox")[1]).not.toBeChecked();
    expect(screen.getByText("common.save").closest("button")).toBeEnabled();
    expect(screen.getByText("appTargets.unsaved")).toBeInTheDocument();
  });

  it("hides stopped targets while preserving their saved settings when another target is edited", async () => {
    inspectMock.mockResolvedValue({
      errors: [],
      resolvedDirs: {},
      conflicts: [],
      primaryTarget: "windows",
    });
    saveMock.mockResolvedValue({
      saved: true,
      needsResolution: false,
      errors: [],
      resolvedDirs: {},
      conflicts: [],
      imported: [],
      targets: [],
    });
    renderEditor({
      ...legacyView,
      source: "saved",
      config: {
        primary: "windows",
        windows: { enabled: true },
        wsl: [
          { distro: "Ubuntu", enabled: true },
          {
            distro: "Debian",
            enabled: true,
            route: true,
            dir: "\\\\wsl.localhost\\Debian\\home\\me\\.claude",
          },
        ],
      },
    });
    expect(screen.queryByText(/Debian/)).toBeNull();
    fireEvent.click(screen.getAllByRole("checkbox")[1]);
    await act(async () => {
      fireEvent.click(screen.getByText("common.save"));
    });
    expect(saveMock.mock.calls[0][1].wsl).toContainEqual({
      distro: "Debian",
      enabled: true,
      route: true,
      dir: "\\\\wsl.localhost\\Debian\\home\\me\\.claude",
    });
  });

  it("shows blocked notice inline and invalidates providers when import creates cards", async () => {
    inspectMock.mockResolvedValue({
      errors: [],
      resolvedDirs: {},
      conflicts: [],
      primaryTarget: "wsl:Ubuntu",
      blocked: "managed_login_requires_windows_primary",
    });
    const first = renderEditor();
    const boxes = screen.getAllByRole("checkbox");
    fireEvent.click(boxes[1]);
    fireEvent.click(boxes[0]);
    await act(async () => {
      fireEvent.click(screen.getByText("common.save"));
    });
    expect(
      await screen.findByText(
        "appTargets.blocked.managed_login_requires_windows_primary",
      ),
    ).toBeInTheDocument();
    first.unmount();

    inspectMock.mockResolvedValue({
      errors: [],
      resolvedDirs: {},
      conflicts: [
        {
          target: "windows",
          dir: "\\\\wsl.localhost\\Ubuntu\\home\\me\\.claude",
          existingHost: "api.example",
          incomingProviderName: "Main",
        },
      ],
      primaryTarget: "windows",
    });
    saveMock.mockResolvedValue({
      saved: true,
      needsResolution: false,
      errors: [],
      resolvedDirs: {},
      conflicts: [],
      imported: ["imported-1"],
      targets: [{ target: "wsl:Ubuntu", status: "ok", at: 1 }],
    });

    const client = new QueryClient();
    const invalidateSpy = vi.spyOn(client, "invalidateQueries");
    render(
      <QueryClientProvider client={client}>
        <AppTargetsEditor
          app="claude"
          appName="Claude Code"
          view={legacyView}
          inventory={inventory}
          detecting={false}
          onDetect={vi.fn()}
          renderBlock={(actions, body) => (
            <div>
              {actions}
              {body}
            </div>
          )}
        />
      </QueryClientProvider>,
    );
    fireEvent.click(screen.getAllByRole("checkbox")[1]);
    await act(async () => {
      fireEvent.click(screen.getByText("common.save"));
    });
    await act(async () => {
      fireEvent.click(
        screen.getByRole("radio", { name: /^appTargets.conflict.import / }),
      );
      fireEvent.click(screen.getByText("appTargets.conflict.confirm"));
    });
    await waitFor(() =>
      expect(invalidateSpy).toHaveBeenCalledWith({
        queryKey: ["providers", "claude"],
      }),
    );
  });

  it("distinguishes detected WSL apps from uninstalled apps in a running distro", () => {
    const withInstalledApps: WslInventory = {
      ...inventory,
      distros: [
        {
          ...inventory.distros[0],
          installedApps: ["claude"],
        },
      ],
    };
    const client = new QueryClient();
    const { rerender } = render(
      <QueryClientProvider client={client}>
        <AppTargetsEditor
          app="claude"
          appName="Claude Code"
          view={legacyView}
          inventory={withInstalledApps}
          detecting={false}
          onDetect={vi.fn()}
          renderBlock={(actions, body) => (
            <div>
              {actions}
              {body}
            </div>
          )}
        />
      </QueryClientProvider>,
    );
    expect(
      screen.getByText("appTargets.env.installedRunning"),
    ).toBeInTheDocument();
    expect(screen.queryByText("appTargets.env.notInstalled")).toBeNull();

    rerender(
      <QueryClientProvider client={client}>
        <AppTargetsEditor
          app="agy"
          appName="Antigravity"
          view={{ ...legacyView, app: "agy" }}
          inventory={withInstalledApps}
          detecting={false}
          onDetect={vi.fn()}
          renderBlock={(actions, body) => (
            <div>
              {actions}
              {body}
            </div>
          )}
        />
      </QueryClientProvider>,
    );
    expect(screen.getByText("appTargets.env.notInstalled")).toBeInTheDocument();
    expect(screen.queryByText("appTargets.env.installedRunning")).toBeNull();
    expect(screen.queryByText("appTargets.env.running")).toBeNull();
  });

  it("hides checkbox/badge/detect when all WSL distros are stopped, allows resetting Windows dir, and surfaces hidden target errors", async () => {
    const stoppedInventory: WslInventory = {
      hostWindows: true,
      wslAvailable: true,
      distros: [
        {
          distro: "Ubuntu",
          available: true,
          running: false,
          home: "/home/me",
          cached: true,
        },
      ],
    };
    const savedWithCustomWin: AppTargetsView = {
      app: "agy",
      source: "saved",
      config: {
        primary: "windows",
        windows: {
          enabled: true,
          dir: "C:\\Users\\me\\.gemini\\antigravity-cli",
        },
        wsl: [{ distro: "Ubuntu", enabled: true, dir: null }],
      },
      resolvedDirs: {
        windows: "C:\\Users\\me\\.gemini\\config",
      },
      records: {},
    };

    inspectMock.mockResolvedValue({
      errors: [],
      resolvedDirs: { windows: "C:\\Users\\me\\.gemini\\config" },
      conflicts: [],
      primaryTarget: "windows",
    });
    saveMock.mockResolvedValue({
      saved: true,
      needsResolution: false,
      errors: [],
      resolvedDirs: {},
      conflicts: [],
      imported: [],
      targets: [],
    });

    const client = new QueryClient();
    render(
      <QueryClientProvider client={client}>
        <AppTargetsEditor
          app="agy"
          appName="Antigravity"
          view={savedWithCustomWin}
          inventory={stoppedInventory}
          detecting={false}
          onDetect={vi.fn()}
          renderBlock={(actions, body) => (
            <div>
              {actions}
              {body}
            </div>
          )}
        />
      </QueryClientProvider>,
    );

    expect(screen.queryByRole("checkbox")).toBeNull();
    expect(screen.queryByText("Windows")).toBeNull();
    expect(screen.queryByText(/appTargets\.summary/)).toBeNull();
    expect(screen.queryByText("appTargets.detect")).toBeNull();

    // 恢复默认目录后保存，保留未运行的 WSL 目标配置
    fireEvent.click(
      screen.getByRole("button", { name: "settings.resetDefault" }),
    );
    await act(async () => {
      fireEvent.click(screen.getByText("common.save"));
    });
    await waitFor(() => expect(saveMock).toHaveBeenCalled());
    expect(saveMock.mock.calls[0][1]).toMatchObject({
      primary: "windows",
      windows: { enabled: true, dir: null },
      wsl: [{ distro: "Ubuntu", enabled: true, dir: null }],
    });

    // 若后端仍返回隐藏目标的校验错误，不应被吞掉，应可见展示
    inspectMock.mockResolvedValueOnce({
      errors: [{ target: "wsl:Ubuntu", code: "homeUnresolved" }],
      resolvedDirs: {},
      conflicts: [],
      primaryTarget: "windows",
    });
    fireEvent.change(screen.getByRole("textbox"), {
      target: { value: "C:\\Users\\me\\.gemini\\other" },
    });
    await act(async () => {
      fireEvent.click(screen.getByText("common.save"));
    });
    expect(
      await screen.findByText("WSL · Ubuntu: appTargets.errors.homeUnresolved"),
    ).toBeInTheDocument();
  });
});
