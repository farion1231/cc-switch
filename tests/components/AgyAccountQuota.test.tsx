import type { ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import {
  act,
  fireEvent,
  render,
  renderHook,
  screen,
  waitFor,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createInstance } from "i18next";
import { I18nextProvider, initReactI18next } from "react-i18next";
import { beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { AgyAccountQuota } from "@/components/settings/auth/AccountQuota";
import AgyAccountQuotaFooter from "@/components/AgyAccountQuotaFooter";
import SubscriptionQuotaFooter from "@/components/SubscriptionQuotaFooter";
import { RefreshAllQuotaButton } from "@/components/settings/auth/RefreshAllQuotaButton";
import {
  agyAuthStatusQuery,
  invalidateAgyLoginCaches,
  syncAgyLoginOnWindowFocus,
  useAgyAccountQuota,
  useSubscriptionQuota,
} from "@/lib/query/subscription";
import type {
  AgyAccountQuota as AgyAccountQuotaResult,
  SubscriptionQuota,
} from "@/types/subscription";
import zh from "@/i18n/locales/zh.json";

const mocks = vi.hoisted(() => ({
  getQuota: vi.fn(),
  getAgyAccountQuota: vi.fn(),
  getAgyAccountLastQuota: vi.fn(),
  getSettings: vi.fn(),
  authGetStatus: vi.fn(),
  toastError: vi.fn(),
  toastInfo: vi.fn(),
  toastWarning: vi.fn(),
  toastSuccess: vi.fn(),
}));

vi.mock("@/lib/toast", () => ({
  toast: {
    error: mocks.toastError,
    info: mocks.toastInfo,
    warning: mocks.toastWarning,
    success: mocks.toastSuccess,
  },
}));

vi.mock("@/lib/api/subscription", () => ({
  subscriptionApi: {
    getQuota: mocks.getQuota,
    getAgyAccountQuota: mocks.getAgyAccountQuota,
    getAgyAccountLastQuota: mocks.getAgyAccountLastQuota,
  },
}));

vi.mock("@/lib/api/settings", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/api/settings")>()),
  settingsApi: { get: mocks.getSettings },
}));

vi.mock("@/lib/api", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/api")>()),
  authApi: {
    authGetStatus: mocks.authGetStatus,
  },
  settingsApi: { get: mocks.getSettings },
}));

const i18n = createInstance();
beforeAll(async () => {
  await i18n.use(initReactI18next).init({
    lng: "zh",
    resources: { zh: { translation: zh } },
    interpolation: { escapeValue: false },
  });
});

function makeQuota(
  overrides: Partial<SubscriptionQuota> = {},
): SubscriptionQuota {
  return {
    tool: "agy",
    credentialStatus: "valid",
    credentialMessage: null,
    success: true,
    tiers: [
      {
        name: "agy_gemini_five_hour",
        utilization: 30,
        resetsAt: null,
      },
    ],
    extraUsage: null,
    error: null,
    queriedAt: Date.now() - 2 * 60 * 60 * 1000,
    ...overrides,
  };
}

const NOT_FOUND_QUOTA: SubscriptionQuota = {
  tool: "agy",
  credentialStatus: "not_found",
  credentialMessage: null,
  success: false,
  tiers: [],
  extraUsage: null,
  error: null,
  queriedAt: null,
};

function newClient() {
  return new QueryClient({
    defaultOptions: {
      queries: { retry: false, retryDelay: 0 },
    },
  });
}

function wrapperFor(client: QueryClient) {
  return ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={client}>
      <I18nextProvider i18n={i18n}>{children}</I18nextProvider>
    </QueryClientProvider>
  );
}

