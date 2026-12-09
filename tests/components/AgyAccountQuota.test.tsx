import type { ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createInstance } from "i18next";
import { I18nextProvider, initReactI18next } from "react-i18next";
import { beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { AccountQuota } from "@/components/settings/auth/AccountQuota";
import { ProviderQuotaFooter } from "@/components/quota/ProviderQuotaFooter";
import { RefreshAllQuotaButton } from "@/components/settings/auth/RefreshAllQuotaButton";
import {
  agyAuthStatusQuery,
  invalidateAgyLoginCaches,
  syncAgyLoginOnWindowFocus,
  isAgyQuotaOutdatedBySwitch,
} from "@/lib/query/subscription";
import { useSourceQuotaView } from "@/lib/query/quotaView";
import type { QuotaPresentation } from "@/lib/api/subscription";
import type { SubscriptionQuota } from "@/types/subscription";
import zh from "@/i18n/locales/zh.json";
import { quotaSource } from "../utils/quotaSource";
import { quotaViewOfRaw } from "../utils/quotaRawCases";
import { justQueried } from "../utils/quotaView";

// 两个 mock 站在后端取数处的位置：给的是 agy 的 `/usage` 归一出来的原始结果（当前登录的号
// 实时查到的、别的号切走前最后一次查到的）。界面经额度命令拿到的是后端替这份结果算出的
// 展示模型（`quotaViewOfRaw`，取自后端生成的夹具）。
const mocks = vi.hoisted(() => ({
  getAgyAccountQuota: vi.fn(),
  getAgyAccountLastQuota: vi.fn(),
  getSettings: vi.fn(),
  authGetStatus: vi.fn(),
  toastError: vi.fn(),
}));

vi.mock("@/lib/toast", () => ({
  toast: { error: mocks.toastError, info: vi.fn(), success: vi.fn() },
}));

/** 后端替这份原始结果算出的展示模型 */
const viewOf = (quota: SubscriptionQuota): QuotaPresentation =>
  quotaViewOfRaw("subscription", quota);

vi.mock("@/lib/api/subscription", () => ({
  subscriptionApi: {
    getSourceQuotaView: async (
      key: { accountId: string },
      trigger: string,
      options: { readOnly?: boolean } = {},
    ) => {
      // 取数报错后界面只读后端仓库里留着的那份：这里的用例里仓库是空的
      if (options.readOnly) return { view: null, plan: null };
      const quota = await mocks.getAgyAccountQuota(key.accountId, trigger);
      return { view: viewOf(quota), plan: null };
    },
    // 只有查到过的才给（后端 `quota::last_known_view`）
    getAgyAccountLastQuota: async (accountId: string) => {
      const quota: SubscriptionQuota | null =
        await mocks.getAgyAccountLastQuota(accountId);
      return quota?.success ? viewOf(quota) : null;
    },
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

/** 授权中心 Antigravity 账号行的额度列：登记表里 `agy` 这个服务经通用额度列画出来。 */
const AgyAccountQuota = (props: {
  accountId: string;
  login: string;
  isCurrent: boolean;
}) => <AccountQuota service="agy" {...props} />;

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

const TIER10 = {
  name: "agy_gemini_five_hour",
  utilization: 10,
  resetsAt: null,
};
const TIER15 = {
  name: "agy_gemini_five_hour",
  utilization: 15,
  resetsAt: null,
};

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

/**
 * 后端对「这个号现在查不了、又从没查到过」给的结果（`AgyQuota::last_known(None)`）：查的
 * 那一刻它不是 agy 登着的号，或者 Enterprise Gateway 在用。模型是 `hidden` + `unavailable`。
 */
const NOT_CURRENT_QUOTA: SubscriptionQuota = {
  ...NOT_FOUND_QUOTA,
  failureKind: "unavailable",
};

/**
 * 直接观察一个账号的额度查询（卡片、账号行用的就是这一条）：把模型说回「查到了 / 没有
 * 凭据」，下面的用例只看这两样。
 */
function useAgyAccountQuota(accountId: string) {
  const query = useSourceQuotaView(
    { kind: "account", service: "agy", accountId },
    { retries: 0, surfacesErrorOver: isAgyQuotaOutdatedBySwitch },
  );
  const view = query.data;
  return {
    ...query,
    data: view
      ? {
          success: view.status === "lines",
          credentialStatus: isAgyQuotaOutdatedBySwitch(view)
            ? "not_found"
            : "valid",
        }
      : undefined,
  };
}

/** 一个账号的额度模型里第一档的已用百分比（上游 #10259 的用例看的是这个数） */
function useAgyUsedPercent(accountId: string): number | undefined {
  const { data: view } = useSourceQuotaView(
    { kind: "account", service: "agy", accountId },
    { retries: 0, surfacesErrorOver: isAgyQuotaOutdatedBySwitch },
  );
  const value = view?.lines[0]?.value;
  return value?.kind === "percent" ? value.usedPercent : undefined;
}

/** 绑了账号的 Antigravity 官方卡的额度区：登记表里 `agyAccount` 这一条经通用额度区画出来 */
const AgyCard = ({
  accountId,
  isCurrent,
}: {
  accountId: string;
  isCurrent: boolean;
}) => (
  <ProviderQuotaFooter
    appId="agy"
    provider={{
      id: `agy-card-${accountId}`,
      name: "Antigravity",
      settingsConfig: {},
    }}
    source={quotaSource({ kind: "agyAccount", accountId }, 5)}
    isCurrent={isCurrent}
  />
);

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
    mocks.getAgyAccountQuota.mockReset();
    mocks.getAgyAccountLastQuota.mockReset();
    mocks.getSettings.mockReset();
    mocks.authGetStatus.mockReset();
    mocks.toastError.mockReset();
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

  // 上游 #10316：当前登着的号这次没查到额度行时，显示它最近一次查到的（只读仓库，不起 agy）
  it("shows the stored snapshot with a clickable refresh button for the current account in manual-only mode without calling agy", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    mocks.getAgyAccountLastQuota.mockResolvedValue(
      makeQuota({ tiers: [TIER15] }),
    );
    mocks.getAgyAccountQuota.mockResolvedValue(makeQuota({ tiers: [TIER10] }));

    render(<AgyAccountQuota accountId="a" login="a@example.com" isCurrent />, {
      wrapper: wrapperFor(newClient()),
    });

    expect(await screen.findByText("剩余 85%")).toBeInTheDocument();
    expect(screen.queryByText(zh.quota.manualIdle)).not.toBeInTheDocument();
    expect(mocks.getAgyAccountQuota).not.toHaveBeenCalled();

    const refreshButton = screen.getByRole("button", {
      name: "刷新 a@example.com 的额度",
    });
    expect(refreshButton).toHaveAttribute("aria-disabled", "false");

    fireEvent.click(refreshButton);
    expect(await screen.findByText("剩余 90%")).toBeInTheDocument();
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledWith("a", "manual");
    expect(mocks.toastError).not.toHaveBeenCalled();
  });

  it.each([
    ["has never been queried", null],
    ["only has an unsuccessful stored result", makeQuota({ success: false })],
  ])(
    "falls back to manual-idle in manual-only mode when the current account %s",
    async (_case, stored) => {
      mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
      mocks.getAgyAccountLastQuota.mockResolvedValue(stored);
      mocks.getAgyAccountQuota.mockResolvedValue(
        makeQuota({ tiers: [TIER10] }),
      );

      render(
        <AgyAccountQuota accountId="a" login="a@example.com" isCurrent />,
        { wrapper: wrapperFor(newClient()) },
      );

      expect(await screen.findByText(zh.quota.manualIdle)).toBeInTheDocument();
      expect(mocks.getAgyAccountQuota).not.toHaveBeenCalled();

      const refreshButton = screen.getByRole("button", {
        name: "刷新 a@example.com 的额度",
      });
      expect(refreshButton).toHaveAttribute("aria-disabled", "false");

      fireEvent.click(refreshButton);
      expect(await screen.findByText("剩余 90%")).toBeInTheDocument();
      expect(mocks.getAgyAccountQuota).toHaveBeenCalledWith("a", "manual");
    },
  );

  it("shows the stored snapshot as a placeholder while the current account refreshes in auto mode", async () => {
    mocks.getSettings.mockResolvedValue({});
    mocks.getAgyAccountLastQuota.mockResolvedValue(
      makeQuota({ tiers: [TIER15] }),
    );
    let resolveLive: (quota: SubscriptionQuota) => void = () => {};
    mocks.getAgyAccountQuota.mockReturnValue(
      new Promise<SubscriptionQuota>((resolve) => {
        resolveLive = resolve;
      }),
    );

    render(<AgyAccountQuota accountId="a" login="a@example.com" isCurrent />, {
      wrapper: wrapperFor(newClient()),
    });

    expect(await screen.findByText("剩余 85%")).toBeInTheDocument();
    await waitFor(() =>
      expect(mocks.getAgyAccountQuota).toHaveBeenCalledWith("a", "auto"),
    );

    await act(async () => {
      resolveLive(makeQuota({ tiers: [TIER10] }));
    });
    expect(await screen.findByText("剩余 90%")).toBeInTheDocument();
  });

  it.each([
    ["fails", () => Promise.reject(new Error("agy timed out"))],
    ["finds no credentials", () => Promise.resolve(NOT_FOUND_QUOTA)],
  ])(
    "keeps the stored snapshot without a toast when an automatic refresh %s",
    async (_case, live) => {
      mocks.getSettings.mockResolvedValue({});
      mocks.getAgyAccountLastQuota.mockResolvedValue(
        makeQuota({ tiers: [TIER15] }),
      );
      mocks.getAgyAccountQuota.mockImplementation(live);

      render(
        <AgyAccountQuota accountId="a" login="a@example.com" isCurrent />,
        { wrapper: wrapperFor(newClient()) },
      );

      expect(await screen.findByText("剩余 85%")).toBeInTheDocument();
      await waitFor(() =>
        expect(mocks.getAgyAccountQuota).toHaveBeenCalledWith("a", "auto"),
      );
      await act(async () => {
        await Promise.resolve();
      });
      expect(screen.getByText("剩余 85%")).toBeInTheDocument();
      expect(screen.queryByText(zh.quota.failed)).not.toBeInTheDocument();
      expect(mocks.toastError).not.toHaveBeenCalled();
    },
  );

  it.each([
    [
      "fails",
      () => Promise.reject(new Error("agy timed out")),
      "agy timed out",
    ],
    [
      "finds no credentials",
      () => Promise.resolve(NOT_FOUND_QUOTA),
      zh.authCenter.agy.quotaNotFound,
    ],
  ])(
    "keeps the stored snapshot and toasts the reason when a manual refresh %s",
    async (_case, live, reason) => {
      mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
      mocks.getAgyAccountLastQuota.mockResolvedValue(
        makeQuota({ tiers: [TIER15] }),
      );
      mocks.getAgyAccountQuota.mockImplementation(live);

      render(
        <AgyAccountQuota accountId="a" login="a@example.com" isCurrent />,
        { wrapper: wrapperFor(newClient()) },
      );

      expect(await screen.findByText("剩余 85%")).toBeInTheDocument();
      fireEvent.click(
        screen.getByRole("button", { name: "刷新 a@example.com 的额度" }),
      );

      await waitFor(() =>
        expect(mocks.toastError).toHaveBeenCalledWith(zh.quota.failed, {
          description: reason,
        }),
      );
      expect(mocks.toastError).toHaveBeenCalledTimes(1);
      // 画着的还是旧数据，这一列里不写失败
      expect(screen.getByText("剩余 85%")).toBeInTheDocument();
      expect(screen.queryByText(reason)).not.toBeInTheDocument();
    },
  );

  it("does not toast when the current account row unmounts before a manual refresh fails", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    mocks.getAgyAccountLastQuota.mockResolvedValue(
      makeQuota({ tiers: [TIER15] }),
    );
    let rejectLive: (error: Error) => void = () => {};
    mocks.getAgyAccountQuota.mockReturnValue(
      new Promise<SubscriptionQuota>((_resolve, reject) => {
        rejectLive = reject;
      }),
    );

    const { unmount } = render(
      <AgyAccountQuota accountId="a" login="a@example.com" isCurrent />,
      { wrapper: wrapperFor(newClient()) },
    );

    expect(await screen.findByText("剩余 85%")).toBeInTheDocument();
    fireEvent.click(
      screen.getByRole("button", { name: "刷新 a@example.com 的额度" }),
    );
    await waitFor(() => expect(mocks.getAgyAccountQuota).toHaveBeenCalled());

    unmount();
    await act(async () => {
      rejectLive(new Error("agy timed out"));
      await Promise.resolve();
    });
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(mocks.toastError).not.toHaveBeenCalled();
  });

  it("still writes the reason in the column, without a toast, when a manual refresh fails and nothing was ever queried", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    mocks.getAgyAccountLastQuota.mockResolvedValue(null);
    mocks.getAgyAccountQuota.mockRejectedValue(new Error("agy timed out"));

    render(<AgyAccountQuota accountId="a" login="a@example.com" isCurrent />, {
      wrapper: wrapperFor(newClient()),
    });

    expect(await screen.findByText(zh.quota.manualIdle)).toBeInTheDocument();
    fireEvent.click(
      screen.getByRole("button", { name: "刷新 a@example.com 的额度" }),
    );

    expect(await screen.findByText("agy timed out")).toBeInTheDocument();
    expect(mocks.toastError).not.toHaveBeenCalled();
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
    client.setQueryData(["agy_oauth", "quota", "b"], viewOf(NOT_CURRENT_QUOTA));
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

  // 「只手动查询」下绑 B 号的卡在 B 不是当前号时查过一次：后端给的是 hidden + unavailable。
  // 切到 B 之后这份结果要清掉，账号行回到「点刷新查询额度」并留着 ↻，点了能查到
  it("recovers after a manual query made while the account was not agy's current login", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    mocks.authGetStatus.mockResolvedValue({
      provider: "agy_oauth",
      authenticated: true,
      default_account_id: "a",
      accounts: [],
    });
    mocks.getAgyAccountQuota.mockResolvedValue(NOT_CURRENT_QUOTA);

    function BoundCard() {
      const b = useAgyAccountQuota("b");
      return (
        <button type="button" onClick={() => void b.refetch()}>
          query-b:{b.data?.credentialStatus ?? "empty"}
        </button>
      );
    }
    const client = newClient();
    const card = render(<BoundCard />, { wrapper: wrapperFor(client) });
    fireEvent.click(await screen.findByText("query-b:empty"));
    expect(await screen.findByText("query-b:not_found")).toBeInTheDocument();
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(1);
    expect(client.getQueryData(["agy_oauth", "quota", "b"])).toMatchObject({
      status: "hidden",
      failure: { kind: "unavailable" },
    });
    card.unmount();

    // 切到 B
    mocks.authGetStatus.mockResolvedValue({
      provider: "agy_oauth",
      authenticated: true,
      default_account_id: "b",
      accounts: [],
    });
    await invalidateAgyLoginCaches(client);
    expect(client.getQueryData(["agy_oauth", "quota", "b"])).toBeUndefined();
    // 只手动查询：不自动重查
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(1);

    mocks.getAgyAccountQuota.mockResolvedValue(
      makeQuota({
        tiers: [
          { name: "agy_gemini_five_hour", utilization: 20, resetsAt: null },
        ],
      }),
    );
    render(<AgyAccountQuota accountId="b" login="b@example.com" isCurrent />, {
      wrapper: wrapperFor(client),
    });
    expect(await screen.findByText(zh.quota.manualIdle)).toBeInTheDocument();
    const refreshButton = screen.getByRole("button", {
      name: "刷新 b@example.com 的额度",
    });
    expect(refreshButton).toHaveAttribute("aria-disabled", "false");
    fireEvent.click(refreshButton);
    expect(await screen.findByText("剩余 80%")).toBeInTheDocument();
    expect(mocks.getAgyAccountQuota).toHaveBeenLastCalledWith("b", "manual");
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
      return Promise.resolve(NOT_CURRENT_QUOTA);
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
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledWith("b", "auto");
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
    client.setQueryData(["agy_oauth", "quota", "b"], viewOf(NOT_CURRENT_QUOTA));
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
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledWith("a", "auto");

    mocks.getAgyAccountQuota.mockClear();

    await act(async () => {
      await invalidateAgyLoginCaches(client);
    });

    expect(await screen.findByText("剩余 60%")).toBeInTheDocument();
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(1);
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledWith("b", "auto");
  });

  it("renders expired non-current snapshots truthfully without rewriting percentages or showing past countdowns", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    mocks.getAgyAccountLastQuota.mockResolvedValue(
      makeQuota({
        tiers: [
          {
            name: "agy_gemini_five_hour",
            utilization: 85,
            // 早就过了的重置时间
            resetsAt: "2020-01-01T00:00:00Z",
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
    client.setQueryData(["agy_oauth", "quota", "b"], viewOf(NOT_CURRENT_QUOTA));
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
  });

  it("resets cached not_found without removing the query and refreshes auth status before quota queries in invalidateAgyLoginCaches", async () => {
    const order: string[] = [];
    const client = newClient();
    client.setQueryData(["agy_oauth", "quota", "a"], viewOf(makeQuota()));
    client.setQueryData(["agy_oauth", "quota", "b"], viewOf(NOT_CURRENT_QUOTA));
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
    // 查到之前仓库里没有这个号的额度；查到之后「最近一次查到的」就是它
    mocks.getAgyAccountLastQuota
      .mockResolvedValueOnce(null)
      .mockResolvedValue(snapshot);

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
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledWith("a", "manual");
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
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledWith("a", "manual");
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
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledWith("a", "auto");

    const refreshButton = screen.getByRole("button", {
      name: "刷新 a@example.com 的额度",
    });
    expect(refreshButton).toHaveAttribute("aria-disabled", "false");

    fireEvent.click(refreshButton);
    await waitFor(() =>
      expect(refreshButton).toHaveAttribute("aria-busy", "true"),
    );
    expect(screen.getByText(zh.authCenter.quota.loading)).toBeInTheDocument();
    expect(mocks.getAgyAccountQuota).toHaveBeenNthCalledWith(2, "a", "manual");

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
    expect(mocks.getAgyAccountQuota).toHaveBeenNthCalledWith(1, "a", "auto");

    await act(async () => {
      await latestRefetch();
    });
    expect(mocks.getAgyAccountQuota).toHaveBeenNthCalledWith(2, "a", "manual");

    await act(async () => {
      await client.invalidateQueries({ queryKey: ["agy_oauth", "quota", "a"] });
    });
    await waitFor(() =>
      expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(3),
    );
    expect(mocks.getAgyAccountQuota).toHaveBeenNthCalledWith(3, "a", "auto");
  });

  it("syncs the Antigravity card footer's auth status and quota on window focus", async () => {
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
    mocks.getAgyAccountQuota
      .mockResolvedValueOnce(NOT_FOUND_QUOTA)
      .mockResolvedValueOnce(
        makeQuota({
          tiers: [
            { name: "agy_gemini_five_hour", utilization: 20, resetsAt: null },
          ],
        }),
      );

    const client = newClient();
    // 绑了账号的 Antigravity 官方卡的额度区：登记表里 `agyAccount` 这一条经通用额度区画出来
    render(
      <ProviderQuotaFooter
        appId="agy"
        provider={{ id: "agy-card", name: "Antigravity", settingsConfig: {} }}
        source={quotaSource({ kind: "agyAccount", accountId: "b" }, 5)}
        isCurrent
      />,
      { wrapper: wrapperFor(client) },
    );

    await waitFor(() =>
      expect(mocks.authGetStatus).toHaveBeenCalledWith("agy_oauth"),
    );
    await waitFor(() =>
      expect(mocks.getAgyAccountQuota).toHaveBeenCalledWith("b", "auto"),
    );
    // 卡片上档名并在这一行里（「Gemini 5 小时 80%」，数值单独上色），按悬停说明找
    expect(screen.queryByTitle(/5 小时 80%/)).not.toBeInTheDocument();

    act(() => {
      window.dispatchEvent(new Event("focus"));
    });

    expect(await screen.findByTitle(/Gemini 5 小时 80%/)).toBeInTheDocument();
    expect(mocks.authGetStatus).toHaveBeenCalledTimes(2);
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(2);
    expect(mocks.getAgyAccountQuota).toHaveBeenLastCalledWith("b", "auto");
  });

  it("deduplicates concurrent window-focus sync across multiple Antigravity cards", async () => {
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

    let resolveQuotaB!: (quota: SubscriptionQuota) => void;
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
      return new Promise<SubscriptionQuota>((resolve) => {
        resolveQuotaB = resolve;
      });
    });

    const client = newClient();
    // 目标账号 b 预先有非 not_found 快照，确保无去重时第二次 invalidateQueries 会触发 cancelRefetch 重发请求
    client.setQueryData(
      ["agy_oauth", "quota", "b"],
      justQueried(
        viewOf(
          makeQuota({
            tiers: [
              {
                name: "agy_gemini_five_hour",
                utilization: 50,
                resetsAt: null,
              },
            ],
          }),
        ),
      ),
    );

    render(
      <>
        <AgyCard accountId="a" isCurrent />
        <AgyCard accountId="b" isCurrent={false} />
      </>,
      { wrapper: wrapperFor(client) },
    );

    expect(await screen.findByTitle(/Gemini 5 小时 90%/)).toBeInTheDocument();
    expect(screen.getByTitle(/Gemini 5 小时 50%/)).toBeInTheDocument();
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
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledWith("b", "auto");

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

    expect(await screen.findByTitle(/Gemini 5 小时 80%/)).toBeInTheDocument();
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

    let resolveQuotaB!: (quota: SubscriptionQuota) => void;
    mocks.getAgyAccountQuota.mockImplementation((id: string) => {
      if (id === "b") {
        return new Promise<SubscriptionQuota>((resolve) => {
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
      justQueried(
        viewOf(
          makeQuota({
            tiers: [
              {
                name: "agy_gemini_five_hour",
                utilization: 50,
                resetsAt: null,
              },
            ],
          }),
        ),
      ),
    );
    client.setQueryData(
      ["agy_oauth", "quota", "c"],
      justQueried(
        viewOf(
          makeQuota({
            tiers: [
              {
                name: "agy_gemini_five_hour",
                utilization: 60,
                resetsAt: null,
              },
            ],
          }),
        ),
      ),
    );

    function Observers() {
      useQuery(agyAuthStatusQuery);
      const b = useAgyUsedPercent("b");
      const c = useAgyUsedPercent("c");
      return (
        <span>
          {b ?? "none"}/{c ?? "none"}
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
      expect(mocks.getAgyAccountQuota).toHaveBeenCalledWith("b", "auto"),
    );
    expect(mocks.authGetStatus).toHaveBeenCalledTimes(1);
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(1);

    // 首次聚焦的 b 额度查询仍在挂起期间，再次聚焦（外部已切到 c）不能被吞掉
    await act(async () => {
      await syncAgyLoginOnWindowFocus(client);
    });

    expect(mocks.authGetStatus).toHaveBeenCalledTimes(2);
    expect(mocks.getAgyAccountQuota).toHaveBeenCalledTimes(2);
    expect(mocks.getAgyAccountQuota).toHaveBeenLastCalledWith("c", "auto");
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

  it("hides current account quota column instead of showing not_found retry when Enterprise Gateway is in use without a snapshot", async () => {
    mocks.getSettings.mockResolvedValue({});
    mocks.getAgyAccountQuota.mockResolvedValue({
      ...NOT_FOUND_QUOTA,
      failureKind: "unavailable",
    });

    const { container } = render(
      <AgyAccountQuota accountId="a" login="a@example.com" isCurrent />,
      { wrapper: wrapperFor(newClient()) },
    );

    await waitFor(() =>
      expect(mocks.getAgyAccountQuota).toHaveBeenCalledWith("a", "auto"),
    );
    await waitFor(() => expect(container).toBeEmptyDOMElement());
    expect(
      screen.queryByText(zh.authCenter.agy.quotaNotFound),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "刷新 a@example.com 的额度" }),
    ).not.toBeInTheDocument();
  });

  it("still shows stored snapshot when Enterprise Gateway is in use", async () => {
    mocks.getSettings.mockResolvedValue({});
    mocks.getAgyAccountQuota.mockResolvedValue({
      ...makeQuota({ queriedAt: null }),
      failureKind: "unavailable",
    });

    render(<AgyAccountQuota accountId="a" login="a@example.com" isCurrent />, {
      wrapper: wrapperFor(newClient()),
    });

    expect(await screen.findByText("剩余 70%")).toBeInTheDocument();
    expect(
      screen.queryByText(zh.authCenter.agy.quotaNotFound),
    ).not.toBeInTheDocument();
  });
});
