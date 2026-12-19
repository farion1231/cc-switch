import { QueryClientProvider, type QueryClient } from "@tanstack/react-query";
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  DesktopAppControls,
  DesktopAppMenuItems,
} from "@/components/shell/DesktopAppControls";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { desktopAppKeys } from "@/hooks/useDesktopAppStatus";
import type { AppId, DesktopAppStatus } from "@/lib/api";
import { createTestQueryClient } from "../../utils/testQueryClient";
import { deferred } from "../appsPageTestHelpers";

const mocks = vi.hoisted(() => ({
  getStatus: vi.fn(),
  launch: vi.fn(),
  restart: vi.fn(),
  isWindows: vi.fn(() => true),
  isMac: vi.fn(() => false),
  isLinux: vi.fn(() => false),
  toastSuccess: vi.fn(),
  toastInfo: vi.fn(),
  toastError: vi.fn(),
}));

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, values?: Record<string, string>) =>
      values ? `${key}:${JSON.stringify(values)}` : key,
    i18n: { resolvedLanguage: "en" },
  }),
}));

vi.mock("@/lib/toast", () => ({
  toast: {
    success: mocks.toastSuccess,
    info: mocks.toastInfo,
    error: mocks.toastError,
  },
}));

vi.mock("@/lib/platform", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/platform")>()),
  isWindows: mocks.isWindows,
  isMac: mocks.isMac,
  isLinux: mocks.isLinux,
}));

vi.mock("@/lib/api/desktopApp", () => ({
  desktopAppApi: {
    getStatus: mocks.getStatus,
    launch: mocks.launch,
    restart: mocks.restart,
  },
}));

const START_LABEL = "appPage.desktopApp.startApp";
const RESTART_LABEL = "appPage.desktopApp.restartApp";
const CONFIRM_LABEL = "appPage.desktopApp.confirmRestart";
const RESTORE_LABEL = "appPage.desktopApp.restoreRestartPrompt";
const REFRESH_LABEL = "appPage.desktopApp.refresh";
const INSTALLED = { supported: true, installed: true, running: false };
const MISSING = { ...INSTALLED, installed: false };

const renderControls = (app: AppId = "codex", withMenu = false) => {
  const client = createTestQueryClient();
  const header = (activeApp: AppId) => (
    <QueryClientProvider client={client}>
      <DesktopAppControls key={activeApp} app={activeApp} />
      {withMenu && (
        <DropdownMenu>
          <DropdownMenuTrigger>More</DropdownMenuTrigger>
          <DropdownMenuContent>
            <DesktopAppMenuItems key={activeApp} app={activeApp} />
          </DropdownMenuContent>
        </DropdownMenu>
      )}
    </QueryClientProvider>
  );
  const view = render(header(app));
  const rerenderApp = (nextApp: AppId) => view.rerender(header(nextApp));
  return { ...view, client, rerenderApp };
};

const confirmRestart = () =>
  screen.getByRole("button", { name: CONFIRM_LABEL });

const openRefreshMenu = async () => {
  await userEvent.click(screen.getByRole("button", { name: "More" }));
  return screen.findByRole("menuitem", { name: REFRESH_LABEL });
};

const waitForStatus = (
  client: QueryClient,
  app: AppId,
  expected: Partial<DesktopAppStatus>,
) =>
  waitFor(() =>
    expect(client.getQueryData(desktopAppKeys.status(app))).toMatchObject(
      expected,
    ),
  );