describe("AgyAccountQuota", () => {
  beforeEach(() => {
    mocks.getQuota.mockReset();
    mocks.getAgyAccountQuota.mockReset();
    mocks.getAgyAccountLastQuota.mockReset().mockResolvedValue(null);
    mocks.getSettings.mockReset();
    mocks.authGetStatus.mockReset();
    mocks.toastError.mockReset();
    mocks.toastInfo.mockReset();
    mocks.toastWarning.mockReset();
    mocks.toastSuccess.mockReset();
  });

  it("shows stored local snapshot with a disabled refresh button for non-current accounts even in manual-only mode", async () => {
    const user = userEvent.setup();
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    mocks.getAgyAccountLastQuota.mockResolvedValue(makeQuota());

    render(
      <AgyAccountQuota accountId="b" login="b@example.com" isCurrent={false} />,
      { wrapper: wrapperFor(newClient()) },
    );

    expect(await screen.findByText("剩余 70%")).toBeInTheDocument();
    expect(screen.getByText("2 小时前")).toBeInTheDocument();
    expect(screen.queryByText(zh.quota.manualIdle)).not.toBeInTheDocument();
    expect(mocks.getAgyAccountLastQuota).toHaveBeenCalledWith("b");
    expect(mocks.getAgyAccountQuota).not.toHaveBeenCalled();

    const refreshButton = screen.getByRole("button", {
      name: "刷新 b@example.com 的额度",
    });
    expect(refreshButton).toHaveAttribute("aria-disabled", "true");

    await user.hover(refreshButton);
    const tips = await screen.findAllByText(
      zh.authCenter.agy.quotaRefreshDisabledHint,
    );
    expect(tips.length).toBeGreaterThan(0);

    await user.click(refreshButton);
    expect(mocks.getAgyAccountQuota).not.toHaveBeenCalled();
    expect(mocks.getAgyAccountLastQuota).toHaveBeenCalledTimes(1);
  });

  it("shows the switch-to-check hint without flickering when a non-current account has no local snapshot", async () => {
    const user = userEvent.setup();
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    mocks.getAgyAccountLastQuota.mockResolvedValue(null);

    render(
      <AgyAccountQuota accountId="b" login="b@example.com" isCurrent={false} />,
      { wrapper: wrapperFor(newClient()) },
    );

    expect(
      await screen.findByText(zh.authCenter.agy.quotaNotCurrent),
    ).toBeInTheDocument();
    expect(screen.queryByText(zh.quota.manualIdle)).not.toBeInTheDocument();
    expect(mocks.getAgyAccountLastQuota).toHaveBeenCalledWith("b");
    expect(mocks.getAgyAccountQuota).not.toHaveBeenCalled();

    const refreshButton = screen.getByRole("button", {
      name: "刷新 b@example.com 的额度",
    });
    expect(refreshButton).toHaveAttribute("aria-disabled", "true");

    // 重复点击置灰的刷新按钮不会卸载整列，也不会触发查询
    await user.click(refreshButton);
    await user.click(refreshButton);
    expect(
      screen.getByText(zh.authCenter.agy.quotaNotCurrent),
    ).toBeInTheDocument();
    expect(mocks.getAgyAccountQuota).not.toHaveBeenCalled();
  });

  it("shows stored local snapshot with a clickable refresh button for the current account in manual-only mode without calling agy", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    mocks.getAgyAccountLastQuota.mockResolvedValue(makeQuota());
    let resolveQuota!: (quota: AgyAccountQuotaResult) => void;
    mocks.getAgyAccountQuota.mockImplementation(
      () =>
        new Promise<AgyAccountQuotaResult>((resolve) => {
          resolveQuota = resolve;
        }),
    );

    const client = newClient();
    render(<AgyAccountQuota accountId="a" login="a@example.com" isCurrent />, {
      wrapper: wrapperFor(client),
    });

    expect(await screen.findByText("剩余 70%")).toBeInTheDocument();
    expect(screen.getByText("2 小时前")).toBeInTheDocument();
    expect(screen.queryByText(zh.quota.manualIdle)).not.toBeInTheDocument();
    expect(mocks.getAgyAccountLastQuota).toHaveBeenCalledWith("a");
    expect(mocks.getAgyAccountQuota).not.toHaveBeenCalled();

    const refreshButton = screen.getByRole("button", {
      name: "刷新 a@example.com 的额度",
    });
    expect(refreshButton).toHaveAttribute("aria-disabled", "false");

    // 点击手动刷新期间保留旧快照占位并转圈，不闪回「正在查询额度…」
    fireEvent.click(refreshButton);
    await waitFor(() =>
      expect(refreshButton).toHaveAttribute("aria-busy", "true"),
    );
    expect(screen.getByText("剩余 70%")).toBeInTheDocument();
    expect(
      screen.queryByText(zh.authCenter.quota.loading),
    ).not.toBeInTheDocument();
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledWith("a", true);

    const freshQuota = makeQuota({
      tiers: [
        { name: "agy_gemini_five_hour", utilization: 10, resetsAt: null },
      ],
      queriedAt: Date.now(),
    });
    resolveQuota(freshQuota);
    expect(await screen.findByText("剩余 90%")).toBeInTheDocument();
    expect(client.getQueryData(["agy_oauth", "last_quota", "a"])).toEqual(
      freshQuota,
    );
    expect(mocks.toastError).not.toHaveBeenCalled();
  });

  it("falls back to manual-idle when the current account has no stored local snapshot in manual-only mode", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    mocks.getAgyAccountLastQuota.mockResolvedValue(null);
    mocks.getAgyAccountQuota.mockResolvedValue(
      makeQuota({
        tiers: [
          { name: "agy_gemini_five_hour", utilization: 10, resetsAt: null },
        ],
      }),
    );

    render(<AgyAccountQuota accountId="a" login="a@example.com" isCurrent />, {
      wrapper: wrapperFor(newClient()),
    });

    expect(await screen.findByText(zh.quota.manualIdle)).toBeInTheDocument();
    expect(mocks.getAgyAccountLastQuota).toHaveBeenCalledWith("a");
    expect(mocks.getAgyAccountQuota).not.toHaveBeenCalled();

    const refreshButton = screen.getByRole("button", {
      name: "刷新 a@example.com 的额度",
    });
    expect(refreshButton).toHaveAttribute("aria-disabled", "false");

    fireEvent.click(refreshButton);
    expect(await screen.findByText("剩余 90%")).toBeInTheDocument();
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledWith("a", true);
  });

  it("recovers to manual-idle instead of hiding the column when a newly current account had cached not_found", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    mocks.authGetStatus.mockResolvedValue({
      provider: "agy_oauth",
      authenticated: true,
      default_account_id: "b",
      accounts: [],
    });
    let resolveQuota!: (quota: SubscriptionQuota) => void;
    mocks.getAgyAccountQuota.mockImplementation(
      () =>
        new Promise<SubscriptionQuota>((resolve) => {
          resolveQuota = resolve;
        }),
    );

    const client = newClient();
    // 模拟之前作为非当前号（例如供应商卡片）在共享缓存里留下 not_found
    client.setQueryData(["agy_oauth", "quota", "b"], NOT_FOUND_QUOTA);
    await invalidateAgyLoginCaches(client);

    render(<AgyAccountQuota accountId="b" login="b@example.com" isCurrent />, {
      wrapper: wrapperFor(client),
    });

    expect(await screen.findByText(zh.quota.manualIdle)).toBeInTheDocument();
    const refreshButton = screen.getByRole("button", {
      name: "刷新 b@example.com 的额度",
    });
    expect(refreshButton).toHaveAttribute("aria-disabled", "false");

    // 点击手动刷新期间显示「正在查询额度…」+ 转圈，不卸载闪烁
    fireEvent.click(refreshButton);
    await waitFor(() =>
      expect(refreshButton).toHaveAttribute("aria-busy", "true"),
    );
    expect(screen.getByText(zh.authCenter.quota.loading)).toBeInTheDocument();

    resolveQuota(
      makeQuota({
        tiers: [
          { name: "agy_gemini_five_hour", utilization: 20, resetsAt: null },
        ],
      }),
    );
    expect(await screen.findByText("剩余 80%")).toBeInTheDocument();
  });

  it("refetches a mounted auto-mode observer with cached not_found instead of detaching it when switching accounts", async () => {
    mocks.getSettings.mockResolvedValue({});
    let switched = false;
    let resolveNextQuota!: (quota: SubscriptionQuota) => void;
    mocks.getAgyAccountQuota.mockImplementation((id: string) => {
      if (switched && id === "b") {
        return new Promise<SubscriptionQuota>((resolve) => {
          resolveNextQuota = resolve;
        });
      }
      return Promise.resolve(NOT_FOUND_QUOTA);
    });
    mocks.authGetStatus
      .mockResolvedValueOnce({
        provider: "agy_oauth",
        authenticated: true,
        default_account_id: "a",
        accounts: [],
      })
      .mockResolvedValueOnce({
        provider: "agy_oauth",
        authenticated: true,
        default_account_id: "b",
        accounts: [],
      });

    function BoundCardObservers() {
      useQuery(agyAuthStatusQuery);
      const b = useAgyAccountQuota("b");
      const c = useAgyAccountQuota("c");
      return (
        <div>
          <span>
            {b.isFetching
              ? "refetching-b"
              : b.data?.success
                ? "loaded-b"
                : `b:${b.data?.credentialStatus ?? "empty"}`}
          </span>
          <span>
            {c.isFetching
              ? "refetching-c"
              : c.data?.success
                ? "loaded-c"
                : `c:${c.data?.credentialStatus ?? "empty"}`}
          </span>
        </div>
      );
    }

    const client = newClient();
    render(<BoundCardObservers />, { wrapper: wrapperFor(client) });

    expect(await screen.findByText("b:not_found")).toBeInTheDocument();
    expect(await screen.findByText("c:not_found")).toBeInTheDocument();
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(2);
    mocks.getAgyAccountQuota.mockClear();
    switched = true;

    let pendingInvalidation!: Promise<void>;
    act(() => {
      pendingInvalidation = invalidateAgyLoginCaches(client);
    });

    await waitFor(() =>
      expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(1),
    );
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledWith("b", false);
    expect(screen.getByText("refetching-b")).toBeInTheDocument();
    expect(screen.getByText("c:empty")).toBeInTheDocument();

    await act(async () => {
      resolveNextQuota(
        makeQuota({
          tiers: [
            { name: "agy_gemini_five_hour", utilization: 25, resetsAt: null },
          ],
        }),
      );
      await pendingInvalidation;
    });
    expect(await screen.findByText("loaded-b")).toBeInTheDocument();
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(1);
  });

  it("shows loading state instead of hiding the column in auto mode while refetching after cached not_found is reset", async () => {
    mocks.getSettings.mockResolvedValue({});
    mocks.authGetStatus.mockResolvedValue({
      provider: "agy_oauth",
      authenticated: true,
      default_account_id: "b",
      accounts: [],
    });
    let resolveQuota!: (quota: SubscriptionQuota) => void;
    mocks.getAgyAccountQuota.mockImplementation(
      () =>
        new Promise<SubscriptionQuota>((resolve) => {
          resolveQuota = resolve;
        }),
    );

    const client = newClient();
    client.setQueryData(["agy_oauth", "quota", "b"], NOT_FOUND_QUOTA);
    await invalidateAgyLoginCaches(client);

    render(<AgyAccountQuota accountId="b" login="b@example.com" isCurrent />, {
      wrapper: wrapperFor(client),
    });

    expect(
      await screen.findByText(zh.authCenter.quota.loading),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "刷新 b@example.com 的额度" }),
    ).toHaveAttribute("aria-busy", "true");

    resolveQuota(
      makeQuota({
        tiers: [
          { name: "agy_gemini_five_hour", utilization: 25, resetsAt: null },
        ],
      }),
    );
    expect(await screen.findByText("剩余 75%")).toBeInTheDocument();
  });

  it("does not redundantly re-query the displaced account when switching in auto mode", async () => {
    mocks.getSettings.mockResolvedValue({});
    mocks.getAgyAccountLastQuota.mockResolvedValue(null);
    mocks.getAgyAccountQuota.mockImplementation(async (id: string) =>
      makeQuota({
        tiers: [
          {
            name: "agy_gemini_five_hour",
            utilization: id === "a" ? 10 : 40,
            resetsAt: null,
          },
        ],
      }),
    );
    mocks.authGetStatus
      .mockResolvedValueOnce({
        provider: "agy_oauth",
        authenticated: true,
        default_account_id: "a",
        accounts: [],
      })
      .mockResolvedValueOnce({
        provider: "agy_oauth",
        authenticated: true,
        default_account_id: "b",
        accounts: [],
      });

    function TwoAccounts() {
      const { data } = useQuery(agyAuthStatusQuery);
      if (!data) return null;
      return (
        <>
          <AgyAccountQuota
            accountId="a"
            login="a@example.com"
            isCurrent={data.default_account_id === "a"}
          />
          <AgyAccountQuota
            accountId="b"
            login="b@example.com"
            isCurrent={data.default_account_id === "b"}
          />
        </>
      );
    }

    const client = newClient();
    render(<TwoAccounts />, { wrapper: wrapperFor(client) });

    expect(await screen.findByText("剩余 90%")).toBeInTheDocument();
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(1);
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledWith("a", false);

    mocks.getAgyAccountQuota.mockClear();

    await act(async () => {
      await invalidateAgyLoginCaches(client);
    });

    expect(await screen.findByText("剩余 60%")).toBeInTheDocument();
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(1);
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledWith("b", false);
  });

  it("renders expired non-current snapshots truthfully without rewriting percentages or showing past countdowns", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    mocks.getAgyAccountLastQuota.mockResolvedValue(
      makeQuota({
        tiers: [
          {
            name: "agy_gemini_five_hour",
            utilization: 85,
            resetsAt: new Date(Date.now() - 3 * 60 * 60 * 1000).toISOString(),
          },
        ],
        queriedAt: Date.now() - 6 * 60 * 60 * 1000,
      }),
    );

    render(
      <AgyAccountQuota accountId="b" login="b@example.com" isCurrent={false} />,
      { wrapper: wrapperFor(newClient()) },
    );

    expect(
      await screen.findByRole("meter", { name: "Gemini 5 小时: 剩余 15%" }),
    ).toBeInTheDocument();
    expect(screen.getByText("6 小时前")).toBeInTheDocument();
    expect(screen.queryByText(/后重置/)).not.toBeInTheDocument();
  });

  it("surfaces refetch errors instead of falling back to manual-idle when cached not_found fails to refresh", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    mocks.authGetStatus.mockResolvedValue({
      provider: "agy_oauth",
      authenticated: true,
      default_account_id: "b",
      accounts: [],
    });
    mocks.getAgyAccountQuota.mockRejectedValue(
      new Error("Antigravity quota query timed out"),
    );

    const client = newClient();
    client.setQueryData(["agy_oauth", "quota", "b"], NOT_FOUND_QUOTA);
    await invalidateAgyLoginCaches(client);

    render(<AgyAccountQuota accountId="b" login="b@example.com" isCurrent />, {
      wrapper: wrapperFor(client),
    });

    expect(await screen.findByText(zh.quota.manualIdle)).toBeInTheDocument();
    fireEvent.click(
      screen.getByRole("button", { name: "刷新 b@example.com 的额度" }),
    );

    expect(
      await screen.findByText("Antigravity quota query timed out"),
    ).toBeInTheDocument();
    expect(screen.getByText(zh.quota.failed)).toBeInTheDocument();
    expect(mocks.toastError).not.toHaveBeenCalled();
  });

  it("resets cached not_found without removing the query and refreshes auth status before quota queries in invalidateAgyLoginCaches", async () => {
    const order: string[] = [];
    const client = newClient();
    client.setQueryData(["agy_oauth", "quota", "a"], makeQuota());
    client.setQueryData(["agy_oauth", "quota", "b"], NOT_FOUND_QUOTA);
    client.setQueryData(["agy_oauth", "last_quota", "a"], null);
    client.setQueryData(agyAuthStatusQuery.queryKey, {
      provider: "agy_oauth",
      authenticated: true,
      default_account_id: "a",
      accounts: [],
    });
    const unsubscribe = client.getQueryCache().subscribe((event) => {
      if (event.type === "updated" && event.action.type === "invalidate") {
        order.push(event.query.queryKey.join(":"));
      }
    });

    await invalidateAgyLoginCaches(client);
    unsubscribe();

    expect(client.getQueryData(["agy_oauth", "quota", "b"])).toBeUndefined();
    expect(
      client.getQueryCache().find({ queryKey: ["agy_oauth", "quota", "b"] }),
    ).toBeDefined();
    expect(client.getQueryData(["agy_oauth", "quota", "a"])).toBeDefined();
    expect(
      client.getQueryState(["agy_oauth", "last_quota", "a"])?.isInvalidated,
    ).toBe(true);
    expect(
      client.getQueryState(agyAuthStatusQuery.queryKey)?.isInvalidated,
    ).toBe(true);
    expect(order.indexOf("managed-auth-status:agy_oauth")).toBeLessThan(
      order.indexOf("agy_oauth:quota:a"),
    );
  });

  it("falls back to the switch-to-check hint when a stored non-current snapshot is unsuccessful", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    mocks.getAgyAccountLastQuota.mockResolvedValue({
      ...NOT_FOUND_QUOTA,
      credentialStatus: "valid",
      error: "stale failure",
    });

    render(
      <AgyAccountQuota accountId="b" login="b@example.com" isCurrent={false} />,
      { wrapper: wrapperFor(newClient()) },
    );

    expect(
      await screen.findByText(zh.authCenter.agy.quotaNotCurrent),
    ).toBeInTheDocument();
    expect(screen.queryByText("stale failure")).not.toBeInTheDocument();
  });

  it("switches cleanly from live current row to local snapshot row when another account becomes current", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    const snapshot = makeQuota({
      tiers: [
        { name: "agy_gemini_five_hour", utilization: 15, resetsAt: null },
      ],
    });
    mocks.getAgyAccountQuota.mockResolvedValue(snapshot);
    mocks.getAgyAccountLastQuota
      .mockResolvedValueOnce(null)
      .mockResolvedValueOnce(snapshot);

    const client = newClient();
    const { rerender } = render(
      <AgyAccountQuota accountId="a" login="a@example.com" isCurrent />,
      { wrapper: wrapperFor(client) },
    );

    expect(await screen.findByText(zh.quota.manualIdle)).toBeInTheDocument();
    fireEvent.click(
      screen.getByRole("button", { name: "刷新 a@example.com 的额度" }),
    );
    expect(await screen.findByText("剩余 85%")).toBeInTheDocument();

    rerender(
      <AgyAccountQuota accountId="a" login="a@example.com" isCurrent={false} />,
    );

    expect(await screen.findByText("剩余 85%")).toBeInTheDocument();
    expect(mocks.getAgyAccountLastQuota).toHaveBeenCalledWith("a");
    expect(
      screen.getByRole("button", { name: "刷新 a@example.com 的额度" }),
    ).toHaveAttribute("aria-disabled", "true");
  });

  it("makes Refresh all skip non-current Antigravity accounts", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    mocks.getAgyAccountLastQuota.mockResolvedValue(null);
    mocks.getAgyAccountQuota.mockResolvedValue(
      makeQuota({
        tiers: [
          { name: "agy_gemini_five_hour", utilization: 40, resetsAt: null },
        ],
      }),
    );

    const client = newClient();
    client.setQueryData(agyAuthStatusQuery.queryKey, {
      provider: "agy_oauth",
      authenticated: true,
      default_account_id: "a",
      accounts: [],
    });

    render(
      <>
        <AgyAccountQuota accountId="a" login="a@example.com" isCurrent />
        <AgyAccountQuota
          accountId="b"
          login="b@example.com"
          isCurrent={false}
        />
        <RefreshAllQuotaButton />
      </>,
      { wrapper: wrapperFor(client) },
    );

    expect(await screen.findByText(zh.quota.manualIdle)).toBeInTheDocument();
    expect(
      await screen.findByText(zh.authCenter.agy.quotaNotCurrent),
    ).toBeInTheDocument();

    fireEvent.click(
      screen.getByRole("button", { name: zh.authCenter.quota.refreshAll }),
    );

    expect(await screen.findByText("剩余 60%")).toBeInTheDocument();
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(1);
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledWith("a", true);
  });

  it("also skips directly observed non-current agy_oauth quota queries during Refresh all", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    mocks.getAgyAccountQuota.mockResolvedValue(makeQuota());

    const client = newClient();
    client.setQueryData(agyAuthStatusQuery.queryKey, {
      provider: "agy_oauth",
      authenticated: true,
      default_account_id: "a",
      accounts: [],
    });

    function DirectObservers() {
      const a = useAgyAccountQuota("a");
      const b = useAgyAccountQuota("b");
      return (
        <span>
          {a.data?.success ? "a-loaded" : "a-idle"}/
          {b.data?.success ? "b-loaded" : "b-idle"}
        </span>
      );
    }

    render(
      <>
        <DirectObservers />
        <RefreshAllQuotaButton />
      </>,
      { wrapper: wrapperFor(client) },
    );

    expect(await screen.findByText("a-idle/b-idle")).toBeInTheDocument();

    fireEvent.click(
      screen.getByRole("button", { name: zh.authCenter.quota.refreshAll }),
    );

    expect(await screen.findByText("a-loaded/b-idle")).toBeInTheDocument();
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(1);
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledWith("a", true);
  });

  it("shows failed state with retry button for current account not_found and recovers with force refresh", async () => {
    mocks.getSettings.mockResolvedValue({});
    let resolveRetry!: (quota: SubscriptionQuota) => void;
    mocks.getAgyAccountQuota
      .mockResolvedValueOnce(NOT_FOUND_QUOTA)
      .mockImplementationOnce(
        () =>
          new Promise<SubscriptionQuota>((resolve) => {
            resolveRetry = resolve;
          }),
      );

    render(<AgyAccountQuota accountId="a" login="a@example.com" isCurrent />, {
      wrapper: wrapperFor(newClient()),
    });

    expect(
      await screen.findByText(zh.authCenter.agy.quotaNotFound),
    ).toBeInTheDocument();
    expect(screen.getByText(zh.quota.failed)).toBeInTheDocument();
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledWith("a", false);

    const refreshButton = screen.getByRole("button", {
      name: "刷新 a@example.com 的额度",
    });
    expect(refreshButton).toHaveAttribute("aria-disabled", "false");

    fireEvent.click(refreshButton);
    await waitFor(() =>
      expect(refreshButton).toHaveAttribute("aria-busy", "true"),
    );
    expect(screen.getByText(zh.authCenter.quota.loading)).toBeInTheDocument();
    expect(mocks.getAgyAccountQuota).toHaveBeenNthCalledWith(2, "a", true);

    resolveRetry(
      makeQuota({
        tiers: [
          { name: "agy_gemini_five_hour", utilization: 25, resetsAt: null },
        ],
      }),
    );
    expect(await screen.findByText("剩余 75%")).toBeInTheDocument();
  });

  it("passes force=false on automatic queries and force=true only on manual refetch", async () => {
    mocks.getSettings.mockResolvedValue({});
    mocks.getAgyAccountQuota.mockResolvedValue(makeQuota());

    let latestRefetch!: () => Promise<unknown>;
    function Observer() {
      const q = useAgyAccountQuota("a");
      latestRefetch = q.refetch;
      return <span>{q.data?.success ? "ok" : "idle"}</span>;
    }

    const client = newClient();
    render(<Observer />, { wrapper: wrapperFor(client) });

    expect(await screen.findByText("ok")).toBeInTheDocument();
    expect(mocks.getAgyAccountQuota).toHaveBeenNthCalledWith(1, "a", false);

    await act(async () => {
      await latestRefetch();
    });
    expect(mocks.getAgyAccountQuota).toHaveBeenNthCalledWith(2, "a", true);

    await act(async () => {
      await client.invalidateQueries({ queryKey: ["agy_oauth", "quota", "a"] });
    });
    await waitFor(() =>
      expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(3),
    );
    expect(mocks.getAgyAccountQuota).toHaveBeenNthCalledWith(3, "a", false);
  });

  it("syncs AgyAccountQuotaFooter auth status and quota on window focus", async () => {
    mocks.getSettings.mockResolvedValue({});
    mocks.authGetStatus
      .mockResolvedValueOnce({
        provider: "agy_oauth",
        authenticated: true,
        default_account_id: "a",
        accounts: [],
      })
      .mockResolvedValueOnce({
        provider: "agy_oauth",
        authenticated: true,
        default_account_id: "b",
        accounts: [],
      });
    mocks.getAgyAccountQuota.mockResolvedValueOnce(
      makeQuota({
        tiers: [
          { name: "agy_gemini_five_hour", utilization: 20, resetsAt: null },
        ],
      }),
    );

    const client = newClient();
    render(<AgyAccountQuotaFooter accountId="b" isCurrent />, {
      wrapper: wrapperFor(client),
    });

    await waitFor(() =>
      expect(mocks.authGetStatus).toHaveBeenCalledWith("agy_oauth"),
    );
    expect(
      await screen.findByText(zh.authCenter.agy.quotaNotCurrent),
    ).toBeInTheDocument();
    // 非当前号只读本地快照，不发 agy_account_quota
    expect(mocks.getAgyAccountQuota).not.toHaveBeenCalled();

    act(() => {
      window.dispatchEvent(new Event("focus"));
    });

    expect(await screen.findByText("剩余 80%")).toBeInTheDocument();
    expect(mocks.authGetStatus).toHaveBeenCalledTimes(2);
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(1);
    expect(mocks.getAgyAccountQuota).toHaveBeenLastCalledWith("b", false);
  });

  it("deduplicates concurrent window-focus sync across multiple AgyAccountQuotaFooter cards", async () => {
    mocks.getSettings.mockResolvedValue({});
    mocks.authGetStatus
      .mockResolvedValueOnce({
        provider: "agy_oauth",
        authenticated: true,
        default_account_id: "a",
        accounts: [],
      })
      .mockResolvedValueOnce({
        provider: "agy_oauth",
        authenticated: true,
        default_account_id: "b",
        accounts: [],
      });

    let resolveQuotaB!: (quota: AgyAccountQuotaResult) => void;
    mocks.getAgyAccountQuota.mockImplementation((id: string) => {
      if (id === "a") {
        return Promise.resolve(
          makeQuota({
            tiers: [
              { name: "agy_gemini_five_hour", utilization: 10, resetsAt: null },
            ],
          }),
        );
      }
      return new Promise<AgyAccountQuotaResult>((resolve) => {
        resolveQuotaB = resolve;
      });
    });

    const cachedSnapshotB = makeQuota({
      tiers: [
        { name: "agy_gemini_five_hour", utilization: 50, resetsAt: null },
      ],
    });
    mocks.getAgyAccountLastQuota.mockImplementation(async (id: string) =>
      id === "b" ? cachedSnapshotB : null,
    );

    const client = newClient();
    // 目标账号 b 预先有本地快照和历史 live 缓存，确保切到 b 后只触发一次去重重查
    client.setQueryData(["agy_oauth", "last_quota", "b"], cachedSnapshotB);
    client.setQueryData(["agy_oauth", "quota", "b"], cachedSnapshotB);

    render(
      <>
        <AgyAccountQuotaFooter accountId="a" isCurrent />
        <AgyAccountQuotaFooter accountId="b" isCurrent={false} />
      </>,
      { wrapper: wrapperFor(client) },
    );

    expect(await screen.findByText("剩余 90%")).toBeInTheDocument();
    expect(screen.getByText("剩余 50%")).toBeInTheDocument();
    await waitFor(() => expect(mocks.authGetStatus).toHaveBeenCalledTimes(1));
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(1);

    mocks.authGetStatus.mockClear();
    mocks.getAgyAccountQuota.mockClear();

    act(() => {
      window.dispatchEvent(new Event("focus"));
    });

    await waitFor(() =>
      expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(1),
    );
    expect(mocks.authGetStatus).toHaveBeenCalledTimes(1);
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledWith("b", false);

    // 等待一轮微任务后再校验，确保没有被 cancelRefetch 取消重发第二次查询
    await act(async () => {
      await Promise.resolve();
    });
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(1);

    await act(async () => {
      resolveQuotaB(
        makeQuota({
          tiers: [
            { name: "agy_gemini_five_hour", utilization: 20, resetsAt: null },
          ],
        }),
      );
    });

    expect(await screen.findByText("剩余 80%")).toBeInTheDocument();
    expect(mocks.authGetStatus).toHaveBeenCalledTimes(1);
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(1);
  });

  it("releases the focus-sync lock once auth_status completes so a later focus during a slow quota fetch is not swallowed", async () => {
    mocks.getSettings.mockResolvedValue({});
    mocks.authGetStatus
      .mockResolvedValueOnce({
        provider: "agy_oauth",
        authenticated: true,
        default_account_id: "a",
        accounts: [],
      })
      .mockResolvedValueOnce({
        provider: "agy_oauth",
        authenticated: true,
        default_account_id: "b",
        accounts: [],
      })
      .mockResolvedValueOnce({
        provider: "agy_oauth",
        authenticated: true,
        default_account_id: "c",
        accounts: [],
      });

    let resolveQuotaB!: (quota: AgyAccountQuotaResult) => void;
    mocks.getAgyAccountQuota.mockImplementation((id: string) => {
      if (id === "b") {
        return new Promise<AgyAccountQuotaResult>((resolve) => {
          resolveQuotaB = resolve;
        });
      }
      return Promise.resolve(
        makeQuota({
          tiers: [
            { name: "agy_gemini_five_hour", utilization: 10, resetsAt: null },
          ],
        }),
      );
    });

    const client = newClient();
    client.setQueryData(
      ["agy_oauth", "quota", "b"],
      makeQuota({
        tiers: [
          { name: "agy_gemini_five_hour", utilization: 50, resetsAt: null },
        ],
      }),
    );
    client.setQueryData(
      ["agy_oauth", "quota", "c"],
      makeQuota({
        tiers: [
          { name: "agy_gemini_five_hour", utilization: 60, resetsAt: null },
        ],
      }),
    );

    function Observers() {
      useQuery(agyAuthStatusQuery);
      const b = useAgyAccountQuota("b");
      const c = useAgyAccountQuota("c");
      return (
        <span>
          {b.data?.tiers[0]?.utilization ?? "none"}/
          {c.data?.tiers[0]?.utilization ?? "none"}
        </span>
      );
    }

    render(<Observers />, { wrapper: wrapperFor(client) });
    expect(await screen.findByText("50/60")).toBeInTheDocument();
    await waitFor(() => expect(mocks.authGetStatus).toHaveBeenCalledTimes(1));
    mocks.authGetStatus.mockClear();

    let focusOneA!: Promise<void>;
    let focusOneB!: Promise<void>;
    act(() => {
      focusOneA = syncAgyLoginOnWindowFocus(client);
      focusOneB = syncAgyLoginOnWindowFocus(client);
    });

    await waitFor(() =>
      expect(mocks.getAgyAccountQuota).toHaveBeenCalledWith("b", false),
    );
    expect(mocks.authGetStatus).toHaveBeenCalledTimes(1);
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(1);

    // 首次聚焦的 b 额度查询仍在挂起期间，再次聚焦（外部已切到 c）不能被吞掉
    await act(async () => {
      await syncAgyLoginOnWindowFocus(client);
    });

    expect(mocks.authGetStatus).toHaveBeenCalledTimes(2);
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(2);
    expect(mocks.getAgyAccountQuota).toHaveBeenLastCalledWith("c", false);
    expect(await screen.findByText("50/10")).toBeInTheDocument();

    await act(async () => {
      resolveQuotaB(
        makeQuota({
          tiers: [
            { name: "agy_gemini_five_hour", utilization: 25, resetsAt: null },
          ],
        }),
      );
      await Promise.all([focusOneA, focusOneB]);
    });
    expect(await screen.findByText("25/10")).toBeInTheDocument();
  });

  it("shows muted gateway note with disabled refresh when Enterprise Gateway is in use without a snapshot", async () => {
    mocks.getSettings.mockResolvedValue({});
    mocks.getAgyAccountLastQuota.mockResolvedValue(null);
    mocks.getAgyAccountQuota.mockResolvedValue({
      ...NOT_FOUND_QUOTA,
      gatewayInUse: true,
    });

    // 1. 已知 gatewayInUse=true 时直接纯本地展示灰字占位，不调 agy_account_quota
    const direct = render(
      <AgyAccountQuota
        accountId="a"
        login="a@example.com"
        isCurrent
        gatewayInUse
      />,
      { wrapper: wrapperFor(newClient()) },
    );
    expect(
      await screen.findByText(zh.authCenter.agy.quotaGatewayInUse),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "刷新 a@example.com 的额度" }),
    ).toHaveAttribute("aria-disabled", "true");
    expect(mocks.getAgyAccountQuota).not.toHaveBeenCalled();
    direct.unmount();

    // 2. 竞态下后端返回 gatewayInUse: true 时同样切到灰字占位与禁用 ↻，不报 not_found
    render(<AgyAccountQuota accountId="a" login="a@example.com" isCurrent />, {
      wrapper: wrapperFor(newClient()),
    });

    await waitFor(() =>
      expect(mocks.getAgyAccountQuota).toHaveBeenCalledWith("a", false),
    );
    expect(
      await screen.findByText(zh.authCenter.agy.quotaGatewayInUse),
    ).toBeInTheDocument();
    expect(
      screen.queryByText(zh.authCenter.agy.quotaNotFound),
    ).not.toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "刷新 a@example.com 的额度" }),
    ).toHaveAttribute("aria-disabled", "true");
  });

  it("still shows stored snapshot with disabled refresh when Enterprise Gateway is in use", async () => {
    mocks.getSettings.mockResolvedValue({});
    mocks.getAgyAccountLastQuota.mockResolvedValue(makeQuota());

    render(
      <AgyAccountQuota
        accountId="a"
        login="a@example.com"
        isCurrent
        gatewayInUse
      />,
      { wrapper: wrapperFor(newClient()) },
    );

    expect(await screen.findByText("剩余 70%")).toBeInTheDocument();
    expect(
      screen.queryByText(zh.authCenter.agy.quotaNotFound),
    ).not.toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "刷新 a@example.com 的额度" }),
    ).toHaveAttribute("aria-disabled", "true");
    expect(mocks.getAgyAccountQuota).not.toHaveBeenCalled();
  });

  it("disables refresh without 5s toast when Enterprise Gateway race returns snapshot on manual click", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    mocks.getAgyAccountLastQuota.mockResolvedValue(makeQuota());
    mocks.getAgyAccountQuota.mockResolvedValue({
      ...makeQuota(),
      gatewayInUse: true,
    });

    render(<AgyAccountQuota accountId="a" login="a@example.com" isCurrent />, {
      wrapper: wrapperFor(newClient()),
    });

    expect(await screen.findByText("剩余 70%")).toBeInTheDocument();
    const refreshBtn = screen.getByRole("button", {
      name: "刷新 a@example.com 的额度",
    });
    fireEvent.click(refreshBtn);
    await waitFor(() =>
      expect(refreshBtn).toHaveAttribute("aria-disabled", "true"),
    );
    expect(mocks.toastInfo).not.toHaveBeenCalled();
    expect(mocks.toastError).not.toHaveBeenCalled();
    expect(screen.getByText("剩余 70%")).toBeInTheDocument();
  });

  it("shows stored local snapshot as a placeholder while auto-refreshing the current account in auto mode", async () => {
    mocks.getSettings.mockResolvedValue({});
    mocks.getAgyAccountLastQuota.mockResolvedValue(makeQuota());
    let resolveQuota!: (quota: AgyAccountQuotaResult) => void;
    mocks.getAgyAccountQuota.mockImplementation(
      () =>
        new Promise<AgyAccountQuotaResult>((resolve) => {
          resolveQuota = resolve;
        }),
    );

    const client = newClient();
    render(<AgyAccountQuota accountId="a" login="a@example.com" isCurrent />, {
      wrapper: wrapperFor(client),
    });

    expect(await screen.findByText("剩余 70%")).toBeInTheDocument();
    expect(screen.getByText("2 小时前")).toBeInTheDocument();
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "刷新 a@example.com 的额度" }),
      ).toHaveAttribute("aria-busy", "true"),
    );
    expect(
      screen.queryByText(zh.authCenter.quota.loading),
    ).not.toBeInTheDocument();
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledWith("a", false);

    const freshQuota = makeQuota({
      tiers: [
        { name: "agy_gemini_five_hour", utilization: 20, resetsAt: null },
      ],
      queriedAt: Date.now(),
    });
    resolveQuota({ ...freshQuota, gatewayInUse: false });

    expect(await screen.findByText("剩余 80%")).toBeInTheDocument();
    // 写回 last_quota 缓存时去掉 gatewayInUse，仅保留纯 SubscriptionQuota 快照
    expect(client.getQueryData(["agy_oauth", "last_quota", "a"])).toEqual(
      freshQuota,
    );
    expect(mocks.toastError).not.toHaveBeenCalled();
  });

  it("keeps stored local snapshot without toast when an automatic refresh fails or returns not_found", async () => {
    mocks.getSettings.mockResolvedValue({});
    mocks.getAgyAccountLastQuota.mockResolvedValue(makeQuota());
    mocks.getAgyAccountQuota.mockResolvedValue(NOT_FOUND_QUOTA);

    const { unmount } = render(
      <AgyAccountQuota accountId="a" login="a@example.com" isCurrent />,
      { wrapper: wrapperFor(newClient()) },
    );

    await waitFor(() =>
      expect(mocks.getAgyAccountQuota).toHaveBeenCalledWith("a", false),
    );
    expect(await screen.findByText("剩余 70%")).toBeInTheDocument();
    expect(screen.getByText("2 小时前")).toBeInTheDocument();
    expect(screen.queryByText(zh.quota.failed)).not.toBeInTheDocument();
    expect(
      screen.queryByText(zh.authCenter.agy.quotaNotFound),
    ).not.toBeInTheDocument();
    expect(mocks.toastError).not.toHaveBeenCalled();
    unmount();

    mocks.getAgyAccountQuota.mockRejectedValue(
      new Error("Antigravity quota query timed out"),
    );
    render(<AgyAccountQuota accountId="a" login="a@example.com" isCurrent />, {
      wrapper: wrapperFor(newClient()),
    });

    await waitFor(() =>
      expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(2),
    );
    expect(await screen.findByText("剩余 70%")).toBeInTheDocument();
    expect(screen.getByText("2 小时前")).toBeInTheDocument();
    expect(screen.queryByText(zh.quota.failed)).not.toBeInTheDocument();
    expect(mocks.toastError).not.toHaveBeenCalled();
  });

  it("keeps stored local snapshot and toasts the failure reason when manual refresh fails, times out, or returns not_found", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    mocks.getAgyAccountLastQuota.mockResolvedValue(makeQuota());
    mocks.getAgyAccountQuota
      .mockRejectedValueOnce(new Error("Antigravity quota query timed out"))
      .mockResolvedValueOnce(NOT_FOUND_QUOTA)
      .mockResolvedValueOnce({
        ...makeQuota(),
        credentialStatus: "expired",
        success: false,
        tiers: [],
        error: "Sign in with Antigravity before checking quota.",
        queriedAt: null,
      });

    render(<AgyAccountQuota accountId="a" login="a@example.com" isCurrent />, {
      wrapper: wrapperFor(newClient()),
    });

    expect(await screen.findByText("剩余 70%")).toBeInTheDocument();
    expect(screen.getByText("2 小时前")).toBeInTheDocument();

    const refreshButton = screen.getByRole("button", {
      name: "刷新 a@example.com 的额度",
    });

    // 1. 传输/超时 reject
    fireEvent.click(refreshButton);
    await waitFor(() =>
      expect(mocks.toastError).toHaveBeenCalledWith(zh.quota.failed, {
        description: "Antigravity quota query timed out",
      }),
    );
    expect(screen.getByText("剩余 70%")).toBeInTheDocument();
    expect(screen.getByText("2 小时前")).toBeInTheDocument();
    expect(screen.queryByText(zh.quota.failed)).not.toBeInTheDocument();

    // 2. 返回 not_found
    mocks.toastError.mockClear();
    fireEvent.click(refreshButton);
    await waitFor(() =>
      expect(mocks.toastError).toHaveBeenCalledWith(zh.quota.failed, {
        description: zh.authCenter.agy.quotaNotFound,
      }),
    );
    expect(screen.getByText("剩余 70%")).toBeInTheDocument();
    expect(screen.getByText("2 小时前")).toBeInTheDocument();
    expect(
      screen.queryByText(zh.authCenter.agy.quotaNotFound),
    ).not.toBeInTheDocument();

    // 3. 登录过期
    mocks.toastError.mockClear();
    fireEvent.click(refreshButton);
    await waitFor(() =>
      expect(mocks.toastError).toHaveBeenCalledWith(zh.quota.failed, {
        description: zh.quota.reason.loginExpired,
      }),
    );
    expect(screen.getByText("剩余 70%")).toBeInTheDocument();
    expect(screen.getByText("2 小时前")).toBeInTheDocument();
    expect(screen.queryByText(zh.quota.failed)).not.toBeInTheDocument();
  });

  it("syncs a successful live refresh into last_quota cache so later failures keep the latest bars and toast", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    mocks.getAgyAccountLastQuota.mockResolvedValue(null);
    const liveFresh = makeQuota({
      tiers: [
        { name: "agy_gemini_five_hour", utilization: 15, resetsAt: null },
      ],
      queriedAt: Date.now() - 3 * 60 * 1000,
    });
    mocks.getAgyAccountQuota
      .mockResolvedValueOnce(liveFresh)
      .mockResolvedValueOnce({
        ...makeQuota(),
        success: false,
        tiers: [],
        error: "agy exited unexpectedly",
        queriedAt: null,
      })
      .mockRejectedValueOnce(new Error("Antigravity quota query timed out"));

    const client = newClient();
    render(<AgyAccountQuota accountId="a" login="a@example.com" isCurrent />, {
      wrapper: wrapperFor(client),
    });

    expect(await screen.findByText(zh.quota.manualIdle)).toBeInTheDocument();
    const refreshButton = screen.getByRole("button", {
      name: "刷新 a@example.com 的额度",
    });

    // 首次手动刷新成功，同步写入 last_quota 缓存
    fireEvent.click(refreshButton);
    expect(await screen.findByText("剩余 85%")).toBeInTheDocument();
    expect(screen.getByText("3 分钟前")).toBeInTheDocument();
    expect(client.getQueryData(["agy_oauth", "last_quota", "a"])).toEqual(
      liveFresh,
    );

    // 后续返回非瞬时失败：保留 85% 进度条和真实时间，并弹 toast 说明原因
    fireEvent.click(refreshButton);
    await waitFor(() =>
      expect(mocks.toastError).toHaveBeenCalledWith(zh.quota.failed, {
        description: "agy exited unexpectedly",
      }),
    );
    expect(screen.getByText("剩余 85%")).toBeInTheDocument();
    expect(screen.getByText("3 分钟前")).toBeInTheDocument();
    expect(screen.queryByText(zh.quota.failed)).not.toBeInTheDocument();

    // 再次超时 reject（即便在 keep-last-good 窗口内）：仍保留 85% 并弹 toast
    mocks.toastError.mockClear();
    fireEvent.click(refreshButton);
    await waitFor(() =>
      expect(mocks.toastError).toHaveBeenCalledWith(zh.quota.failed, {
        description: "Antigravity quota query timed out",
      }),
    );
    expect(screen.getByText("剩余 85%")).toBeInTheDocument();
    expect(screen.getByText("3 分钟前")).toBeInTheDocument();
  });

  it("does not toast when the current account row unmounts before a manual refresh fails", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    mocks.getAgyAccountLastQuota.mockResolvedValue(makeQuota());
    let rejectQuota!: (error: Error) => void;
    mocks.getAgyAccountQuota.mockImplementation(
      () =>
        new Promise<AgyAccountQuotaResult>((_resolve, reject) => {
          rejectQuota = reject;
        }),
    );

    const { unmount } = render(
      <AgyAccountQuota accountId="a" login="a@example.com" isCurrent />,
      { wrapper: wrapperFor(newClient()) },
    );

    expect(await screen.findByText("剩余 70%")).toBeInTheDocument();
    fireEvent.click(
      screen.getByRole("button", { name: "刷新 a@example.com 的额度" }),
    );
    await waitFor(() =>
      expect(mocks.getAgyAccountQuota).toHaveBeenCalledWith("a", true),
    );

    unmount();
    await act(async () => {
      rejectQuota(new Error("late failure"));
      await Promise.resolve();
    });
    expect(mocks.toastError).not.toHaveBeenCalled();
  });

  it("does not overwrite synced last_quota cache when an older in-flight last_quota read resolves late", async () => {
    mocks.getSettings.mockResolvedValue({});
    let resolveLastQuota!: (quota: SubscriptionQuota | null) => void;
    mocks.getAgyAccountLastQuota.mockImplementation(
      () =>
        new Promise<SubscriptionQuota | null>((resolve) => {
          resolveLastQuota = resolve;
        }),
    );
    const liveFresh = makeQuota({
      tiers: [
        { name: "agy_gemini_five_hour", utilization: 10, resetsAt: null },
      ],
      queriedAt: Date.now(),
    });
    mocks.getAgyAccountQuota.mockResolvedValue(liveFresh);

    const client = newClient();
    render(<AgyAccountQuota accountId="a" login="a@example.com" isCurrent />, {
      wrapper: wrapperFor(client),
    });

    expect(await screen.findByText("剩余 90%")).toBeInTheDocument();
    expect(client.getQueryData(["agy_oauth", "last_quota", "a"])).toEqual(
      liveFresh,
    );

    // 较早发起的磁盘读取稍后才返回旧快照，不能覆盖已同步的新快照
    await act(async () => {
      resolveLastQuota(makeQuota());
      await Promise.resolve();
    });
    expect(client.getQueryData(["agy_oauth", "last_quota", "a"])).toEqual(
      liveFresh,
    );
    expect(screen.getByText("剩余 90%")).toBeInTheDocument();
  });

  it("does not repopulate last_quota cache if an in-flight live query is cancelled by resetQueries", async () => {
    mocks.getSettings.mockResolvedValue({});
    let resolveQuota!: (quota: AgyAccountQuotaResult) => void;
    mocks.getAgyAccountQuota.mockImplementation(
      () =>
        new Promise<AgyAccountQuotaResult>((resolve) => {
          resolveQuota = resolve;
        }),
    );

    function Observer() {
      const q = useAgyAccountQuota("a");
      return <span>{q.data?.success ? "ok" : "pending"}</span>;
    }

    const client = newClient();
    render(<Observer />, { wrapper: wrapperFor(client) });

    await waitFor(() =>
      expect(mocks.getAgyAccountQuota).toHaveBeenCalledWith("a", false),
    );
    await act(async () => {
      await client.cancelQueries({ queryKey: ["agy_oauth", "quota", "a"] });
      resolveQuota(makeQuota());
      await Promise.resolve();
    });

    expect(
      client.getQueryData(["agy_oauth", "last_quota", "a"]),
    ).toBeUndefined();
  });

  it("ignores unsuccessful stored last_quota snapshots for the current account and falls back to manual-idle", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    mocks.getAgyAccountLastQuota.mockResolvedValue({
      ...NOT_FOUND_QUOTA,
      credentialStatus: "valid",
      error: "stale failure",
    });

    render(<AgyAccountQuota accountId="a" login="a@example.com" isCurrent />, {
      wrapper: wrapperFor(newClient()),
    });

    expect(await screen.findByText(zh.quota.manualIdle)).toBeInTheDocument();
    expect(screen.queryByText("stale failure")).not.toBeInTheDocument();
    expect(mocks.getAgyAccountQuota).not.toHaveBeenCalled();
  });

  it("does not toast stale not_found or error when a manual refresh is cancelled mid-flight", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    mocks.getAgyAccountLastQuota.mockResolvedValue(makeQuota());

    let resolveCancelledNotFound!: (quota: AgyAccountQuotaResult) => void;
    let resolveCancelledError!: (quota: AgyAccountQuotaResult) => void;
    let resolveCancelledNonRevert!: (quota: AgyAccountQuotaResult) => void;
    mocks.getAgyAccountQuota
      .mockResolvedValueOnce(NOT_FOUND_QUOTA)
      .mockImplementationOnce(
        () =>
          new Promise<AgyAccountQuotaResult>((resolve) => {
            resolveCancelledNotFound = resolve;
          }),
      )
      .mockRejectedValueOnce(new Error("previous timeout"))
      .mockImplementationOnce(
        () =>
          new Promise<AgyAccountQuotaResult>((resolve) => {
            resolveCancelledError = resolve;
          }),
      )
      .mockImplementationOnce(
        () =>
          new Promise<AgyAccountQuotaResult>((resolve) => {
            resolveCancelledNonRevert = resolve;
          }),
      );

    const client = newClient();
    render(<AgyAccountQuota accountId="a" login="a@example.com" isCurrent />, {
      wrapper: wrapperFor(client),
    });

    expect(await screen.findByText("剩余 70%")).toBeInTheDocument();
    const refreshButton = screen.getByRole("button", {
      name: "刷新 a@example.com 的额度",
    });

    // 1. 先产生一次 cached not_found，再点刷新并在途取消（revert: true）
    fireEvent.click(refreshButton);
    await waitFor(() => expect(mocks.toastError).toHaveBeenCalledTimes(1));
    mocks.toastError.mockClear();

    fireEvent.click(refreshButton);
    await waitFor(() =>
      expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(2),
    );
    await act(async () => {
      await client.cancelQueries({ queryKey: ["agy_oauth", "quota", "a"] });
      resolveCancelledNotFound(makeQuota());
      await Promise.resolve();
    });
    await waitFor(() =>
      expect(refreshButton).toHaveAttribute("aria-busy", "false"),
    );
    expect(mocks.toastError).not.toHaveBeenCalled();

    // 2. 先产生一次 reject error，再点刷新并在途取消（revert: true）
    fireEvent.click(refreshButton);
    await waitFor(() =>
      expect(mocks.toastError).toHaveBeenCalledWith(zh.quota.failed, {
        description: "previous timeout",
      }),
    );
    mocks.toastError.mockClear();

    fireEvent.click(refreshButton);
    await waitFor(() =>
      expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(4),
    );
    await act(async () => {
      await client.cancelQueries({ queryKey: ["agy_oauth", "quota", "a"] });
      resolveCancelledError(makeQuota());
      await Promise.resolve();
    });
    await waitFor(() =>
      expect(refreshButton).toHaveAttribute("aria-busy", "false"),
    );
    expect(mocks.toastError).not.toHaveBeenCalled();

    // 3. 非回滚取消（revert: false）也不应弹 CancelledError toast
    fireEvent.click(refreshButton);
    await waitFor(() =>
      expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(5),
    );
    await act(async () => {
      await client.cancelQueries(
        { queryKey: ["agy_oauth", "quota", "a"] },
        { revert: false },
      );
      resolveCancelledNonRevert(makeQuota());
      await Promise.resolve();
    });
    await waitFor(() =>
      expect(refreshButton).toHaveAttribute("aria-busy", "false"),
    );
    expect(mocks.toastError).not.toHaveBeenCalled();
  });

  it("prefers a newer disk last_quota snapshot over an older cached live quota in Auth Center", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    const olderCached = makeQuota({
      tiers: [
        { name: "agy_gemini_five_hour", utilization: 30, resetsAt: null },
      ],
      queriedAt: Date.now() - 30 * 60 * 1000,
    });
    const newerDiskSnapshot = makeQuota({
      tiers: [
        { name: "agy_gemini_five_hour", utilization: 60, resetsAt: null },
      ],
      queriedAt: Date.now() - 2 * 60 * 1000,
    });
    mocks.getAgyAccountLastQuota.mockResolvedValue(newerDiskSnapshot);

    const client = newClient();
    // 模拟之前在本页缓存过旧 live 额度，而托盘或未绑号卡片之后在磁盘更新了更新的 last_quota
    client.setQueryData(["agy_oauth", "quota", "a"], olderCached);

    render(<AgyAccountQuota accountId="a" login="a@example.com" isCurrent />, {
      wrapper: wrapperFor(client),
    });

    expect(await screen.findByText("剩余 40%")).toBeInTheDocument();
    expect(screen.getByText("2 分钟前")).toBeInTheDocument();
    expect(screen.queryByText("剩余 70%")).not.toBeInTheDocument();
    expect(mocks.getAgyAccountQuota).not.toHaveBeenCalled();
  });

  it("does not let an older or empty-tiers live response overwrite a newer last_quota snapshot in cache", async () => {
    mocks.getSettings.mockResolvedValue({});
    const newerSnapshot = makeQuota({
      tiers: [
        { name: "agy_gemini_five_hour", utilization: 40, resetsAt: null },
      ],
      queriedAt: Date.now() - 2 * 60 * 1000,
    });
    const olderLive = makeQuota({
      tiers: [
        { name: "agy_gemini_five_hour", utilization: 10, resetsAt: null },
      ],
      queriedAt: Date.now() - 20 * 60 * 1000,
    });
    const emptyTiersLive = makeQuota({
      tiers: [],
      queriedAt: Date.now(),
    });
    mocks.getAgyAccountQuota
      .mockResolvedValueOnce(olderLive)
      .mockResolvedValueOnce(emptyTiersLive);

    let latestRefetch!: () => Promise<unknown>;
    function Observer() {
      const q = useAgyAccountQuota("a");
      latestRefetch = q.refetch;
      return <span>{q.data?.success ? "ok" : "pending"}</span>;
    }

    const client = newClient();
    client.setQueryData(["agy_oauth", "last_quota", "a"], newerSnapshot);
    render(<Observer />, { wrapper: wrapperFor(client) });

    expect(await screen.findByText("ok")).toBeInTheDocument();
    expect(client.getQueryData(["agy_oauth", "last_quota", "a"])).toEqual(
      newerSnapshot,
    );

    await act(async () => {
      await latestRefetch();
    });
    expect(client.getQueryData(["agy_oauth", "last_quota", "a"])).toEqual(
      newerSnapshot,
    );
  });

  it("toasts on manual refresh failure within keep-last-good window even without last_quota, and avoids toast when inline error is shown", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    mocks.getAgyAccountLastQuota.mockResolvedValue(null);
    mocks.getAgyAccountQuota
      .mockRejectedValueOnce(new Error("Antigravity quota query timed out"))
      .mockResolvedValueOnce({
        ...makeQuota(),
        success: false,
        tiers: [],
        error: "API error (HTTP 500)",
        queriedAt: null,
      })
      .mockResolvedValueOnce({
        ...makeQuota(),
        success: false,
        tiers: [],
        error: "agy exited unexpectedly",
        queriedAt: null,
      });

    const client = newClient();
    // 直接预置 live 缓存但磁盘 last_quota 为空，模拟 keep-last-good 仍在窗口内保留旧条的场景
    client.setQueryData(
      ["agy_oauth", "quota", "a"],
      makeQuota({
        tiers: [
          { name: "agy_gemini_five_hour", utilization: 25, resetsAt: null },
        ],
      }),
    );

    render(<AgyAccountQuota accountId="a" login="a@example.com" isCurrent />, {
      wrapper: wrapperFor(client),
    });

    expect(await screen.findByText("剩余 75%")).toBeInTheDocument();
    const refreshButton = screen.getByRole("button", {
      name: "刷新 a@example.com 的额度",
    });

    // 1. 窗口内 reject：UI 保留旧条（无行内报错），必须弹 toast 提示失败
    fireEvent.click(refreshButton);
    await waitFor(() =>
      expect(mocks.toastError).toHaveBeenCalledWith(zh.quota.failed, {
        description: "Antigravity quota query timed out",
      }),
    );
    expect(screen.getByText("剩余 75%")).toBeInTheDocument();
    expect(screen.queryByText(zh.quota.failed)).not.toBeInTheDocument();

    // 2. 窗口内瞬时 5xx：UI 仍保留旧条，必须弹 toast
    mocks.toastError.mockClear();
    fireEvent.click(refreshButton);
    await waitFor(() =>
      expect(mocks.toastError).toHaveBeenCalledWith(zh.quota.failed, {
        description: "API error (HTTP 500)",
      }),
    );
    expect(screen.getByText("剩余 75%")).toBeInTheDocument();
    expect(screen.queryByText(zh.quota.failed)).not.toBeInTheDocument();

    // 3. 确定性失败且无 last_quota：UI 直接显示行内报错，不重复弹 toast
    mocks.toastError.mockClear();
    fireEvent.click(refreshButton);
    expect(
      await screen.findByText("agy exited unexpectedly"),
    ).toBeInTheDocument();
    expect(screen.getByText(zh.quota.failed)).toBeInTheDocument();
    expect(mocks.toastError).not.toHaveBeenCalled();
  });

  it("forces the manual unbound quota refresh even while the initial fetch is pending", async () => {
    mocks.getSettings.mockResolvedValue({});
    mocks.getQuota
      .mockImplementationOnce(() => new Promise(() => {}))
      .mockResolvedValue(makeQuota());

    const client = newClient();
    const { result } = renderHook(() => useSubscriptionQuota("agy", true), {
      wrapper: wrapperFor(client),
    });
    await waitFor(() => expect(mocks.getQuota).toHaveBeenCalledWith("agy"));

    await act(async () => {
      await result.current.refetch();
    });
    expect(mocks.getQuota).toHaveBeenNthCalledWith(2, "agy", { force: true });

    await act(async () => {
      await client.invalidateQueries({
        queryKey: ["subscription", "quota", "agy"],
      });
    });
    expect(mocks.getQuota).toHaveBeenNthCalledWith(3, "agy");
  });

  it("refetches an old unbound snapshot even when IPC returned it just now", async () => {
    mocks.getSettings.mockResolvedValue({});
    mocks.getQuota.mockResolvedValue(makeQuota({ queriedAt: Date.now() }));

    const client = newClient();
    client.setQueryData(["subscription", "quota", "agy"], makeQuota());
    render(<SubscriptionQuotaFooter appId="agy" isCurrent />, {
      wrapper: wrapperFor(client),
    });

    await waitFor(() => expect(mocks.getQuota).toHaveBeenCalledWith("agy"));
  });

  it("passes card autoQueryInterval maxAgeSecs for unbound agy card and force=true on manual refresh", async () => {
    mocks.getSettings.mockResolvedValue({});
    mocks.getQuota.mockResolvedValue(makeQuota());

    render(
      <SubscriptionQuotaFooter appId="agy" isCurrent autoQueryInterval={1} />,
      {
        wrapper: wrapperFor(newClient()),
      },
    );

    expect(await screen.findByText("剩余 70%")).toBeInTheDocument();
    expect(mocks.getQuota).toHaveBeenNthCalledWith(1, "agy", {
      maxAgeSecs: 60,
    });

    fireEvent.click(screen.getByRole("button", { name: "刷新" }));
    await waitFor(() => expect(mocks.getQuota).toHaveBeenCalledTimes(2));
    expect(mocks.getQuota).toHaveBeenNthCalledWith(2, "agy", { force: true });
  });

  it("passes card autoQueryInterval maxAgeSecs for bound AgyAccountQuotaFooter and force=true on manual refresh", async () => {
    mocks.getSettings.mockResolvedValue({});
    mocks.authGetStatus.mockResolvedValue({
      provider: "agy_oauth",
      authenticated: true,
      default_account_id: "a",
      accounts: [],
    });
    mocks.getAgyAccountQuota.mockResolvedValue(makeQuota());

    render(
      <AgyAccountQuotaFooter accountId="a" isCurrent autoQueryInterval={1} />,
      { wrapper: wrapperFor(newClient()) },
    );

    expect(await screen.findByText("剩余 70%")).toBeInTheDocument();
    expect(mocks.getAgyAccountQuota).toHaveBeenNthCalledWith(1, "a", false, 60);

    fireEvent.click(screen.getByRole("button", { name: "刷新" }));
    await waitFor(() =>
      expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(2),
    );
    expect(mocks.getAgyAccountQuota).toHaveBeenNthCalledWith(2, "a", true);
  });

  it("shrinks staleTime for live-cached bound snapshot when card interval is shorter", async () => {
    mocks.getSettings.mockResolvedValue({});
    mocks.authGetStatus.mockResolvedValue({
      provider: "agy_oauth",
      authenticated: true,
      default_account_id: "a",
      accounts: [],
    });
    mocks.getAgyAccountQuota.mockResolvedValue(
      makeQuota({ queriedAt: Date.now() }),
    );

    const client = newClient();
    client.setQueryData(agyAuthStatusQuery.queryKey, {
      provider: "agy_oauth",
      authenticated: true,
      default_account_id: "a",
      accounts: [],
    });
    client.setQueryData(
      ["agy_oauth", "quota", "a"],
      makeQuota({ queriedAt: Date.now() - 3 * 60 * 1000 }),
    );

    render(
      <AgyAccountQuotaFooter accountId="a" isCurrent autoQueryInterval={1} />,
      { wrapper: wrapperFor(client) },
    );

    await waitFor(() =>
      expect(mocks.getAgyAccountQuota).toHaveBeenCalledWith("a", false, 60),
    );
  });

  it("preserves staleTime for historical snapshots on non-current or gatewayInUse bound accounts", async () => {
    mocks.getSettings.mockResolvedValue({});
    mocks.authGetStatus.mockResolvedValue({
      provider: "agy_oauth",
      authenticated: true,
      default_account_id: "a",
      accounts: [],
    });

    const client = newClient();
    client.setQueryData(agyAuthStatusQuery.queryKey, {
      provider: "agy_oauth",
      authenticated: true,
      default_account_id: "a",
      accounts: [],
    });
    client.setQueryData(["agy_oauth", "quota", "a"], {
      ...makeQuota(),
      gatewayInUse: true,
    });
    client.setQueryData(
      ["agy_oauth", "quota", "b"],
      makeQuota({ queriedAt: Date.now() - 2 * 60 * 1000 }),
    );

    render(
      <>
        <AgyAccountQuotaFooter accountId="a" isCurrent />
        <AgyAccountQuotaFooter
          accountId="b"
          isCurrent={false}
          autoQueryInterval={1}
        />
      </>,
      { wrapper: wrapperFor(client) },
    );

    await act(async () => {
      await Promise.resolve();
    });

    expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(0);
  });

  it("renders read-only inline card snapshot with dropdown breakdown, timestamp, and expired-0% denoising for non-current agy account", async () => {
    const now = Date.now();
    mocks.getSettings.mockResolvedValue({});
    mocks.authGetStatus.mockResolvedValue({
      provider: "agy_oauth",
      authenticated: true,
      default_account_id: "a",
      gateway_in_use: false,
      accounts: [],
    });
    mocks.getAgyAccountLastQuota.mockResolvedValue(
      makeQuota({
        queriedAt: now - 2 * 3600_000,
        tiers: [
          {
            name: "agy_gemini_five_hour",
            utilization: 100,
            resetsAt: new Date(now - 3600_000).toISOString(),
          },
          {
            name: "agy_gemini_weekly",
            utilization: 30,
            resetsAt: new Date(now + 86_400_000).toISOString(),
          },
          {
            name: "agy_third_party_five_hour",
            utilization: 20,
            resetsAt: new Date(now + 3600_000).toISOString(),
          },
          {
            name: "agy_third_party_weekly",
            utilization: 40,
            resetsAt: new Date(now + 86_400_000).toISOString(),
          },
        ],
      }),
    );

    const { container } = render(
      <AgyAccountQuotaFooter accountId="b" inline isCurrent={false} />,
      { wrapper: wrapperFor(newClient()) },
    );

    // 卡片列保留原生两行档位、无刷新入口、省略行尾重置倒计时，不发送实时查询，且不在额度列塞入更新时间
    expect(await screen.findByText(/Gemini 5 小时/)).toBeInTheDocument();
    expect(screen.getByText(/Claude 5 小时/)).toBeInTheDocument();
    expect(screen.queryByText("2 小时前更新")).not.toBeInTheDocument();
    expect(container.querySelector("span.font-mono")).toBeNull();
    expect(mocks.getAgyAccountQuota).not.toHaveBeenCalled();
    expect(screen.queryByTestId("quota-refresh-icon")).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: zh.quota.clickToRefresh }),
    ).not.toBeInTheDocument();

    // 已过重置时间的旧 0% 降噪为中性灰态（不标红）
    const cardZero = screen.getByText("Gemini 5 小时已用完");
    expect(cardZero.className).toContain("text-fg-3");
    expect(cardZero.className).not.toContain("text-red-500");

    // 保留多档明细下拉弹窗，点开看到全部 4 档与标题右侧快照时间
    fireEvent.click(
      screen.getByRole("button", { name: zh.quota.windows.showAll }),
    );
    const dialog = await screen.findByRole("dialog", {
      name: zh.quota.windows.title,
    });
    expect(dialog.textContent).toContain("2 小时前更新");
    expect(dialog.textContent).toContain("Gemini 5 小时");
    expect(dialog.textContent).toContain("Gemini 每周");
    expect(dialog.textContent).toContain("Claude 5 小时");
    expect(dialog.textContent).toContain("Claude 每周");
    // 弹窗内已过重置时间的 0% 同样降噪为灰态而非标红
    const expiredLabel = screen
      .getAllByText(/Gemini 5 小时/)
      .find((el) => dialog.contains(el));
    expect(expiredLabel?.className).toContain("text-fg-3");
    expect(expiredLabel?.className).not.toContain("text-red-500");
  });

  it("renders read-only inline card note without disappearing when non-current or gateway_in_use has no snapshot", async () => {
    mocks.getSettings.mockResolvedValue({});
    mocks.getAgyAccountLastQuota.mockResolvedValue(null);
    mocks.authGetStatus.mockResolvedValue({
      provider: "agy_oauth",
      authenticated: true,
      default_account_id: "a",
      gateway_in_use: true,
      accounts: [],
    });

    render(
      <>
        <AgyAccountQuotaFooter accountId="a" inline isCurrent />
        <AgyAccountQuotaFooter accountId="b" inline isCurrent={false} />
      </>,
      { wrapper: wrapperFor(newClient()) },
    );

    const gatewayNote = await screen.findByText(
      zh.authCenter.agy.quotaGatewayInUse,
    );
    const notCurrentNote = await screen.findByText(
      zh.authCenter.agy.quotaNotCurrent,
    );
    expect(mocks.getAgyAccountQuota).not.toHaveBeenCalled();
    expect(screen.queryByTestId("quota-refresh-icon")).not.toBeInTheDocument();

    // 点击无快照卡片占位不会消失、也不触发任何查额度调用
    fireEvent.click(gatewayNote);
    fireEvent.click(notCurrentNote);
    expect(
      screen.getByText(zh.authCenter.agy.quotaGatewayInUse),
    ).toBeInTheDocument();
    expect(
      screen.getByText(zh.authCenter.agy.quotaNotCurrent),
    ).toBeInTheDocument();
    expect(mocks.getAgyAccountQuota).not.toHaveBeenCalled();
  });

  it("echoes stored snapshot in manual-only mode on AgyAccountQuotaFooter and shows failure feedback on manual refresh error", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    mocks.authGetStatus.mockResolvedValue({
      provider: "agy_oauth",
      authenticated: true,
      default_account_id: "a",
      gateway_in_use: false,
      accounts: [],
    });
    mocks.getAgyAccountLastQuota.mockResolvedValue(makeQuota());
    mocks.getAgyAccountQuota.mockRejectedValueOnce(
      new Error("Antigravity timed out"),
    );

    render(<AgyAccountQuotaFooter accountId="a" inline isCurrent />, {
      wrapper: wrapperFor(newClient()),
    });

    const refreshButton = await screen.findByRole("button", { name: /70%/ });
    expect(mocks.getAgyAccountQuota).not.toHaveBeenCalled();

    fireEvent.click(refreshButton);
    await waitFor(() =>
      expect(mocks.toastError).toHaveBeenCalledWith(zh.quota.failed, {
        description: "Antigravity timed out",
      }),
    );
    // 保留旧快照且返回失败态，不误打 ✓
    expect(screen.getByText(/70%/)).toBeInTheDocument();
    expect(
      await screen.findByTestId("quota-refresh-failed"),
    ).toBeInTheDocument();
  });

  it("shows failure instead of stale snapshot on AgyAccountQuotaFooter when auto query fails with a cached snapshot", async () => {
    mocks.getSettings.mockResolvedValue({});
    mocks.authGetStatus.mockResolvedValue({
      provider: "agy_oauth",
      authenticated: true,
      default_account_id: "a",
      gateway_in_use: false,
      accounts: [],
    });
    const staleSnapshot = makeQuota({
      queriedAt: Date.now() - 3 * 24 * 3600_000,
    });
    mocks.getAgyAccountLastQuota.mockResolvedValue(staleSnapshot);

    let resolveInitial!: (quota: AgyAccountQuotaResult) => void;
    mocks.getAgyAccountQuota
      .mockImplementationOnce(
        () =>
          new Promise<AgyAccountQuotaResult>((resolve) => {
            resolveInitial = resolve;
          }),
      )
      .mockRejectedValueOnce(new Error("Antigravity quota query timed out"))
      .mockResolvedValueOnce(NOT_FOUND_QUOTA)
      .mockResolvedValueOnce(
        makeQuota({
          tiers: [
            { name: "agy_gemini_five_hour", utilization: 10, resetsAt: null },
          ],
          queriedAt: Date.now(),
        }),
      );

    const client = newClient();
    render(
      <>
        <AgyAccountQuotaFooter accountId="a" inline isCurrent />
        <AgyAccountQuotaFooter accountId="a" isCurrent />
      </>,
      { wrapper: wrapperFor(client) },
    );

    // 1. 自动查询加载中：先用旧快照占位
    await waitFor(() => expect(screen.getAllByText(/70%/)).toHaveLength(2));
    expect(screen.getByText("剩余 70%")).toBeInTheDocument();
    expect(screen.queryByText(zh.quota.failed)).not.toBeInTheDocument();

    // 2. 自动查询返回登录过期：内联卡片与展开视图都直接透出失败说明，不再拿 3 天前快照掩盖
    await act(async () => {
      resolveInitial({
        ...makeQuota(),
        credentialStatus: "expired",
        success: false,
        tiers: [],
        error: "Sign in with Antigravity before checking quota.",
        queriedAt: null,
      });
    });

    await waitFor(() =>
      expect(screen.getAllByText(zh.quota.failed)).toHaveLength(2),
    );
    expect(screen.getByText(zh.quota.reason.loginExpired)).toBeInTheDocument();
    expect(screen.queryByText(/70%/)).not.toBeInTheDocument();
    expect(mocks.toastError).not.toHaveBeenCalled();

    // 3. 在行内失败态手动点刷新再次超时 reject：行内直接更新失败原因、显示 ✗，不重复弹 toast
    const retryButton = screen.getByRole("button", {
      name: new RegExp(zh.quota.failed),
    });
    fireEvent.click(retryButton);
    await waitFor(() =>
      expect(
        screen.getAllByText("Antigravity quota query timed out"),
      ).toHaveLength(2),
    );
    expect(screen.queryByText(/70%/)).not.toBeInTheDocument();
    expect(
      await screen.findByTestId("quota-refresh-failed"),
    ).toBeInTheDocument();
    expect(mocks.toastError).not.toHaveBeenCalled();

    // 4. 再次刷新返回 not_found：仍透出未检测到 agy 的失败提示，不回退旧快照
    fireEvent.click(
      screen.getByRole("button", { name: new RegExp(zh.quota.failed) }),
    );
    await waitFor(() =>
      expect(screen.getAllByText(zh.authCenter.agy.quotaNotFound)).toHaveLength(
        2,
      ),
    );
    expect(screen.queryByText(/70%/)).not.toBeInTheDocument();
    expect(mocks.toastError).not.toHaveBeenCalled();
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: new RegExp(zh.quota.failed) }),
      ).toHaveAttribute("aria-busy", "false"),
    );

    // 5. 恢复登录后手动刷新成功：卡片重新展示实时额度
    fireEvent.click(
      screen.getByRole("button", { name: new RegExp(zh.quota.failed) }),
    );
    await waitFor(() => expect(screen.getAllByText(/90%/)).toHaveLength(2));
    expect(screen.getByText("剩余 90%")).toBeInTheDocument();
    expect(screen.queryByText(zh.quota.failed)).not.toBeInTheDocument();
  });

  it("keeps live rows with toast on transient auto-mode error within keep-last-good, then surfaces deterministic failure on AgyAccountQuotaFooter", async () => {
    mocks.getSettings.mockResolvedValue({});
    mocks.authGetStatus.mockResolvedValue({
      provider: "agy_oauth",
      authenticated: true,
      default_account_id: "a",
      gateway_in_use: false,
      accounts: [],
    });
    mocks.getAgyAccountLastQuota.mockResolvedValue(
      makeQuota({ queriedAt: Date.now() - 3 * 24 * 3600_000 }),
    );
    mocks.getAgyAccountQuota
      .mockResolvedValueOnce(
        makeQuota({
          tiers: [
            { name: "agy_gemini_five_hour", utilization: 15, resetsAt: null },
          ],
          queriedAt: Date.now(),
        }),
      )
      .mockResolvedValueOnce({
        ...makeQuota(),
        success: false,
        tiers: [],
        error: "API error (HTTP 500)",
        queriedAt: null,
      })
      .mockResolvedValueOnce({
        ...makeQuota(),
        credentialStatus: "expired",
        success: false,
        tiers: [],
        error: "Sign in with Antigravity before checking quota.",
        queriedAt: null,
      });

    render(<AgyAccountQuotaFooter accountId="a" inline isCurrent />, {
      wrapper: wrapperFor(newClient()),
    });

    // 1. 首次自动查询成功：展示实时 85%
    const refreshButton = await screen.findByRole("button", { name: /85%/ });

    // 2. 10 分钟 keep-last-good 窗口内遇到瞬时 500：保留 85% 并弹 toast 告知失败原因
    fireEvent.click(refreshButton);
    await waitFor(() =>
      expect(mocks.toastError).toHaveBeenCalledWith(zh.quota.failed, {
        description: "API error (HTTP 500)",
      }),
    );
    expect(screen.getByText(/85%/)).toBeInTheDocument();
    expect(screen.queryByText(zh.quota.failed)).not.toBeInTheDocument();
    expect(
      await screen.findByTestId("quota-refresh-failed"),
    ).toBeInTheDocument();

    // 3. 遇到确定性失败（登录过期）：立刻透出行内失败，不再回退旧快照也不重复弹 toast
    mocks.toastError.mockClear();
    fireEvent.click(screen.getByRole("button", { name: /85%/ }));
    expect(await screen.findByText(zh.quota.failed)).toBeInTheDocument();
    expect(screen.getByText(zh.quota.reason.loginExpired)).toBeInTheDocument();
    expect(screen.queryByText(/85%/)).not.toBeInTheDocument();
    expect(screen.queryByText(/70%/)).not.toBeInTheDocument();
    expect(mocks.toastError).not.toHaveBeenCalled();
  });

  it("does not misclassify stale gatewayInUse as autoFailed when a stored snapshot exists in auto mode", async () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-10-04T12:00:00.000Z"));
    try {
      mocks.getSettings.mockResolvedValue({});
      mocks.getAgyAccountLastQuota.mockResolvedValue(makeQuota());
      mocks.authGetStatus.mockResolvedValue({
        provider: "agy_oauth",
        authenticated: true,
        default_account_id: "a",
        gateway_in_use: false,
        accounts: [],
      });
      mocks.getAgyAccountQuota.mockResolvedValue({
        ...NOT_FOUND_QUOTA,
        gatewayInUse: true,
      });

      const client = newClient();
      client.setQueryData(["settings"], {});
      render(<AgyAccountQuotaFooter accountId="a" inline isCurrent />, {
        wrapper: wrapperFor(client),
      });

      await act(async () => {
        await vi.advanceTimersByTimeAsync(100);
      });
      // 聚焦后 agyAuthStatusQuery 更新，进入 staleGatewayQuota：应保留 70% 快照与可点刷新，不误报 not_found
      await act(async () => {
        await vi.advanceTimersByTimeAsync(5_000);
        window.dispatchEvent(new Event("focus"));
        await vi.advanceTimersByTimeAsync(100);
      });

      expect(screen.getByRole("button", { name: /70%/ })).toBeInTheDocument();
      expect(screen.queryByText(zh.quota.failed)).not.toBeInTheDocument();
      expect(
        screen.queryByText(zh.authCenter.agy.quotaNotFound),
      ).not.toBeInTheDocument();
    } finally {
      vi.useRealTimers();
    }
  });

  it("shows manual-idle prompt on live-refreshable AgyAccountQuotaFooter with no stored snapshot", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    mocks.authGetStatus.mockResolvedValue({
      provider: "agy_oauth",
      authenticated: true,
      default_account_id: "a",
      gateway_in_use: false,
      accounts: [],
    });
    mocks.getAgyAccountLastQuota.mockResolvedValue(null);

    render(<AgyAccountQuotaFooter accountId="a" inline isCurrent />, {
      wrapper: wrapperFor(newClient()),
    });

    expect(await screen.findByText(zh.quota.manualIdle)).toBeInTheDocument();
    expect(mocks.getAgyAccountQuota).not.toHaveBeenCalled();
  });

  it("skips agy_oauth during Refresh all when gateway_in_use is true", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    mocks.getAgyAccountQuota.mockResolvedValue(makeQuota());

    const client = newClient();
    client.setQueryData(agyAuthStatusQuery.queryKey, {
      provider: "agy_oauth",
      authenticated: true,
      default_account_id: "a",
      gateway_in_use: true,
      accounts: [],
    });

    function DirectObserver() {
      const a = useAgyAccountQuota("a");
      return <span>{a.data?.success ? "a-loaded" : "a-idle"}</span>;
    }

    render(
      <>
        <DirectObserver />
        <RefreshAllQuotaButton />
      </>,
      { wrapper: wrapperFor(client) },
    );

    expect(await screen.findByText("a-idle")).toBeInTheDocument();
    fireEvent.click(
      screen.getByRole("button", { name: zh.authCenter.quota.refreshAll }),
    );
    await act(async () => {
      await Promise.resolve();
    });
    expect(mocks.getAgyAccountQuota).not.toHaveBeenCalled();
  });

  it("re-syncs AgyAccountQuotaFooter when gateway_in_use toggles on window focus", async () => {
    mocks.getSettings.mockResolvedValue({});
    mocks.getAgyAccountLastQuota.mockResolvedValue(null);
    mocks.authGetStatus
      .mockResolvedValueOnce({
        provider: "agy_oauth",
        authenticated: true,
        default_account_id: "a",
        gateway_in_use: true,
        accounts: [],
      })
      .mockResolvedValueOnce({
        provider: "agy_oauth",
        authenticated: true,
        default_account_id: "a",
        gateway_in_use: false,
        accounts: [],
      });
    mocks.getAgyAccountQuota.mockResolvedValueOnce(makeQuota());

    render(<AgyAccountQuotaFooter accountId="a" inline isCurrent />, {
      wrapper: wrapperFor(newClient()),
    });

    expect(
      await screen.findByText(zh.authCenter.agy.quotaGatewayInUse),
    ).toBeInTheDocument();
    expect(mocks.getAgyAccountQuota).not.toHaveBeenCalled();

    act(() => {
      window.dispatchEvent(new Event("focus"));
    });

    expect(await screen.findByText(/70%/)).toBeInTheDocument();
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(1);
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledWith("a", false);
  });

  it("shows failed state with clickable retry on live AgyAccountQuotaFooter instead of hiding when not_found has no snapshot", async () => {
    mocks.getSettings.mockResolvedValue({});
    mocks.getAgyAccountLastQuota.mockResolvedValue(null);
    mocks.authGetStatus.mockResolvedValue({
      provider: "agy_oauth",
      authenticated: true,
      default_account_id: "a",
      gateway_in_use: false,
      accounts: [],
    });
    mocks.getAgyAccountQuota
      .mockResolvedValueOnce(NOT_FOUND_QUOTA)
      .mockResolvedValueOnce(
        makeQuota({
          tiers: [
            { name: "agy_gemini_five_hour", utilization: 25, resetsAt: null },
          ],
        }),
      );

    render(<AgyAccountQuotaFooter accountId="a" inline isCurrent />, {
      wrapper: wrapperFor(newClient()),
    });

    expect(await screen.findByText(zh.quota.failed)).toBeInTheDocument();
    expect(
      screen.getByText(zh.authCenter.agy.quotaNotFound),
    ).toBeInTheDocument();

    const retryButton = screen.getByRole("button", {
      name: new RegExp(zh.quota.failed),
    });
    fireEvent.click(retryButton);

    expect(await screen.findByText(/75%/)).toBeInTheDocument();
    expect(mocks.getAgyAccountQuota).toHaveBeenLastCalledWith("a", true);
  });

  it("skips agy_oauth during Refresh all when cached quota already reports gatewayInUse mid-race", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    mocks.getAgyAccountQuota.mockResolvedValue(makeQuota());

    const client = newClient();
    client.setQueryData(agyAuthStatusQuery.queryKey, {
      provider: "agy_oauth",
      authenticated: true,
      default_account_id: "a",
      gateway_in_use: false,
      accounts: [],
    });
    client.setQueryData(["agy_oauth", "quota", "a"], {
      ...NOT_FOUND_QUOTA,
      gatewayInUse: true,
    });

    function DirectObserver() {
      const a = useAgyAccountQuota("a");
      return <span>{a.data?.gatewayInUse ? "a-gateway" : "a-live"}</span>;
    }

    render(
      <>
        <DirectObserver />
        <RefreshAllQuotaButton />
      </>,
      { wrapper: wrapperFor(client) },
    );

    expect(await screen.findByText("a-gateway")).toBeInTheDocument();
    fireEvent.click(
      screen.getByRole("button", { name: zh.authCenter.quota.refreshAll }),
    );
    await act(async () => {
      await Promise.resolve();
    });
    expect(mocks.getAgyAccountQuota).not.toHaveBeenCalled();
  });

  it("recovers from a manual-mode gatewayInUse race across card, Auth Center, and Refresh All after returning to an official card", async () => {
    let gatewayInUse = false;
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    mocks.getAgyAccountLastQuota.mockResolvedValue(makeQuota());
    mocks.authGetStatus.mockImplementation(async () => ({
      provider: "agy_oauth",
      authenticated: true,
      default_account_id: "a",
      gateway_in_use: gatewayInUse,
      accounts: [],
    }));
    mocks.getAgyAccountQuota
      .mockImplementationOnce(async () => {
        gatewayInUse = true;
        return {
          ...makeQuota(),
          gatewayInUse: true,
        };
      })
      .mockResolvedValueOnce(
        makeQuota({
          tiers: [
            { name: "agy_gemini_five_hour", utilization: 15, resetsAt: null },
          ],
        }),
      );

    const client = newClient();
    function CombinedView() {
      const { data: status } = useQuery(agyAuthStatusQuery);
      return (
        <>
          <AgyAccountQuotaFooter accountId="a" inline isCurrent />
          <AgyAccountQuota
            accountId="a"
            login="a@example.com"
            isCurrent
            gatewayInUse={Boolean(status?.gateway_in_use)}
          />
          <RefreshAllQuotaButton />
        </>
      );
    }

    render(<CombinedView />, { wrapper: wrapperFor(client) });

    // 1. 初始手动模式：卡片和授权中心都能点刷新
    const cardButton = await screen.findByRole("button", { name: /70%/ });
    const authButton = screen.getByRole("button", {
      name: "刷新 a@example.com 的额度",
    });
    expect(authButton).toHaveAttribute("aria-disabled", "false");

    // 2. 竞态下网关刚开启时点一次刷新 → 进入只读网关态
    fireEvent.click(cardButton);
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "刷新 a@example.com 的额度" }),
      ).toHaveAttribute("aria-disabled", "true"),
    );
    expect(
      screen.queryByRole("button", { name: /70%/ }),
    ).not.toBeInTheDocument();

    // 3. 切回官方卡（invalidateAgyLoginCaches）→ 清理 gatewayInUse 缓存，不再被永久锁死
    gatewayInUse = false;
    await act(async () => {
      await invalidateAgyLoginCaches(client);
    });

    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "刷新 a@example.com 的额度" }),
      ).toHaveAttribute("aria-disabled", "false"),
    );
    expect(
      await screen.findByRole("button", { name: /70%/ }),
    ).toBeInTheDocument();

    // 4. 点「全部刷新」能正常重新查询实时额度
    fireEvent.click(
      screen.getByRole("button", { name: zh.authCenter.quota.refreshAll }),
    );
    expect(await screen.findByText("剩余 85%")).toBeInTheDocument();
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(2);
  });

  it("recovers from a manual-mode gatewayInUse race when agyAuthStatusQuery refreshes directly without invalidateAgyQuotaCaches", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    mocks.getAgyAccountLastQuota.mockResolvedValue(null);
    mocks.getAgyAccountQuota.mockResolvedValueOnce(
      makeQuota({
        tiers: [
          { name: "agy_gemini_five_hour", utilization: 10, resetsAt: null },
        ],
      }),
    );

    const client = newClient();
    const tRace = Date.now() - 10_000;
    client.setQueryData(
      ["agy_oauth", "quota", "a"],
      { ...NOT_FOUND_QUOTA, gatewayInUse: true },
      { updatedAt: tRace },
    );
    // 轮询直接把 agyAuthStatusQuery 刷新为 gateway_in_use: false（时间戳晚于竞态快照，未走 invalidateAgyQuotaCaches）
    client.setQueryData(
      agyAuthStatusQuery.queryKey,
      {
        provider: "agy_oauth",
        authenticated: true,
        default_account_id: "a",
        gateway_in_use: false,
        accounts: [],
      },
      { updatedAt: tRace + 5_000 },
    );

    render(
      <>
        <AgyAccountQuotaFooter accountId="a" inline isCurrent />
        <AgyAccountQuota accountId="a" login="a@example.com" isCurrent />
        <RefreshAllQuotaButton />
      </>,
      { wrapper: wrapperFor(client) },
    );

    // 不被旧 gatewayInUse 锁死，也不误报 not_found；双端正常显示手动待查占位并可刷新
    await waitFor(() =>
      expect(screen.getAllByText(zh.quota.manualIdle)).toHaveLength(2),
    );
    expect(
      screen.queryByText(zh.authCenter.agy.quotaGatewayInUse),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByText(zh.authCenter.agy.quotaNotFound),
    ).not.toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "刷新 a@example.com 的额度" }),
    ).toHaveAttribute("aria-disabled", "false");

    fireEvent.click(
      screen.getByRole("button", { name: zh.authCenter.quota.refreshAll }),
    );
    expect(await screen.findByText("剩余 90%")).toBeInTheDocument();
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(1);
  });

  it("auto-fetches live quota in auto mode when a stale gatewayInUse cache is superseded by agyAuthStatusQuery without invalidateAgyQuotaCaches", async () => {
    mocks.getSettings.mockResolvedValue({});
    mocks.getAgyAccountLastQuota.mockResolvedValue(null);
    mocks.authGetStatus.mockResolvedValue({
      provider: "agy_oauth",
      authenticated: true,
      default_account_id: "a",
      gateway_in_use: false,
      accounts: [],
    });
    mocks.getAgyAccountQuota.mockResolvedValueOnce(
      makeQuota({
        tiers: [
          { name: "agy_gemini_five_hour", utilization: 10, resetsAt: null },
        ],
      }),
    );

    const client = newClient();
    client.setQueryData(["settings"], {});
    const tRace = Date.now() - 10_000;
    // 先模拟已挂载后处于 gatewayInUse 竞态（无本地快照），随后 agyAuthStatusQuery 直接轮询更新为 gateway_in_use: false
    client.setQueryData(
      ["agy_oauth", "quota", "a"],
      { ...makeQuota(), gatewayInUse: true },
      { updatedAt: tRace },
    );
    client.setQueryData(
      agyAuthStatusQuery.queryKey,
      {
        provider: "agy_oauth",
        authenticated: true,
        default_account_id: "a",
        gateway_in_use: true,
        accounts: [],
      },
      { updatedAt: tRace },
    );

    render(<AgyAccountQuota accountId="a" login="a@example.com" isCurrent />, {
      wrapper: wrapperFor(client),
    });

    expect(await screen.findByText("剩余 70%")).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "刷新 a@example.com 的额度" }),
    ).toHaveAttribute("aria-disabled", "true");

    // 外部关闭网关，agyAuthStatusQuery 直接更新为 gateway_in_use: false（未走 invalidateAgyQuotaCaches）
    act(() => {
      client.setQueryData(
        agyAuthStatusQuery.queryKey,
        {
          provider: "agy_oauth",
          authenticated: true,
          default_account_id: "a",
          gateway_in_use: false,
          accounts: [],
        },
        { updatedAt: tRace + 5_000 },
      );
    });

    // 自动模式下不能被裸 query.reset() 卡死在空白 pending 态，必须自动重查并渲染 90%
    expect(await screen.findByText("剩余 90%")).toBeInTheDocument();
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(1);
  });

  it("recovers from a same-millisecond transient gatewayInUse race in manual mode once agyAuthStatusQuery confirms gateway_in_use is false", async () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-10-04T12:00:00.000Z"));
    try {
      mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
      mocks.getAgyAccountLastQuota.mockResolvedValue(makeQuota());
      mocks.authGetStatus.mockResolvedValue({
        provider: "agy_oauth",
        authenticated: true,
        default_account_id: "a",
        gateway_in_use: false,
        accounts: [],
      });
      mocks.getAgyAccountQuota
        .mockResolvedValueOnce({
          ...makeQuota(),
          gatewayInUse: true,
        })
        .mockResolvedValueOnce(
          makeQuota({
            tiers: [
              { name: "agy_gemini_five_hour", utilization: 15, resetsAt: null },
            ],
          }),
        );

      const client = newClient();
      render(
        <>
          <AgyAccountQuotaFooter accountId="a" inline isCurrent />
          <AgyAccountQuota accountId="a" login="a@example.com" isCurrent />
          <RefreshAllQuotaButton />
        </>,
        { wrapper: wrapperFor(client) },
      );

      await act(async () => {
        await vi.advanceTimersByTimeAsync(0);
      });
      const cardButton = screen.getByRole("button", { name: /70%/ });
      const authButton = screen.getByRole("button", {
        name: "刷新 a@example.com 的额度",
      });
      expect(authButton).toHaveAttribute("aria-disabled", "false");

      // 在同一毫秒内：点击刷新返回瞬态 gatewayInUse，随后的 agyAuthStatusQuery 重查立即确认 gateway_in_use: false
      await act(async () => {
        fireEvent.click(cardButton);
        await vi.advanceTimersByTimeAsync(0);
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(0);
      });

      // 不应被同毫秒时间戳相等卡死在只读态：授权中心 ↻、卡片 ↻ 与「全部刷新」均立刻恢复可用，且卡片不误打 ✓
      expect(
        screen.getByRole("button", { name: "刷新 a@example.com 的额度" }),
      ).toHaveAttribute("aria-disabled", "false");
      expect(screen.getByRole("button", { name: /70%/ })).toBeInTheDocument();
      await act(async () => {
        await vi.advanceTimersByTimeAsync(650);
      });
      expect(
        screen.queryByTestId("quota-refresh-succeeded"),
      ).not.toBeInTheDocument();
      expect(screen.getByTestId("quota-refresh-failed")).toBeInTheDocument();
      expect(mocks.toastInfo).not.toHaveBeenCalled();

      await act(async () => {
        fireEvent.click(
          screen.getByRole("button", { name: zh.authCenter.quota.refreshAll }),
        );
        await vi.advanceTimersByTimeAsync(0);
      });
      expect(screen.getByText("剩余 85%")).toBeInTheDocument();
      expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(2);
    } finally {
      vi.useRealTimers();
    }
  });

  it("bounds auto-mode retries when agyAuthStatusQuery says gateway_in_use is false while agy_account_quota keeps returning gatewayInUse", async () => {
    mocks.getSettings.mockResolvedValue({});
    mocks.getAgyAccountLastQuota.mockResolvedValue(null);
    mocks.authGetStatus.mockResolvedValue({
      provider: "agy_oauth",
      authenticated: true,
      default_account_id: "a",
      gateway_in_use: false,
      accounts: [],
    });
    mocks.getAgyAccountQuota.mockResolvedValue({
      ...NOT_FOUND_QUOTA,
      gatewayInUse: true,
    });

    const client = newClient();
    render(
      <>
        <AgyAccountQuotaFooter accountId="a" inline isCurrent />
        <AgyAccountQuota accountId="a" login="a@example.com" isCurrent />
      </>,
      { wrapper: wrapperFor(client) },
    );

    // 给足异步结算时间，确认至多做一次自动恢复重查后稳定落在双端网关只读态，不陷入空白或死循环
    await waitFor(() =>
      expect(
        screen.getAllByText(zh.authCenter.agy.quotaGatewayInUse),
      ).toHaveLength(2),
    );
    await new Promise((resolve) => setTimeout(resolve, 100));
    expect(
      screen.getAllByText(zh.authCenter.agy.quotaGatewayInUse),
    ).toHaveLength(2);
    expect(mocks.getAgyAccountQuota.mock.calls.length).toBeLessThanOrEqual(2);
  });

  it("keeps gateway placeholder and clickable refresh across subsequent agyAuthStatusQuery refreshes in auto mode when agy_account_quota keeps returning gatewayInUse", async () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-10-04T12:00:00.000Z"));
    try {
      mocks.getSettings.mockResolvedValue({});
      mocks.getAgyAccountLastQuota.mockResolvedValue(null);
      mocks.authGetStatus.mockResolvedValue({
        provider: "agy_oauth",
        authenticated: true,
        default_account_id: "a",
        gateway_in_use: false,
        accounts: [],
      });
      mocks.getAgyAccountQuota.mockResolvedValue({
        ...NOT_FOUND_QUOTA,
        gatewayInUse: true,
      });

      const client = newClient();
      client.setQueryData(["settings"], {});
      render(
        <>
          <AgyAccountQuotaFooter accountId="a" inline isCurrent />
          <AgyAccountQuotaFooter accountId="a" isCurrent />
          <AgyAccountQuota accountId="a" login="a@example.com" isCurrent />
        </>,
        { wrapper: wrapperFor(client) },
      );

      // 初始自动查询与限次重查完成
      await act(async () => {
        await vi.advanceTimersByTimeAsync(100);
      });
      expect(
        screen.getAllByText(zh.authCenter.agy.quotaGatewayInUse),
      ).toHaveLength(3);
      const callsBeforeFocus = mocks.getAgyAccountQuota.mock.calls.length;
      expect(callsBeforeFocus).toBeLessThanOrEqual(2);

      // 之后窗口重新聚焦刷新 agyAuthStatusQuery（时间戳晚于竞态额度缓存）：
      // 三处（内联卡片、展开 QuotaBars、授权中心）都不能变空或误报 not_found，且放开可点 ↻、不再自动循环重查
      await act(async () => {
        await vi.advanceTimersByTimeAsync(5_000);
        window.dispatchEvent(new Event("focus"));
        await vi.advanceTimersByTimeAsync(100);
      });
      expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(callsBeforeFocus);
      expect(
        screen.getAllByText(zh.authCenter.agy.quotaGatewayInUse),
      ).toHaveLength(3);
      expect(
        screen.queryByText(zh.authCenter.agy.quotaNotFound),
      ).not.toBeInTheDocument();
      expect(screen.getByTestId("quota-refresh-icon")).toBeInTheDocument();
      expect(
        screen.getByRole("button", { name: zh.subscription.refresh }),
      ).not.toBeDisabled();
      const authRefresh = screen.getByRole("button", {
        name: "刷新 a@example.com 的额度",
      });
      expect(authRefresh).toHaveAttribute("aria-disabled", "false");

      // 后端仍返回 gatewayInUse 时手动点一次 ↻：只触发 1 次查询，不再二次自动冷启动 agy
      await act(async () => {
        fireEvent.click(authRefresh);
        await vi.advanceTimersByTimeAsync(100);
      });
      expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(
        callsBeforeFocus + 1,
      );

      // 再次聚焦放开 ↻ 后，网关恢复时手动点 ↻ 能立刻查回实时额度
      await act(async () => {
        await vi.advanceTimersByTimeAsync(5_000);
        window.dispatchEvent(new Event("focus"));
        await vi.advanceTimersByTimeAsync(100);
      });
      expect(authRefresh).toHaveAttribute("aria-disabled", "false");
      mocks.getAgyAccountQuota.mockResolvedValueOnce(
        makeQuota({
          tiers: [
            { name: "agy_gemini_five_hour", utilization: 15, resetsAt: null },
          ],
        }),
      );
      await act(async () => {
        fireEvent.click(authRefresh);
        await vi.advanceTimersByTimeAsync(0);
      });
      expect(screen.getAllByText("剩余 85%").length).toBeGreaterThanOrEqual(2);
      expect(screen.getByRole("button", { name: /85%/ })).toBeInTheDocument();
      expect(screen.getAllByText(/Gemini 5 小时/)).toHaveLength(3);
    } finally {
      vi.useRealTimers();
    }
  });

  it("surfaces rejection error across inline card, expanded QuotaBars, and Auth Center when manual retry rejects after staleGatewayQuota", async () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-10-04T12:00:00.000Z"));
    try {
      mocks.getSettings.mockResolvedValue({});
      mocks.getAgyAccountLastQuota.mockResolvedValue(null);
      mocks.authGetStatus.mockResolvedValue({
        provider: "agy_oauth",
        authenticated: true,
        default_account_id: "a",
        gateway_in_use: false,
        accounts: [],
      });
      mocks.getAgyAccountQuota.mockResolvedValue({
        ...NOT_FOUND_QUOTA,
        gatewayInUse: true,
      });

      const client = newClient();
      client.setQueryData(["settings"], {});
      render(
        <>
          <AgyAccountQuotaFooter accountId="a" inline isCurrent />
          <AgyAccountQuotaFooter accountId="a" isCurrent />
          <AgyAccountQuota accountId="a" login="a@example.com" isCurrent />
        </>,
        { wrapper: wrapperFor(client) },
      );

      await act(async () => {
        await vi.advanceTimersByTimeAsync(100);
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(5_000);
        window.dispatchEvent(new Event("focus"));
        await vi.advanceTimersByTimeAsync(100);
      });

      const authRefresh = screen.getByRole("button", {
        name: "刷新 a@example.com 的额度",
      });
      expect(authRefresh).toHaveAttribute("aria-disabled", "false");

      mocks.getAgyAccountQuota.mockRejectedValueOnce(
        new Error("agy IPC timeout"),
      );
      await act(async () => {
        fireEvent.click(authRefresh);
        await vi.advanceTimersByTimeAsync(0);
      });

      expect(
        screen.queryByText(zh.authCenter.agy.quotaGatewayInUse),
      ).not.toBeInTheDocument();
      expect(screen.getAllByText(zh.quota.failed)).toHaveLength(3);
      expect(screen.getAllByText("agy IPC timeout")).toHaveLength(3);
      expect(screen.getByTestId("quota-refresh-icon")).toBeInTheDocument();
      expect(
        screen.getByRole("button", { name: zh.subscription.refresh }),
      ).not.toBeDisabled();
      expect(authRefresh).toHaveAttribute("aria-disabled", "false");
    } finally {
      vi.useRealTimers();
    }
  });

  it("defaults AgyAccountQuotaFooter autoQueryInterval to 0 (no background polling) while honoring explicit positive intervals", async () => {
    vi.useFakeTimers();
    try {
      mocks.getSettings.mockResolvedValue({});
      mocks.authGetStatus.mockResolvedValue({
        provider: "agy_oauth",
        authenticated: true,
        default_account_id: "a",
        gateway_in_use: false,
        accounts: [],
      });
      mocks.getAgyAccountLastQuota.mockResolvedValue(null);
      mocks.getAgyAccountQuota.mockImplementation(async () =>
        makeQuota({ queriedAt: Date.now() }),
      );

      // Default (autoQueryInterval omitted -> 0): initial fetch runs once, no 5-minute background polling
      const defaultView = render(
        <AgyAccountQuotaFooter accountId="a" isCurrent />,
        { wrapper: wrapperFor(newClient()) },
      );
      await act(async () => {
        await vi.advanceTimersByTimeAsync(1);
      });
      expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(1);

      await act(async () => {
        await vi.advanceTimersByTimeAsync(10 * 60 * 1000);
      });
      expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(1);

      // Even after staleTime elapses, unchanged window focus does not cold-start agy
      await act(async () => {
        window.dispatchEvent(new Event("focus"));
        await vi.advanceTimersByTimeAsync(1);
      });
      expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(1);
      defaultView.unmount();

      // Explicit positive interval (5 min): polls automatically every 5 minutes
      mocks.getAgyAccountQuota.mockClear();
      const pollingView = render(
        <AgyAccountQuotaFooter accountId="a" isCurrent autoQueryInterval={5} />,
        { wrapper: wrapperFor(newClient()) },
      );
      await act(async () => {
        await vi.advanceTimersByTimeAsync(1);
      });
      expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(1);

      await act(async () => {
        await vi.advanceTimersByTimeAsync(5 * 60 * 1000);
      });
      expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(2);
      pollingView.unmount();
    } finally {
      vi.useRealTimers();
    }
  });

  it("defaults SubscriptionQuotaFooter autoQueryInterval to 0 for agy (no background polling) while honoring explicit positive intervals", async () => {
    vi.useFakeTimers();
    try {
      mocks.getSettings.mockResolvedValue({});
      mocks.getQuota.mockImplementation(async () =>
        makeQuota({ queriedAt: Date.now() }),
      );

      // Default (autoQueryInterval omitted -> 0 for agy): initial fetch runs once, no 5-minute polling or focus cold-start
      const defaultView = render(
        <SubscriptionQuotaFooter appId="agy" isCurrent />,
        { wrapper: wrapperFor(newClient()) },
      );
      await act(async () => {
        await vi.advanceTimersByTimeAsync(1);
      });
      expect(mocks.getQuota).toHaveBeenCalledTimes(1);

      await act(async () => {
        await vi.advanceTimersByTimeAsync(10 * 60 * 1000);
      });
      expect(mocks.getQuota).toHaveBeenCalledTimes(1);

      await act(async () => {
        window.dispatchEvent(new Event("focus"));
        await vi.advanceTimersByTimeAsync(1);
      });
      expect(mocks.getQuota).toHaveBeenCalledTimes(1);
      defaultView.unmount();

      // Explicit positive interval (5 min): polls automatically every 5 minutes
      mocks.getQuota.mockClear();
      const pollingView = render(
        <SubscriptionQuotaFooter appId="agy" isCurrent autoQueryInterval={5} />,
        { wrapper: wrapperFor(newClient()) },
      );
      await act(async () => {
        await vi.advanceTimersByTimeAsync(1);
      });
      expect(mocks.getQuota).toHaveBeenCalledTimes(1);

      await act(async () => {
        await vi.advanceTimersByTimeAsync(5 * 60 * 1000);
      });
      expect(mocks.getQuota).toHaveBeenCalledTimes(2);
      pollingView.unmount();
    } finally {
      vi.useRealTimers();
    }
  });
});
