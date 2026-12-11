import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { describe, it, expect, vi, beforeEach } from "vitest";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";
import { CodexStaleClientsNotice } from "@/components/providers/CodexStaleClientsNotice";
import type { CodexDesktopClient, CodexStaleClients } from "@/types/proxy";
import { server } from "../msw/server";

vi.mock("sonner", () => ({
  toast: {
    success: vi.fn(),
    info: vi.fn(),
    error: vi.fn(),
    warning: vi.fn(),
  },
}));

const TAURI_ENDPOINT = "http://tauri.local";
const RESTART = `${TAURI_ENDPOINT}/restart_codex_app_server_daemon`;
const RESTART_DESKTOP = `${TAURI_ENDPOINT}/restart_codex_desktop`;

function renderNotice(
  staleClients: CodexStaleClients,
  desktops?: CodexDesktopClient[],
) {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  const invalidate = vi.spyOn(queryClient, "invalidateQueries");
  const notice = (
    clients: CodexStaleClients,
    desktopTargets?: CodexDesktopClient[],
  ) => (
    <QueryClientProvider client={queryClient}>
      <CodexStaleClientsNotice
        staleClients={clients}
        desktopTargets={desktopTargets}
      />
    </QueryClientProvider>
  );
  const { rerender } = render(notice(staleClients, desktops));
  return {
    invalidate,
    refresh: (clients: CodexStaleClients) => rerender(notice(clients)),
  };
}

function clickRestartAndConfirm() {
  fireEvent.click(
    screen.getByRole("button", { name: "proxy.stackMode.codexStale.restart" }),
  );
  fireEvent.click(
    screen.getByRole("button", { name: "proxy.stackMode.codexStale.confirm" }),
  );
}

