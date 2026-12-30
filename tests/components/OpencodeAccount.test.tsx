import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { http, HttpResponse } from "msw";
import { beforeAll, describe, expect, it, vi } from "vitest";
import {
  OpencodeAccountCard,
  OpencodeAccountLogin,
} from "@/components/providers/OpencodeAccount";
import { deliverLoginLink } from "@/lib/authLoginLink";
import { server } from "../msw/server";
import { renderWithQueryClient } from "../utils/testQueryClient";

vi.mock("@/lib/authLoginLink", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/authLoginLink")>()),
  deliverLoginLink: vi.fn().mockResolvedValue(undefined),
}));

beforeAll(() => {
  Element.prototype.scrollIntoView ??= vi.fn();
  window.matchMedia ??= vi.fn().mockReturnValue({
    matches: false,
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
  });
});

describe("OpencodeAccountLogin & OpencodeAccountCard", () => {
  it("lists accounts, switches active workspace, and starts/cancels device login", async () => {
    const accounts = [
      {
        id: "cred_1",
        email: "alice@example.com",
        orgId: "wrk_1",
        orgName: "Personal",
        label: "Personal",
        server: "https://opencode.ai/console",
        authenticated: true,
        expiresAt: Date.now() + 3600_000,
        authenticatedAt: Date.now(),
        error: null,
      },
      {
        id: "cred_2",
        email: "alice@example.com",
        orgId: "wrk_2",
        orgName: "Team",
        label: "Team",
        server: "https://opencode.ai/console",
        authenticated: true,
        expiresAt: Date.now() + 3600_000,
        authenticatedAt: Date.now(),
        error: null,
      },
    ];
    let currentAccountId = "cred_1";
    const cancelSpy = vi.fn();

    server.use(
      http.post("http://tauri.local/opencode_oauth_status", () =>
        HttpResponse.json({
          accounts,
          currentAccountId,
          activeIsApiKey: false,
        }),
      ),
      http.post(
        "http://tauri.local/opencode_oauth_use_account",
        async ({ request }) => {
          const body = (await request.json()) as { accountId: string };
          currentAccountId = body.accountId;
          return HttpResponse.json({
            accounts,
            currentAccountId,
            activeIsApiKey: false,
          });
        },
      ),
      http.post(
        "http://tauri.local/opencode_oauth_cancel",
        async ({ request }) => {
          const body = (await request.json()) as { flowId: string };
          cancelSpy(body.flowId);
          return HttpResponse.json(true);
        },
      ),
    );

    renderWithQueryClient(<OpencodeAccountLogin />);

    await waitFor(() =>
      expect(screen.getByText("Personal")).toBeInTheDocument(),
    );
    const team = screen
      .getByText("Team")
      .closest(".auth-account-row") as HTMLElement;
    expect(
      await within(team).findByText("opencode.oauth.noGoSubscription"),
    ).toBeInTheDocument();
    fireEvent.keyDown(
      within(team).getByRole("button", {
        name: /更多操作|authCenter.accountMenu/,
      }),
      { key: "Enter" },
    );
    fireEvent.click(
      await screen.findByRole("menuitem", {
        name: /切换 OpenCode|authCenter.switchAppTo/,
      }),
    );
    await waitFor(() => expect(currentAccountId).toBe("cred_2"));
    expect(
      await within(team).findByText(/OpenCode 在用|authCenter.inUseBy/),
    ).toBeInTheDocument();

    fireEvent.click(
      screen.getByRole("button", { name: /authCenter\.add|添加/ }),
    );
    await waitFor(() =>
      expect(screen.getByText("MOCK-CODE")).toBeInTheDocument(),
    );

    fireEvent.click(
      screen.getByRole("button", { name: /common\.cancel|取消/ }),
    );
    await waitFor(() => expect(cancelSpy).toHaveBeenCalledWith("mock-flow"));
  });

  it("cancels a late device code without opening the login link", async () => {
    let release!: () => void;
    const pending = new Promise<void>((resolve) => {
      release = resolve;
    });
    const cancelled = vi.fn();
    server.use(
      http.post("http://tauri.local/opencode_oauth_start", async () => {
        await pending;
        return HttpResponse.json({
          flowId: "late",
          userCode: "LATE-CODE",
          verificationUri: "https://opencode.ai/console/device",
          interval: 5,
        });
      }),
      http.post(
        "http://tauri.local/opencode_oauth_cancel",
        async ({ request }) => {
          cancelled(await request.json());
          return HttpResponse.json(true);
        },
      ),
    );
    vi.mocked(deliverLoginLink).mockClear();
    renderWithQueryClient(<OpencodeAccountLogin />);
    await screen.findByText("opencode.oauth.empty");
    fireEvent.click(
      screen.getByRole("button", { name: /authCenter\.add|添加/ }),
    );
    fireEvent.click(
      await screen.findByRole("button", { name: /common\.cancel|取消/ }),
    );
    release();
    await waitFor(() =>
      expect(cancelled).toHaveBeenCalledWith({ flowId: "late" }),
    );
    expect(deliverLoginLink).not.toHaveBeenCalled();
  });

  it("renders OpencodeAccountCard with workspace details and manage button", () => {
    const onManageAccounts = vi.fn();
    renderWithQueryClient(
      <OpencodeAccountCard
        account={{
          id: "cred_1",
          email: "alice@example.com",
          orgId: "wrk_1",
          orgName: "Personal",
          label: "Personal",
          server: "https://opencode.ai/console",
          authenticated: true,
          expiresAt: Date.now() + 3600_000,
          authenticatedAt: Date.now(),
          error: null,
        }}
        onManageAccounts={onManageAccounts}
      />,
    );

    expect(screen.getByText("Personal")).toBeInTheDocument();
    expect(
      screen.getByText("alice@example.com · Personal"),
    ).toBeInTheDocument();
    fireEvent.click(
      screen.getByRole("button", { name: "opencode.oauth.manageAccounts" }),
    );
    expect(onManageAccounts).toHaveBeenCalledTimes(1);
  });

  it("refreshes status and marks account for reauth when quota returns expired", async () => {
    let authenticated = true;
    server.use(
      http.post("http://tauri.local/opencode_oauth_status", () =>
        HttpResponse.json({
          accounts: [
            {
              id: "cred_expired",
              email: "expired@example.com",
              orgId: "wrk_exp",
              orgName: "Expired Workspace",
              label: "Expired Workspace",
              server: "https://opencode.ai/console",
              authenticated,
              expiresAt: Date.now() + 3600_000,
              authenticatedAt: Date.now(),
              error: authenticated ? null : "expired",
            },
          ],
          currentAccountId: "cred_expired",
          activeIsApiKey: false,
        }),
      ),
      http.post("http://tauri.local/opencode_oauth_quota", () => {
        authenticated = false;
        return HttpResponse.json({
          tool: "opencode_oauth",
          credentialStatus: "expired",
          credentialMessage: "Session expired",
          success: false,
          tiers: [],
          extraUsage: null,
          resetCredits: null,
          creditsBalance: null,
          planName: null,
          error: "Authentication failed: OpenCode session expired",
          queriedAt: Date.now(),
        });
      }),
    );

    renderWithQueryClient(<OpencodeAccountLogin />);

    await waitFor(() =>
      expect(screen.getByText("expired@example.com")).toBeInTheDocument(),
    );
    await waitFor(() =>
      expect(
        screen.getByText(/authCenter\.needsReauth|需要重新登录/),
      ).toBeInTheDocument(),
    );
  });

  it("shows requiresV2 warning and disables add button when OpenCode 2.x store is absent", async () => {
    server.use(
      http.post("http://tauri.local/opencode_oauth_status", () =>
        HttpResponse.json({
          accounts: [],
          currentAccountId: null,
          activeIsApiKey: false,
          v2Required: true,
        }),
      ),
    );

    renderWithQueryClient(<OpencodeAccountLogin />);

    await waitFor(() =>
      expect(screen.getByText("opencode.oauth.requiresV2")).toBeInTheDocument(),
    );
    expect(
      screen.getByRole("button", { name: /authCenter\.add|添加/ }),
    ).toHaveAttribute("aria-disabled", "true");
  });
});
