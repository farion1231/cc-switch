import type { ReactNode } from "react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { useSidebarStatus } from "@/hooks/useSidebarStatus";
import { APP_IDS } from "@/config/appSpecs";
import type { Settings } from "@/types";

const mocks = vi.hoisted(() => ({
  getSettings: vi.fn(),
  authGetStatus: vi.fn(),
  getAppMode: vi.fn(),
}));

vi.mock("@/lib/api/settings", () => ({
  settingsApi: {
    get: (...args: unknown[]) => mocks.getSettings(...args),
  },
}));

vi.mock("@/lib/api", () => ({
  settingsApi: {
    get: (...args: unknown[]) => mocks.getSettings(...args),
  },
}));

vi.mock("@/lib/api/auth", () => ({
  authGetStatus: (...args: unknown[]) => mocks.authGetStatus(...args),
}));

vi.mock("@/lib/api/proxy", () => ({
  proxyApi: {
    getAppMode: (...args: unknown[]) => mocks.getAppMode(...args),
  },
}));

vi.mock("@/lib/query/proxy", () => ({
  useProxyStatusQuery: () => ({ data: { running: false } }),
}));

vi.mock("@/lib/query/usage", () => ({
  useUsageSummary: () => ({ data: undefined }),
}));

vi.mock("@/lib/authBinding", () => ({
  canSwitchAgyAccount: () => true,
}));

function onlyVisibleApps(
  ...shown: (typeof APP_IDS)[number][]
): Settings["visibleApps"] {
  const shownSet = new Set(shown);
  return Object.fromEntries(
    APP_IDS.map((app) => [app, shownSet.has(app)]),
  ) as Settings["visibleApps"];
}

function createWrapper(
  settings: Settings,
  prefillCache?: Record<string, unknown>,
) {
  const queryClient = new QueryClient({
    defaultOptions: {
      queries: { retry: false },
    },
  });
  queryClient.setQueryData(["settings"], settings);
  if (prefillCache) {
    for (const [provider, status] of Object.entries(prefillCache)) {
      queryClient.setQueryData(["managed-auth-status", provider], status);
    }
  }
  mocks.getSettings.mockResolvedValue(settings);
  return {
    queryClient,
    wrapper: ({ children }: { children: ReactNode }) => (
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    ),
  };
}

describe("useSidebarStatus authNeedsAttention", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.getAppMode.mockResolvedValue({ mode: "direct" });
    mocks.authGetStatus.mockResolvedValue({ accounts: [] });
  });

  it("ignores expired accounts in hidden auth sections and skips polling them", async () => {
    const expiredStatus = {
      accounts: [{ id: "acc-1", requires_reauth: true }],
    };
    mocks.authGetStatus.mockImplementation(async (provider: string) =>
      provider === "github_copilot" ? expiredStatus : { accounts: [] },
    );

    const { wrapper } = createWrapper(
      {
        visibleApps: onlyVisibleApps("claude", "codex"),
        hiddenAuthSections: ["github_copilot"],
      } as Settings,
      // Even with a stale cached re-auth status, a hidden section must not light the dot.
      { github_copilot: expiredStatus },
    );

    const { result } = renderHook(() => useSidebarStatus(), { wrapper });

    await waitFor(() => {
      expect(mocks.authGetStatus).toHaveBeenCalledWith("codex_oauth");
      expect(mocks.authGetStatus).toHaveBeenCalledWith("xai_oauth");
    });
    expect(mocks.authGetStatus).not.toHaveBeenCalledWith("github_copilot");
    expect(result.current.authNeedsAttention).toBe(false);
  });

  it("lights the sidebar reminder when a visible auth section needs re-login", async () => {
    mocks.authGetStatus.mockImplementation(async (provider: string) =>
      provider === "github_copilot"
        ? { accounts: [{ id: "acc-1", reauth_required: true }] }
        : { accounts: [] },
    );

    const { wrapper } = createWrapper({
      visibleApps: onlyVisibleApps("claude", "codex"),
    } as Settings);

    const { result } = renderHook(() => useSidebarStatus(), { wrapper });

    await waitFor(() => {
      expect(result.current.authNeedsAttention).toBe(true);
    });
    expect(mocks.authGetStatus).toHaveBeenCalledWith("github_copilot");
  });

  it("does not light the reminder when all linked apps for a section are disabled", async () => {
    const expiredStatus = {
      accounts: [{ id: "acc-1", requires_reauth: true }],
    };
    const { wrapper } = createWrapper(
      {
        visibleApps: onlyVisibleApps("agy"),
      } as Settings,
      { github_copilot: expiredStatus, codex_oauth: expiredStatus },
    );

    const { result } = renderHook(() => useSidebarStatus(), { wrapper });

    expect(result.current.authNeedsAttention).toBe(false);
    expect(mocks.authGetStatus).not.toHaveBeenCalled();
  });
});