describe("DesktopAppControls", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
    mocks.isWindows.mockReturnValue(true);
    mocks.isMac.mockReturnValue(false);
    mocks.isLinux.mockReturnValue(false);
    mocks.getStatus.mockResolvedValue(INSTALLED);
    mocks.launch.mockResolvedValue(undefined);
    mocks.restart.mockResolvedValue(undefined);
  });

  it("未安装时双置灰，只有在更多菜单中重新检测才强制刷新", async () => {
    mocks.getStatus.mockResolvedValueOnce(MISSING);
    const { client } = renderControls("codex", true);

    await waitForStatus(client, "codex", { installed: false });

    expect(screen.getByRole("button", { name: START_LABEL })).toBeDisabled();
    expect(screen.getByRole("button", { name: RESTART_LABEL })).toBeDisabled();
    expect(screen.queryByText(REFRESH_LABEL)).toBeNull();
    const refresh = await openRefreshMenu();
    expect(mocks.getStatus).toHaveBeenCalledTimes(1);
    expect(
      client
        .getQueryCache()
        .find({ queryKey: desktopAppKeys.status("codex") })
        ?.getObserversCount(),
    ).toBe(1);
    await userEvent.click(refresh);

    await waitForStatus(client, "codex", INSTALLED);
    expect(mocks.getStatus.mock.calls).toEqual([["codex"], ["codex", true]]);
    expect(screen.getByRole("button", { name: START_LABEL })).toBeEnabled();
    expect(screen.getByRole("button", { name: RESTART_LABEL })).toBeEnabled();
    expect(mocks.toastSuccess).toHaveBeenCalledWith(
      'appPage.desktopApp.detected:{"name":"Codex"}',
    );
  });

  it("已安装时合并快速切页和聚焦，过期后在聚焦时重读运行态，不轮询", async () => {
    vi.useFakeTimers();
    try {
      const { client, rerenderApp } = renderControls();
      await act(() => vi.advanceTimersByTimeAsync(1_000));
      rerenderApp("claude");
      rerenderApp("codex");
      act(() => client.getQueryCache().onFocus());
      expect(mocks.getStatus).toHaveBeenCalledTimes(1);

      await act(() => vi.advanceTimersByTimeAsync(30_000));
      expect(mocks.getStatus).toHaveBeenCalledTimes(1);
      mocks.getStatus.mockResolvedValueOnce({ ...INSTALLED, running: true });
      act(() => client.getQueryCache().onFocus());
      await act(() => vi.advanceTimersByTimeAsync(10));
      expect(mocks.getStatus.mock.calls).toEqual([["codex"], ["codex"]]);
      expect(screen.getByRole("button", { name: START_LABEL })).toBeDisabled();
    } finally {
      vi.useRealTimers();
    }
  });

  it("未安装时长时间切走再回来、重新聚焦都不重复检测", async () => {
    vi.useFakeTimers();
    try {
      mocks.getStatus.mockResolvedValue(MISSING);
      const { client, rerenderApp } = renderControls();
      await act(() => vi.advanceTimersByTimeAsync(10));
      rerenderApp("claude");
      await act(() => vi.advanceTimersByTimeAsync(600_000));
      rerenderApp("codex");
      await act(() => client.invalidateQueries());
      act(() => client.getQueryCache().onFocus());
      expect(mocks.getStatus.mock.calls).toEqual([["codex"]]);
    } finally {
      vi.useRealTimers();
    }
  });

  it("重新检测覆盖在途普通查询，切页后迟到的响应不会改写新结果或其他应用", async () => {
    const initial = deferred<DesktopAppStatus>();
    const refresh = deferred<DesktopAppStatus>();
    mocks.getStatus
      .mockReturnValueOnce(initial.promise)
      .mockReturnValueOnce(refresh.promise);
    const { client, rerenderApp } = renderControls("codex", true);

    await userEvent.click(await openRefreshMenu());
    await waitFor(() =>
      expect(mocks.getStatus).toHaveBeenLastCalledWith("codex", true),
    );
    rerenderApp("opencode");
    await waitForStatus(client, "opencode", INSTALLED);
    await act(async () => refresh.resolve(MISSING));
    await waitForStatus(client, "codex", MISSING);
    await act(async () => initial.resolve(INSTALLED));

    expect(client.getQueryData(desktopAppKeys.status("codex"))).toEqual(
      MISSING,
    );
    expect(client.getQueryData(desktopAppKeys.status("opencode"))).toEqual(
      INSTALLED,
    );
    expect(mocks.toastInfo).toHaveBeenCalledWith(
      'appPage.desktopApp.notInstalled:{"name":"Codex"}',
    );
    expect(screen.getByRole("button", { name: START_LABEL })).toBeEnabled();
    expect(mocks.getStatus).toHaveBeenCalledTimes(3);
  });

  it("检测出错时提示实际错误而非未安装，仍可在菜单中重试", async () => {
    mocks.getStatus.mockRejectedValueOnce(new Error("inspection failed"));
    const { client } = renderControls("codex", true);

    await waitFor(() =>
      expect(screen.getByRole("button", { name: START_LABEL })).toHaveAttribute(
        "aria-description",
        'appPage.desktopApp.checkFailed:{"name":"Codex","error":"inspection failed"}',
      ),
    );
    await userEvent.click(await openRefreshMenu());
    await waitForStatus(client, "codex", INSTALLED);
    expect(mocks.getStatus.mock.calls).toEqual([["codex"], ["codex", true]]);
  });

  it("菜单关闭后重新检测仍锁定操作；失败提示详情并保留上次状态", async () => {
    const refresh = deferred<DesktopAppStatus>();
    mocks.getStatus
      .mockResolvedValueOnce(INSTALLED)
      .mockReturnValueOnce(refresh.promise);
    const { client } = renderControls("codex", true);
    await waitForStatus(client, "codex", INSTALLED);
    await userEvent.click(await openRefreshMenu());

    await waitFor(() =>
      expect(screen.getByRole("button", { name: START_LABEL })).toBeDisabled(),
    );
    expect(screen.getByRole("button", { name: RESTART_LABEL })).toBeDisabled();
    await act(async () => refresh.reject(new Error("probe failed")));
    await waitFor(() =>
      expect(screen.getByRole("button", { name: START_LABEL })).toBeEnabled(),
    );
    expect(client.getQueryData(desktopAppKeys.status("codex"))).toEqual(
      INSTALLED,
    );
    expect(mocks.getStatus.mock.calls).toEqual([["codex"], ["codex", true]]);
    expect(mocks.toastError).toHaveBeenCalledWith(
      'appPage.desktopApp.checkFailed:{"name":"Codex","error":"probe failed"}',
    );
  });

  it("像 App.tsx 一样按 app 设置 key，切页时不沿用启动和重启状态", async () => {
    mocks.launch.mockReturnValue(deferred<void>().promise);
    mocks.restart.mockReturnValue(deferred<void>().promise);
    const user = userEvent.setup();
    const { client, rerenderApp } = renderControls("codex", true);

    await waitForStatus(client, "codex", { installed: true });
    await user.click(screen.getByRole("button", { name: START_LABEL }));
    expect(screen.getByRole("button", { name: START_LABEL })).toBeDisabled();
    expect(screen.getByRole("button", { name: RESTART_LABEL })).toBeDisabled();

    rerenderApp("opencode");
    await waitForStatus(client, "opencode", { installed: true });
    expect(mocks.getStatus).toHaveBeenLastCalledWith("opencode");
    await user.click(screen.getByRole("button", { name: RESTART_LABEL }));
    await user.click(confirmRestart());
    expect(mocks.restart).toHaveBeenCalledWith("opencode");
    expect(screen.getByRole("button", { name: START_LABEL })).toBeDisabled();
    expect(screen.getByRole("button", { name: RESTART_LABEL })).toBeDisabled();

    rerenderApp("claude-desktop");
    await waitForStatus(client, "claude-desktop", { installed: true });
    expect(screen.getByRole("button", { name: START_LABEL })).toBeEnabled();
    expect(screen.getByRole("button", { name: RESTART_LABEL })).toBeEnabled();

    rerenderApp("codex");
    expect(screen.getByRole("button", { name: START_LABEL })).toBeDisabled();
    expect(screen.getByRole("button", { name: RESTART_LABEL })).toBeDisabled();
    expect(await openRefreshMenu()).toHaveAttribute("aria-disabled", "true");
    expect(mocks.getStatus).toHaveBeenCalledTimes(3);
  });

  it("连续点击只启动一次，切走后失败只失效原 app，切回时不强制检测", async () => {
    const launch = deferred<void>();
    mocks.launch.mockReturnValueOnce(launch.promise);
    const { client, rerenderApp } = renderControls();
    await waitForStatus(client, "codex", INSTALLED);
    const start = screen.getByRole("button", { name: START_LABEL });
    const restart = screen.getByRole("button", { name: RESTART_LABEL });
    act(() => {
      fireEvent.click(start);
      fireEvent.click(start);
      fireEvent.click(restart);
    });
    await waitFor(() => expect(mocks.launch).toHaveBeenCalledTimes(1));
    expect(mocks.restart).not.toHaveBeenCalled();
    rerenderApp("opencode");
    await waitForStatus(client, "opencode", INSTALLED);
    await act(async () => launch.reject(new Error("app removed")));
    expect(
      client.getQueryState(desktopAppKeys.status("codex"))?.isInvalidated,
    ).toBe(true);
    expect(
      client.getQueryState(desktopAppKeys.status("opencode"))?.isInvalidated,
    ).toBe(false);
    expect(mocks.toastError).toHaveBeenCalledWith(
      'appPage.desktopApp.startFailed:{"name":"Codex","error":"app removed"}',
    );
    mocks.getStatus.mockResolvedValueOnce(MISSING);
    rerenderApp("codex");
    await waitForStatus(client, "codex", MISSING);
    expect(mocks.getStatus.mock.calls).toEqual([
      ["codex"],
      ["opencode"],
      ["codex"],
    ]);
  });

  it.each([
    {
      operation: "launch",
      button: START_LABEL,
      apiMock: () => mocks.launch,
      toastKey: "appPage.desktopApp.startFailed",
    },
    {
      operation: "restart",
      button: RESTART_LABEL,
      apiMock: () => mocks.restart,
      toastKey: "appPage.desktopApp.restartFailed",
    },
  ])(
    "$operation 失败后刷新当前 app 状态，并显示对应 app 的错误",
    async ({ button, apiMock, toastKey }) => {
      mocks.getStatus
        .mockResolvedValueOnce(INSTALLED)
        .mockResolvedValueOnce({ ...INSTALLED, running: true });
      apiMock().mockRejectedValueOnce(new Error("operation failed"));
      const user = userEvent.setup();
      const { client } = renderControls();

      await waitForStatus(client, "codex", { installed: true });
      expect(mocks.getStatus).toHaveBeenCalledTimes(1);
      await user.click(screen.getByRole("button", { name: button }));
      if (button === RESTART_LABEL) await user.click(confirmRestart());

      await waitFor(() => expect(mocks.getStatus).toHaveBeenCalledTimes(2));
      expect(mocks.getStatus).toHaveBeenLastCalledWith("codex");
      await waitForStatus(client, "codex", { installed: true, running: true });
      expect(mocks.toastError).toHaveBeenCalledWith(
        `${toastKey}:${JSON.stringify({ name: "Codex", error: "operation failed" })}`,
      );
    },
  );

  describe("启动和重启后的运行态核实", () => {
    const advance = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
    const key = desktopAppKeys.status("codex");

    beforeEach(() => {
      vi.useFakeTimers();
    });

    afterEach(() => {
      vi.useRealTimers();
    });

    it.each([START_LABEL, RESTART_LABEL])(
      "%s 成功后先显示运行中，再延迟走一次普通查询纠正状态",
      async (button) => {
        const { client } = renderControls();
        await advance(10);
        fireEvent.click(screen.getByRole("button", { name: button }));
        if (button === RESTART_LABEL) fireEvent.click(confirmRestart());
        await advance(1_000);
        expect(client.getQueryData(key)).toMatchObject({ running: true });
        expect(mocks.getStatus).toHaveBeenCalledTimes(1);

        await advance(2_000);
        expect(mocks.getStatus.mock.calls).toEqual([["codex"], ["codex"]]);
        expect(screen.getByRole("button", { name: START_LABEL })).toBeEnabled();
        act(() => client.getQueryCache().onFocus());
        await advance(30_000);
        expect(mocks.getStatus).toHaveBeenCalledTimes(2);
      },
    );

    it("手动重检即使写入相同运行态，也会取代旧的延迟核实", async () => {
      mocks.getStatus.mockResolvedValue({ ...INSTALLED, running: true });
      renderControls("codex", true);
      await advance(10);
      fireEvent.click(screen.getByRole("button", { name: RESTART_LABEL }));
      fireEvent.click(confirmRestart());
      await advance(1_000);
      expect(mocks.restart).toHaveBeenCalledWith("codex");
      fireEvent.keyDown(screen.getByRole("button", { name: "More" }), {
        key: "Enter",
      });
      fireEvent.click(screen.getByRole("menuitem", { name: REFRESH_LABEL }));
      await advance(3_000);
      expect(mocks.getStatus.mock.calls).toEqual([["codex"], ["codex", true]]);
    });

    it("新操作进行中跳过旧核实，切页后新核实仅标记原 app 过期", async () => {
      const restart = deferred<void>();
      mocks.restart.mockReturnValueOnce(restart.promise);
      const { client, rerenderApp } = renderControls();
      await advance(10);
      fireEvent.click(screen.getByRole("button", { name: START_LABEL }));
      await advance(1_000);
      fireEvent.click(screen.getByRole("button", { name: RESTART_LABEL }));
      fireEvent.click(confirmRestart());
      await advance(2_000);
      expect(client.getQueryState(key)?.isInvalidated).toBe(false);
      expect(mocks.getStatus).toHaveBeenCalledTimes(1);

      await act(async () => restart.resolve());
      rerenderApp("opencode");
      await advance(3_000);
      expect(client.getQueryState(key)?.isInvalidated).toBe(true);
      expect(mocks.getStatus.mock.calls).toEqual([["codex"], ["opencode"]]);
      rerenderApp("codex");
      await advance(10);
      expect(mocks.getStatus).toHaveBeenLastCalledWith("codex");
      expect(client.getQueryData(key)).toEqual(INSTALLED);
    });
  });

  it("已安装未运行：启动和重启都可用，点启动会调用后端", async () => {
    const user = userEvent.setup();
    const { client } = renderControls();

    await waitForStatus(client, "codex", { installed: true, running: false });

    const start = screen.getByRole("button", { name: START_LABEL });
    const restart = screen.getByRole("button", { name: RESTART_LABEL });
    expect(start).toBeEnabled();
    expect(restart).toBeEnabled();

    await user.click(start);
    expect(mocks.launch).toHaveBeenCalledWith("codex");
    await waitForStatus(client, "codex", { running: true });
    act(() => client.getQueryCache().onFocus());
    expect(mocks.getStatus).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("button", { name: START_LABEL })).toBeDisabled();
  });

  it("取消或按 Esc 都不会重启或记住勾选，切页后关闭弹窗", async () => {
    const user = userEvent.setup();
    const { client, rerenderApp } = renderControls();
    await waitForStatus(client, "codex", INSTALLED);
    const restart = screen.getByRole("button", { name: RESTART_LABEL });

    await user.click(restart);
    await user.click(screen.getByRole("checkbox"));
    await user.click(screen.getByRole("button", { name: "common.cancel" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    await user.click(restart);
    expect(screen.getByRole("checkbox")).not.toBeChecked();
    await user.click(screen.getByRole("checkbox"));
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("dialog")).toBeNull();
    await user.click(restart);
    expect(screen.getByRole("checkbox")).not.toBeChecked();
    rerenderApp("claude-desktop");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(mocks.restart).not.toHaveBeenCalled();
  });

  it("确认后只跳过当前应用的重启提示，可从更多菜单恢复", async () => {
    const user = userEvent.setup();
    const { client, rerenderApp } = renderControls("codex", true);
    const restart = () => screen.getByRole("button", { name: RESTART_LABEL });
    await waitForStatus(client, "codex", INSTALLED);
    await user.click(restart());
    await user.click(screen.getByRole("checkbox"));
    await user.click(confirmRestart());
    expect(mocks.restart).toHaveBeenCalledTimes(1);

    rerenderApp("opencode");
    await waitForStatus(client, "opencode", INSTALLED);
    await user.click(restart());
    expect(screen.getByRole("dialog")).toHaveAccessibleName(
      'appPage.desktopApp.restartTitle:{"name":"OpenCode"}',
    );
    await user.keyboard("{Escape}");
    rerenderApp("codex");
    await user.click(restart());
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(mocks.restart.mock.calls).toEqual([["codex"], ["codex"]]);

    await openRefreshMenu();
    await user.click(screen.getByRole("menuitem", { name: RESTORE_LABEL }));
    await user.click(restart());
    expect(screen.getByRole("checkbox")).not.toBeChecked();
    expect(mocks.restart).toHaveBeenCalledTimes(2);
  });

  it("运行中：启动灰掉，重启可用并能调用后端", async () => {
    mocks.getStatus.mockResolvedValue({ ...INSTALLED, running: true });
    const user = userEvent.setup();
    const { client } = renderControls();

    await waitForStatus(client, "codex", { running: true });

    expect(screen.getByRole("button", { name: START_LABEL })).toBeDisabled();
    const restart = screen.getByRole("button", { name: RESTART_LABEL });
    expect(restart).toBeEnabled();

    await user.click(restart);
    expect(mocks.restart).not.toHaveBeenCalled();
    expect(screen.getByRole("dialog")).toHaveAccessibleName(
      'appPage.desktopApp.restartTitle:{"name":"Codex"}',
    );
    expect(screen.getByRole("dialog")).toHaveAccessibleDescription(
      "appPage.desktopApp.restartWarning",
    );
    expect(screen.getByRole("checkbox")).not.toBeChecked();
    await user.click(confirmRestart());
    expect(mocks.restart).toHaveBeenCalledWith("codex");
    expect(mocks.getStatus).toHaveBeenCalledTimes(1);
    expect(mocks.toastSuccess).toHaveBeenCalledWith(
      'appPage.desktopApp.restarted:{"name":"Codex"}',
    );
    await user.click(screen.getByRole("button", { name: RESTART_LABEL }));
    expect(screen.getByRole("checkbox")).not.toBeChecked();
    expect(mocks.restart).toHaveBeenCalledTimes(1);
  });

  it.each(["codex", "claude-desktop", "opencode"] as const)(
    "Linux 上为 %s 渲染按钮、请求后端，并在未安装时保持置灰",
    async (app) => {
      mocks.isWindows.mockReturnValue(false);
      mocks.isLinux.mockReturnValue(true);
      mocks.getStatus.mockResolvedValue(MISSING);
      const { client } = renderControls(app);

      await waitForStatus(client, app, { installed: false });

      expect(mocks.getStatus).toHaveBeenCalledWith(app);
      expect(screen.getByRole("button", { name: START_LABEL })).toBeDisabled();
      expect(
        screen.getByRole("button", { name: RESTART_LABEL }),
      ).toBeDisabled();
    },
  );

  it("未知平台不渲染按钮，也不发检测请求", () => {
    mocks.isWindows.mockReturnValue(false);
    const { container } = renderControls();

    expect(container).toBeEmptyDOMElement();
    expect(mocks.getStatus).not.toHaveBeenCalled();
  });

  it("macOS 上渲染启动和重启按钮", async () => {
    mocks.isWindows.mockReturnValue(false);
    mocks.isMac.mockReturnValue(true);
    const { client } = renderControls();

    await waitForStatus(client, "codex", { installed: true });

    expect(screen.getByRole("button", { name: START_LABEL })).toBeEnabled();
    expect(screen.getByRole("button", { name: RESTART_LABEL })).toBeEnabled();
  });

  it("不支持启动的 app 不渲染控制按钮或菜单项", async () => {
    renderControls("claude", true);
    expect(screen.queryByRole("button", { name: START_LABEL })).toBeNull();
    expect(screen.queryByRole("button", { name: RESTART_LABEL })).toBeNull();
    await userEvent.click(screen.getByRole("button", { name: "More" }));
    expect(await screen.findByRole("menu")).toBeInTheDocument();
    expect(screen.queryByRole("menuitem", { name: REFRESH_LABEL })).toBeNull();
    expect(mocks.getStatus).not.toHaveBeenCalled();
  });
});
