import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { WslRouteHosts } from "@/components/settings/WslRouteHosts";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

const setWslClientHostMock = vi.fn();
const wslRouteInfoMock = vi.fn();

vi.mock("@/lib/api/appTargets", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/api/appTargets")>();
  return {
    ...actual,
    appTargetsApi: {
      ...actual.appTargetsApi,
      wslRouteInfo: (...args: unknown[]) => wslRouteInfoMock(...args),
      setWslClientHost: (...args: unknown[]) => setWslClientHostMock(...args),
    },
  };
});

vi.mock("@/hooks/useAppTargets", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/hooks/useAppTargets")>()),
  useAppTargetsOverview: () => ({
    data: {
      multiEnv: true,
      inventory: {
        hostWindows: true,
        wslAvailable: true,
        distros: [
          { distro: "Alpine", available: true, running: true, cached: false },
        ],
      },
      apps: [],
    },
  }),
}));

const toastMock = vi.hoisted(() => ({
  success: vi.fn(),
  error: vi.fn(),
}));
vi.mock("@/lib/toast", () => ({ toast: toastMock }));

describe("WslRouteHosts", () => {
  beforeEach(() => {
    setWslClientHostMock.mockReset();
    wslRouteInfoMock.mockReset();
    wslRouteInfoMock.mockResolvedValue([
      {
        distro: "Alpine",
        networkingMode: "nat",
        detectedHost: "192.168.1.1",
        listenAddress: "127.0.0.1",
        listenUnreachable: true,
      },
    ]);
    Object.values(toastMock).forEach((fn) => fn.mockReset());
  });

  it("shows an inline localized error for invalid hosts and clears it on edit", async () => {
    setWslClientHostMock.mockRejectedValue(
      "请填写 IP 或主机名，不要带协议、端口或路径，也不能是 0.0.0.0 (Enter an IP or host name without scheme, port or path; 0.0.0.0 is not allowed)",
    );

    const client = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });

    render(
      <QueryClientProvider client={client}>
        <WslRouteHosts />
      </QueryClientProvider>,
    );

    const input = await screen.findByLabelText("appTargets.routeHosts.hostFor");
    fireEvent.change(input, { target: { value: "0.0.0.0" } });
    fireEvent.click(screen.getByRole("button", { name: "common.save" }));

    expect(
      await screen.findByText("appTargets.routeHosts.invalidHost"),
    ).toBeInTheDocument();
    expect(input).toHaveAttribute("aria-invalid", "true");
    expect(toastMock.error).not.toHaveBeenCalled();

    fireEvent.change(input, { target: { value: "192.168.1.1" } });
    await waitFor(() =>
      expect(
        screen.queryByText("appTargets.routeHosts.invalidHost"),
      ).toBeNull(),
    );
  });
});