describe("CodexStaleClientsNotice", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("explains a potentially cached account without claiming models are missing", () => {
    renderNotice({ daemon: true, others: false, auth: true });
    expect(
      screen.getByText("proxy.stackMode.codexStale.authTitle"),
    ).toBeInTheDocument();
    expect(
      screen.queryByText("proxy.stackMode.codexStale.title"),
    ).not.toBeInTheDocument();
  });

  it("shows one action for the detected desktops and restores the daemon action after refresh", async () => {
    const calls: string[] = [];
    server.use(
      http.post(RESTART, () => {
        calls.push("daemon");
        return HttpResponse.json("restarted");
      }),
      http.post(RESTART_DESKTOP, async ({ request }) => {
        const { clientId } = (await request.json()) as { clientId: string };
        calls.push(clientId);
        return clientId === "10:100"
          ? HttpResponse.json("desktop busy", { status: 500 })
          : HttpResponse.json("restarted");
      }),
    );
    const { invalidate, refresh } = renderNotice(
      { daemon: true, others: true },
      [
        { id: "10:100", edition: "stable" },
        { id: "20:200", edition: "beta" },
      ],
    );
    const restart = screen.getByRole("button", {
      name: "proxy.stackMode.codexStale.restartDesktops",
    });
    expect(
      screen.queryByRole("button", {
        name: "proxy.stackMode.codexStale.restart",
      }),
    ).not.toBeInTheDocument();
    expect(screen.getAllByRole("button")).toEqual([restart]);
    expect(
      screen.getByText("proxy.stackMode.codexStale.others"),
    ).toBeInTheDocument();
    fireEvent.click(restart);
    expect(screen.queryByRole("menu")).not.toBeInTheDocument();
    expect(
      screen.getByText("proxy.stackMode.codexStale.confirmAllMessage"),
    ).toBeInTheDocument();
    expect(calls).toEqual([]);
    fireEvent.click(
      screen.getByRole("button", {
        name: "proxy.stackMode.codexStale.confirm",
      }),
    );
    await waitFor(() =>
      expect(toast.success).toHaveBeenCalledWith(
        "proxy.stackMode.codexStale.desktopRestarted",
        expect.anything(),
      ),
    );
    expect(calls).toEqual(["10:100", "20:200"]);
    expect(toast.error).toHaveBeenCalledWith(
      "proxy.stackMode.codexStale.desktopFailed",
    );
    expect(invalidate).toHaveBeenCalledTimes(1);
    expect(invalidate).toHaveBeenCalledWith({
      queryKey: ["providers", "codex"],
    });
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );
    refresh({ daemon: true, others: false });
    expect(
      screen.getByRole("button", {
        name: "proxy.stackMode.codexStale.restart",
      }),
    ).toBeInTheDocument();
    expect(calls).not.toContain("daemon");
  });

  it("only exposes dismissal when the parent provides it", () => {
    renderNotice({ daemon: false, others: true });
    expect(
      screen.queryByRole("button", { name: "common.close" }),
    ).not.toBeInTheDocument();
  });

  it("keeps the original unverified warning and acknowledges it when dismissed", async () => {
    const acknowledge = vi.fn();
    server.use(
      http.post(`${TAURI_ENDPOINT}/acknowledge_codex_stale_clients`, () => {
        acknowledge();
        return HttpResponse.json(null);
      }),
    );
    renderNotice({ daemon: false, others: true, unverified: true });
    expect(
      screen.getByText("proxy.stackMode.codexStale.unverifiedTitle"),
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: /codexStale\.restart/ }),
    ).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "common.close" }));
    await waitFor(() => expect(acknowledge).toHaveBeenCalledTimes(1));
  });

  it("restarts the daemon only after the user confirms", async () => {
    let restarts = 0;
    server.use(
      http.post(RESTART, () => {
        restarts += 1;
        return HttpResponse.json("restarted");
      }),
    );
    const { invalidate } = renderNotice({ daemon: true, others: false });

    expect(
      screen.getByText("proxy.stackMode.codexStale.daemon"),
    ).toBeInTheDocument();
    expect(
      screen.queryByText("proxy.stackMode.codexStale.others"),
    ).not.toBeInTheDocument();

    fireEvent.click(
      screen.getByRole("button", {
        name: "proxy.stackMode.codexStale.restart",
      }),
    );
    // 只是打开确认框：会中断正在运行的任务，没确认之前不重启。
    expect(
      screen.getByText("proxy.stackMode.codexStale.confirmMessage"),
    ).toBeInTheDocument();
    expect(restarts).toBe(0);

    fireEvent.click(
      screen.getByRole("button", {
        name: "proxy.stackMode.codexStale.confirm",
      }),
    );
    await waitFor(() =>
      expect(toast.success).toHaveBeenCalledWith(
        "proxy.stackMode.codexStale.restarted",
        expect.anything(),
      ),
    );
    expect(restarts).toBe(1);
    // 重新查 Stack 名单，提示随之消失。
    expect(invalidate).toHaveBeenCalledWith({
      queryKey: ["providers", "codex"],
    });
    await waitFor(() =>
      expect(
        screen.queryByText("proxy.stackMode.codexStale.confirmMessage"),
      ).not.toBeInTheDocument(),
    );
  });

  it("says so when the daemon is not running", async () => {
    server.use(http.post(RESTART, () => HttpResponse.json("notRunning")));
    renderNotice({ daemon: true, others: true });
    clickRestartAndConfirm();
    await waitFor(() =>
      expect(toast.info).toHaveBeenCalledWith(
        "proxy.stackMode.codexStale.notRunning",
        expect.anything(),
      ),
    );
    expect(toast.success).not.toHaveBeenCalled();
  });

  it("shows the failure", async () => {
    server.use(
      http.post(RESTART, () =>
        HttpResponse.json("重启 Codex 守护进程失败: boom", { status: 500 }),
      ),
    );
    renderNotice({ daemon: true, others: false });
    clickRestartAndConfirm();
    await waitFor(() =>
      expect(toast.error).toHaveBeenCalledWith(
        "proxy.stackMode.codexStale.failed",
      ),
    );
  });

  it("gives other clients manual instructions without a restart action", () => {
    renderNotice({ daemon: false, others: true });
    expect(
      screen.getByText("proxy.stackMode.codexStale.others"),
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("button", {
        name: /proxy\.stackMode\.codexStale\.restart/,
      }),
    ).not.toBeInTheDocument();
  });
});
