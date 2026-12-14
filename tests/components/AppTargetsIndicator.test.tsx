import { act, fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { AppTargetsIndicator } from "@/components/providers/AppTargetsIndicator";
import type { AppTargetsView } from "@/lib/api/appTargets";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, options?: Record<string, unknown>) =>
      options?.target
        ? `${key}:${options.target}`
        : options?.detail
          ? `${key}:${options.detail}`
          : key,
  }),
}));

const syncMock = vi.fn();
const overviewMock = vi.fn();
vi.mock("@/lib/api/appTargets", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/api/appTargets")>();
  return {
    ...actual,
    appTargetsApi: {
      sync: (...args: unknown[]) => syncMock(...args),
      overview: (...args: unknown[]) => overviewMock(...args),
    },
  };
});

const view: AppTargetsView = {
  app: "claude",
  source: "saved",
  config: {
    primary: "windows",
    windows: { enabled: true },
    wsl: [{ distro: "Alpine", enabled: true, route: false }],
  },
  resolvedDirs: {},
  records: {
    "wsl:Alpine": {
      status: "ok",
      providerId: "b",
      at: 1,
      routed: false,
    },
  },
};
let wslRunning = true;

vi.mock("@/hooks/useAppTargets", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/hooks/useAppTargets")>();
  return {
    ...actual,
    useAppTargetsOverview: () => ({
      data: {
        apps: [view],
        inventory: {
          hostWindows: true,
          wslAvailable: true,
          distros: [
            {
              distro: "Alpine",
              available: true,
              running: wslRunning,
              cached: !wslRunning,
            },
          ],
        },
      },
    }),
    useInvalidateAppTargets: () => () => Promise.resolve(),
  };
});

const toastMock = vi.hoisted(() => ({
  success: vi.fn(),
  error: vi.fn(),
  warning: vi.fn(),
  info: vi.fn(),
}));
vi.mock("@/lib/toast", () => ({ toast: toastMock }));

describe("AppTargetsIndicator routing toggle", () => {
  beforeEach(() => {
    view.app = "claude";
    wslRunning = true;
    syncMock.mockReset();
    overviewMock.mockReset();
    overviewMock.mockResolvedValue({});
    view.records = {
      "wsl:Alpine": { status: "ok", providerId: "b", at: 1, routed: false },
    };
    Object.values(toastMock).forEach((fn) => fn.mockReset());
  });

  it("shows that WSL always shares the Windows route without an independent toggle", async () => {
    render(<AppTargetsIndicator app="claude" currentProviderId="a" />);
    fireEvent.click(
      screen.getByRole("button", { name: "appTargets.indicator.title" }),
    );
    const toggle = await screen.findByRole("switch", {
      name: "appTargets.route.joinFor:WSL · Alpine",
    });
    expect(toggle).toBeChecked();
    expect(toggle).toBeDisabled();
    expect(overviewMock).toHaveBeenCalledWith(true);
    fireEvent.click(toggle);
  });

  it("shows routing toggle for Antigravity as well", async () => {
    view.app = "agy";
    render(<AppTargetsIndicator app="agy" currentProviderId="a" />);
    fireEvent.click(
      screen.getByRole("button", { name: "appTargets.indicator.title" }),
    );
    const toggle = await screen.findByRole("switch", {
      name: "appTargets.route.joinFor:WSL · Alpine",
    });
    expect(toggle).toBeChecked();
    expect(toggle).toBeDisabled();
  });

  it("has no routing toggle for OpenCode", async () => {
    view.app = "opencode";
    render(<AppTargetsIndicator app="opencode" />);
    fireEvent.click(
      screen.getByRole("button", { name: "appTargets.indicator.title" }),
    );
    expect(screen.queryAllByRole("switch")).toHaveLength(0);
  });

  it("hides saved WSL targets after shutdown and shows them again after startup", () => {
    const { rerender } = render(<AppTargetsIndicator app="claude" />);
    expect(
      screen.getByRole("button", { name: "appTargets.indicator.title" }),
    ).toBeInTheDocument();
    wslRunning = false;
    rerender(<AppTargetsIndicator app="claude" />);
    expect(
      screen.queryByRole("button", { name: "appTargets.indicator.title" }),
    ).toBeNull();
    expect(view.config.wsl[0].enabled).toBe(true);
    wslRunning = true;
    rerender(<AppTargetsIndicator app="claude" />);
    expect(
      screen.getByRole("button", { name: "appTargets.indicator.title" }),
    ).toBeInTheDocument();
  });

  it.each(["partial", "ok"] as const)(
    "retries shared-content failures even with a %s record",
    async (status) => {
      view.records["wsl:Alpine"] = {
        status,
        providerId: "b",
        at: 1,
        routed: true,
        warnings: ["mcp_failed:permission denied"],
      };
      syncMock.mockResolvedValue({
        targets: [
          {
            target: "wsl:Alpine",
            ...view.records["wsl:Alpine"],
            status: "partial",
          },
        ],
      });
      render(<AppTargetsIndicator app="claude" />);
      fireEvent.click(
        screen.getByRole("button", { name: "appTargets.indicator.title" }),
      );
      expect(
        await screen.findByText(
          "appTargets.syncFailure.mcp_failed:permission denied",
        ),
      ).toBeInTheDocument();
      const retry = screen.getByRole("button", {
        name: "appTargets.indicator.retry",
      });
      expect(retry).toBeEnabled();
      await act(async () => {
        fireEvent.click(retry);
      });
      expect(syncMock).toHaveBeenCalledWith("claude", ["wsl:Alpine"]);
      expect(toastMock.warning).toHaveBeenCalledWith(
        "appTargets.toast.partial",
        {
          description: "appTargets.syncFailure.mcp_failed:permission denied",
        },
      );
      expect(toastMock.success).not.toHaveBeenCalled();
    },
  );

  it("opens config and routing settings from shortcuts and closes popover", async () => {
    const onOpenConfig = vi.fn();
    const onOpenRouting = vi.fn();
    view.records["wsl:Alpine"] = {
      status: "ok",
      providerId: "b",
      at: 1,
      routed: true,
      warnings: ["listen_loopback"],
    };
    const { unmount } = render(
      <AppTargetsIndicator
        app="claude"
        onOpenConfig={onOpenConfig}
        onOpenRouting={onOpenRouting}
      />,
    );
    const trigger = screen.getByRole("button", {
      name: "appTargets.indicator.title",
    });
    fireEvent.click(trigger);
    const routingBtn = await screen.findByRole("button", {
      name: "appTargets.indicator.openRouting",
    });
    await act(async () => {
      fireEvent.click(routingBtn);
    });
    expect(onOpenRouting).toHaveBeenCalledTimes(1);
    expect(trigger).toHaveAttribute("aria-expanded", "false");
    unmount();

    render(
      <AppTargetsIndicator
        app="claude"
        onOpenConfig={onOpenConfig}
        onOpenRouting={onOpenRouting}
      />,
    );
    fireEvent.click(
      screen.getByRole("button", { name: "appTargets.indicator.title" }),
    );
    const configBtn = await screen.findByRole("button", {
      name: "appTargets.indicator.configure",
    });
    await act(async () => {
      fireEvent.click(configBtn);
    });
    expect(onOpenConfig).toHaveBeenCalledTimes(1);
  });
});
