import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { http, HttpResponse } from "msw";
import type { TFunction } from "i18next";
import type { ExternalToast } from "sonner";
import { DesktopAppRestartHost } from "@/components/shell/DesktopAppRestartHost";
import { DESKTOP_CAPABLE_APPS } from "@/lib/api/desktopApp";
import { toast } from "@/lib/toast";
import {
  SKIP_DESKTOP_RESTART_CONFIRM_KEY,
  dismissDesktopRestartRequest,
  showDesktopRestartableToast,
} from "@/utils/desktopRestartToast";
import { server } from "../msw/server";

const toastMocks = vi.hoisted(() => ({
  nextId: 1,
  success: vi.fn(
    (_message: unknown, _options?: ExternalToast) => toastMocks.nextId++,
  ),
  error: vi.fn(),
}));

vi.mock("@/lib/toast", () => ({
  toast: {
    success: toastMocks.success,
    error: toastMocks.error,
    info: vi.fn(),
    warning: vi.fn(),
  },
  showScopedSuccess: (
    _scope: string,
    message: unknown,
    options?: ExternalToast,
  ) => toastMocks.success(message, options),
}));

const TAURI_ENDPOINT = "http://tauri.local";
const t = ((key: string) => key) as unknown as TFunction;

describe("showDesktopRestartableToast and DesktopAppRestartHost", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    toastMocks.nextId = 1;
    dismissDesktopRestartRequest();
    window.localStorage.removeItem(SKIP_DESKTOP_RESTART_CONFIRM_KEY);
  });

  it("shows the primary toast synchronously and skips action when not installed", async () => {
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_desktop_app_status`, () =>
        HttpResponse.json({
          supported: true,
          installed: false,
          running: false,
          displayName: "Codex",
        }),
      ),
    );

    const id = showDesktopRestartableToast({
      app: "codex",
      message: "notifications.codexRestartRequired",
      t,
      options: { closeButton: true },
    });

    expect(id).toBe(1);
    expect(toast.success).toHaveBeenCalledTimes(1);
    expect(toast.success).toHaveBeenCalledWith(
      "notifications.codexRestartRequired",
      { closeButton: true },
    );

    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(toast.success).toHaveBeenCalledTimes(1);
  });

  it.each([...DESKTOP_CAPABLE_APPS])(
    "attaches an in-place restart action for installed %s desktop app",
    async (app) => {
      server.use(
        http.post(`${TAURI_ENDPOINT}/get_desktop_app_status`, () =>
          HttpResponse.json({
            supported: true,
            installed: true,
            running: true,
            displayName: app,
          }),
        ),
      );

      const id = showDesktopRestartableToast({
        app,
        message: "switch ok",
        t,
        options: { closeButton: true },
        requireRunning: true,
      });

      await waitFor(() => expect(toast.success).toHaveBeenCalledTimes(2));
      expect(toast.success).toHaveBeenNthCalledWith(
        2,
        "switch ok",
        expect.objectContaining({
          id,
          duration: 8000,
          closeButton: true,
          action: expect.objectContaining({
            label: "appPage.desktopApp.restartApp",
            onClick: expect.any(Function),
          }),
        }),
      );
    },
  );

  it("does not attach restart action when requireRunning is true and app is stopped", async () => {
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_desktop_app_status`, () =>
        HttpResponse.json({
          supported: true,
          installed: true,
          running: false,
          displayName: "Claude Desktop",
        }),
      ),
    );

    showDesktopRestartableToast({
      app: "claude-desktop",
      message: "notifications.addToConfigSuccess",
      t,
      requireRunning: true,
    });

    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(toast.success).toHaveBeenCalledTimes(1);
  });

  it("confirms via DesktopAppRestartHost when running and remembers 'dont ask again'", async () => {
    let restarts = 0;
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_desktop_app_status`, () =>
        HttpResponse.json({
          supported: true,
          installed: true,
          running: true,
          displayName: "Antigravity",
        }),
      ),
      http.post(`${TAURI_ENDPOINT}/restart_desktop_app`, () => {
        restarts += 1;
        return HttpResponse.json(null);
      }),
    );

    const queryClient = new QueryClient({
      defaultOptions: {
        queries: { retry: false },
        mutations: { retry: false },
      },
    });
    render(
      <QueryClientProvider client={queryClient}>
        <DesktopAppRestartHost />
      </QueryClientProvider>,
    );

    showDesktopRestartableToast({
      app: "agy",
      message: "notifications.agyRestartRequired",
      t,
      queryClient,
    });

    await waitFor(() => expect(toast.success).toHaveBeenCalledTimes(2));
    const action = toastMocks.success.mock.calls[1][1]?.action as unknown as {
      onClick: () => void;
    };

    act(() => {
      action.onClick();
    });
    expect(
      await screen.findByText("appPage.desktopApp.confirmRestartTitle"),
    ).toBeInTheDocument();
    expect(restarts).toBe(0);

    fireEvent.click(screen.getByRole("checkbox"));
    fireEvent.click(
      screen.getByRole("button", { name: "appPage.desktopApp.confirmRestart" }),
    );

    await waitFor(() => expect(restarts).toBe(1));
    expect(window.localStorage.getItem(SKIP_DESKTOP_RESTART_CONFIRM_KEY)).toBe(
      "1",
    );
    await waitFor(() =>
      expect(
        screen.queryByText("appPage.desktopApp.confirmRestartTitle"),
      ).not.toBeInTheDocument(),
    );

    // Subsequent action clicks skip confirmation once saved.
    act(() => {
      action.onClick();
    });
    await waitFor(() => expect(restarts).toBe(2));
    expect(
      screen.queryByText("appPage.desktopApp.confirmRestartTitle"),
    ).not.toBeInTheDocument();
  });

  it("restarts immediately without confirmation when the desktop app is not running", async () => {
    let restarts = 0;
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_desktop_app_status`, () =>
        HttpResponse.json({
          supported: true,
          installed: true,
          running: false,
          displayName: "Antigravity",
        }),
      ),
      http.post(`${TAURI_ENDPOINT}/restart_desktop_app`, () => {
        restarts += 1;
        return HttpResponse.json(null);
      }),
    );

    render(<DesktopAppRestartHost />);
    showDesktopRestartableToast({
      app: "agy",
      message: "switch ok",
      t,
    });

    await waitFor(() => expect(toast.success).toHaveBeenCalledTimes(2));
    const action = toastMocks.success.mock.calls[1][1]?.action as unknown as {
      onClick: () => void;
    };
    act(() => {
      action.onClick();
    });

    await waitFor(() => expect(restarts).toBe(1));
    expect(
      screen.queryByText("appPage.desktopApp.confirmRestartTitle"),
    ).not.toBeInTheDocument();
  });

  it("attaches restart hint description when appendRestartHint is true without overwriting existing description", async () => {
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_desktop_app_status`, () =>
        HttpResponse.json({
          supported: true,
          installed: true,
          running: false,
          displayName: "Claude Desktop",
        }),
      ),
    );

    const hintT = ((key: string, params?: Record<string, unknown>) =>
      key === "mode.toast.restartHint"
        ? ` 重启 ${params?.app} 后生效。`
        : key) as unknown as TFunction;

    showDesktopRestartableToast({
      app: "claude-desktop",
      message: "notifications.addToConfigSuccess",
      t: hintT,
      options: { closeButton: true },
      appendRestartHint: true,
    });

    await waitFor(() => expect(toast.success).toHaveBeenCalledTimes(2));
    expect(toast.success).toHaveBeenNthCalledWith(
      2,
      "notifications.addToConfigSuccess",
      expect.objectContaining({
        description: "重启 Claude Desktop 后生效。",
        closeButton: true,
        action: expect.objectContaining({
          label: "appPage.desktopApp.restartApp",
        }),
      }),
    );

    showDesktopRestartableToast({
      app: "claude-desktop",
      message: "notifications.addToConfigSuccess",
      t: hintT,
      options: { description: "custom description", closeButton: true },
      appendRestartHint: true,
    });

    await waitFor(() => expect(toast.success).toHaveBeenCalledTimes(4));
    expect(toast.success).toHaveBeenNthCalledWith(
      4,
      "notifications.addToConfigSuccess",
      expect.objectContaining({
        description: "custom description",
      }),
    );
  });

  it("re-probes running state when the restart action is clicked", async () => {
    let probeCount = 0;
    let restarts = 0;
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_desktop_app_status`, () => {
        probeCount += 1;
        return HttpResponse.json({
          supported: true,
          installed: true,
          running: probeCount > 1,
          displayName: "Codex",
        });
      }),
      http.post(`${TAURI_ENDPOINT}/restart_desktop_app`, () => {
        restarts += 1;
        return HttpResponse.json(null);
      }),
    );

    render(<DesktopAppRestartHost />);
    showDesktopRestartableToast({
      app: "codex",
      message: "notifications.codexRestartRequired",
      t,
    });

    await waitFor(() => expect(toast.success).toHaveBeenCalledTimes(2));
    const action = toastMocks.success.mock.calls[1][1]?.action as unknown as {
      onClick: () => void;
    };

    act(() => {
      action.onClick();
    });

    expect(
      await screen.findByText("appPage.desktopApp.confirmRestartTitle"),
    ).toBeInTheDocument();
    expect(restarts).toBe(0);
    expect(probeCount).toBe(2);
  });
});
