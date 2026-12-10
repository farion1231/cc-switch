import type { ReactNode } from "react";
import { act, renderHook, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { useWorkBuddyOfficial } from "@/components/providers/useWorkBuddyOfficial";
import type { ManagedAuthAccount } from "@/lib/api";
import type { Provider } from "@/types";
import type { WorkBuddyEdition } from "@/config/workbuddy";

const mocks = vi.hoisted(() => ({
  status: vi.fn(),
  live: vi.fn(),
  switchAccount: vi.fn(),
  open: vi.fn(),
  success: vi.fn(),
}));
vi.mock("@/lib/api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/api")>();
  return {
    ...actual,
    authApi: {
      ...actual.authApi,
      authGetStatus: mocks.status,
      workbuddyAccountLiveState: mocks.live,
      authSetDefaultAccount: mocks.switchAccount,
      workbuddyAccountOpenApp: mocks.open,
    },
  };
});
vi.mock("@/lib/toast", () => ({
  toast: { success: mocks.success, error: vi.fn() },
}));

const accounts: ManagedAuthAccount[] = [
  { id: "cn-current", github_domain: "workbuddy", is_default: true },
  { id: "cn-other", github_domain: "workbuddy", is_default: false },
  { id: "global:current", github_domain: "workbuddy-ai", is_default: true },
  { id: "global:other", github_domain: "workbuddy-ai", is_default: false },
].map((account) => ({
  provider: "workbuddy_account",
  login: account.id,
  avatar_url: null,
  authenticated_at: 0,
  requires_reauth: false,
  ...account,
}));

function setup() {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={client}>{children}</QueryClientProvider>
  );
  return renderHook(({ enabled }) => useWorkBuddyOfficial(enabled), {
    wrapper,
    initialProps: { enabled: true },
  });
}

describe("WorkBuddy official cards across editions", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.status.mockResolvedValue({
      provider: "workbuddy_account",
      authenticated: true,
      default_account_id: "cn-current",
      accounts,
    });
    mocks.switchAccount.mockResolvedValue(undefined);
    mocks.open.mockResolvedValue(undefined);
  });

  it.each(["cn", "global"] as const)(
    "only blocks %s accounts while that client is running and opens the other edition after switching",
    async (runningEdition) => {
      mocks.live.mockImplementation(async (edition: WorkBuddyEdition) => ({
        edition,
        installed: true,
        running: edition === runningEdition,
        signedIn: true,
        recognized: true,
        imported: true,
      }));
      const { result } = setup();
      const runningIds =
        runningEdition === "cn"
          ? ["cn-current", "cn-other"]
          : ["global:current", "global:other"];
      await waitFor(() =>
        expect(result.current.state.runningAccountIds).toEqual(
          new Set(runningIds),
        ),
      );
      expect(result.current.state.currentAccountIds).toEqual(
        new Set(["cn-current", "global:current"]),
      );
      expect(mocks.live).toHaveBeenCalledWith("cn");
      expect(mocks.live).toHaveBeenCalledWith("global");

      const targetEdition = runningEdition === "cn" ? "global" : "cn";
      const accountId = targetEdition === "cn" ? "cn-other" : "global:other";
      const provider: Provider = {
        id: "official",
        name: "Target account",
        category: "official",
        settingsConfig: {},
        meta: {
          authBinding: {
            source: "managed_account",
            authProvider: "workbuddy_account",
            accountId,
          },
        },
      };
      await act(() => result.current.switchTo(provider));
      expect(mocks.switchAccount).toHaveBeenCalledWith(
        "workbuddy_account",
        accountId,
      );
      const options = mocks.success.mock.calls[0][1];
      await act(() => options.action.onClick());
      expect(mocks.open).toHaveBeenCalledWith(targetEdition);
    },
  );

  it("does not expose cached account or running state after the hook is disabled", async () => {
    mocks.live.mockResolvedValue({ running: true });
    const { result, rerender } = setup();
    await waitFor(() =>
      expect(result.current.state.runningAccountIds.size).toBe(4),
    );
    rerender({ enabled: false });
    expect(result.current.state.accountIds).toBeNull();
    expect(result.current.state.currentAccountIds.size).toBe(0);
    expect(result.current.state.runningAccountIds.size).toBe(0);
  });
});
