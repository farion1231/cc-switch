import {
  QueryClient,
  QueryClientProvider,
  focusManager,
  useQuery,
} from "@tanstack/react-query";
import {
  act,
  fireEvent,
  render,
  renderHook,
  screen,
  waitFor,
} from "@testing-library/react";
import type { ReactNode } from "react";
import { createInstance } from "i18next";
import { I18nextProvider, initReactI18next } from "react-i18next";
import { beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { invalidateManagedAuthQuotaCaches } from "@/lib/query/subscription";
import { refreshQuotaManually } from "@/lib/query/quotaPolicy";
import {
  useSourceQuotaView,
  type UseQuotaViewOptions,
} from "@/lib/query/quotaView";
import { useQuotaPlan } from "@/lib/query/accountPlans";
import { useDshAccountStatus } from "@/components/providers/DshAccount";
import { providersQueryOptions } from "@/lib/query/queries";
import { useProviderCardInfo } from "@/lib/query/quotaSource";
import { providersApi } from "@/lib/api/providers";
import { PLAIN_IDENTITY, quotaSource } from "../utils/quotaSource";
import type { QuotaAccountService } from "@/lib/api/subscription";
import { SubscriptionQuotaView } from "../utils/SubscriptionQuotaView";
import { ProviderQuotaFooter } from "@/components/quota/ProviderQuotaFooter";
import { AutoQuotaToggle } from "@/components/settings/auth/AutoQuotaToggle";
import {
  parseQuotaIntervalInput,
  QuotaIntervalSetting,
} from "@/components/settings/auth/QuotaIntervalSetting";
import { RefreshAllQuotaButton } from "@/components/settings/auth/RefreshAllQuotaButton";
import zh from "@/i18n/locales/zh.json";
import { quotaViewOfRaw } from "../utils/quotaRawCases";
import { quotaViewScenario } from "../utils/quotaView";

const mocks = vi.hoisted(() => ({
  getSourceQuotaView: vi.fn(),
  getSettings: vi.fn(),
  saveSettings: vi.fn(),
  dshAccountStatus: vi.fn(),
  kimiStatus: vi.fn(),
}));
vi.mock("@/lib/api/dsh", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/api/dsh")>()),
  dshApi: { accountStatus: mocks.dshAccountStatus },
}));
vi.mock("@/lib/api/kimiOAuth", () => ({
  kimiOAuthApi: { status: mocks.kimiStatus },
}));
vi.mock("@/lib/api/subscription", () => ({
  subscriptionApi: { getSourceQuotaView: mocks.getSourceQuotaView },
}));
vi.mock("@/lib/api/settings", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/api/settings")>()),
  settingsApi: { get: mocks.getSettings, save: mocks.saveSettings },
}));
vi.mock("@/lib/api", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/api")>()),
  settingsApi: { get: mocks.getSettings, save: mocks.saveSettings },
}));

/** 授权中心一个账号的来源键 */
const account = (service: QuotaAccountService, accountId: string) =>
  ({ kind: "account", service, accountId }) as const;

/** 账号额度的查询（卡片、账号行用的都是它） */
const useAccountQuota = (
  service: QuotaAccountService,
  accountId: string,
  options?: UseQuotaViewOptions,
) => useSourceQuotaView(account(service, accountId), options);
const useClaudeAccountQuota = (
  accountId: string,
  options?: UseQuotaViewOptions,
) => useAccountQuota("claude", accountId, options);

/** 这个账号的额度命令最后一次是谁发起的 */
const lastTrigger = (service: QuotaAccountService, accountId: string) =>
  mocks.getSourceQuotaView.mock.calls
    .filter(([key]) => key.service === service && key.accountId === accountId)
    .at(-1)?.[1];

const i18n = createInstance();
beforeAll(async () => {
  await i18n.use(initReactI18next).init({
    lng: "zh",
    resources: { zh: { translation: zh } },
    interpolation: { escapeValue: false },
  });
});

const quota = {
  tool: "claude",
  credentialStatus: "valid",
  credentialMessage: null,
  success: true,
  tiers: [{ name: "five_hour", utilization: 12, resetsAt: null }],
  extraUsage: null,
  error: null,
  queriedAt: 1,
};
/** 后端替上面这份结果算出的展示模型 */
const view = () => quotaViewOfRaw("subscription", quota);
const reply = (model = view()) => ({ view: model, plan: null });

/** Kimi 官方账号卡的额度区（登记表里 `kimi` 这一条）：它顺带查账号状态拿昵称 */
const KimiCard = () => (
  <ProviderQuotaFooter
    appId="kimi"
    provider={{ id: "kimi-a", name: "Kimi", settingsConfig: {} }}
    source={quotaSource({ kind: "kimi", accountId: "kimi-a" }, 5)}
    isCurrent
  />
);

function wrapperFor(client: QueryClient) {
  return ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={client}>
      <I18nextProvider i18n={i18n}>{children}</I18nextProvider>
    </QueryClientProvider>
  );
}

const newClient = () =>
  new QueryClient({ defaultOptions: { queries: { retry: false } } });

describe("manual-only official quota (#8990)", () => {
  beforeEach(() => {
    mocks.getSourceQuotaView
      .mockReset()
      .mockImplementation(async ({ service }: { service: string }) =>
        // WorkBuddy 没在运行、这个号也没查到过
        reply(
          service === "workbuddy"
            ? quotaViewScenario("workbuddyNotRunningOther")
            : service === "codebuddy"
              ? quotaViewScenario("codebuddyPaid")
              : view(),
        ),
      );
    mocks.getSettings.mockReset();
    mocks.dshAccountStatus.mockReset().mockResolvedValue({
      signedIn: true,
      expired: false,
      wallets: [],
      bonusWallets: [],
    });
    mocks.kimiStatus.mockReset().mockResolvedValue({
      accounts: [],
      currentAccountId: null,
      primaryHidden: false,
    });
    mocks.saveSettings.mockReset().mockResolvedValue(true);
  });

  it("queries on its own when automatic queries are on", async () => {
    mocks.getSettings.mockResolvedValue({});
    const { result } = renderHook(() => useClaudeAccountQuota("acc"), {
      wrapper: wrapperFor(newClient()),
    });
    await waitFor(() => expect(result.current.isSuccess).toBe(true));
    expect(mocks.getSourceQuotaView).toHaveBeenCalledTimes(1);
    expect(result.current.manualIdle).toBe(false);
  });

  it("waits for a refresh click when automatic queries are off", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    const { result } = renderHook(
      () => useClaudeAccountQuota("acc", { autoQuery: true }),
      { wrapper: wrapperFor(newClient()) },
    );
    await waitFor(() => expect(result.current.manualIdle).toBe(true));
    expect(mocks.getSourceQuotaView).not.toHaveBeenCalled();

    await act(async () => {
      await result.current.refetch();
    });
    expect(mocks.getSourceQuotaView).toHaveBeenCalledTimes(1);
    await waitFor(() => expect(result.current.data?.status).toBe("lines"));
    expect(result.current.manualIdle).toBe(false);
  });

  it("does not query before the setting has been read", async () => {
    let resolveSettings: (value: unknown) => void = () => {};
    mocks.getSettings.mockReturnValue(
      new Promise((resolve) => {
        resolveSettings = resolve;
      }),
    );
    const { result } = renderHook(() => useClaudeAccountQuota("acc"), {
      wrapper: wrapperFor(newClient()),
    });
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(mocks.getSourceQuotaView).not.toHaveBeenCalled();
    expect(result.current.manualIdle).toBe(false);
    await act(async () => resolveSettings({ officialQuotaManualOnly: true }));
    await waitFor(() => expect(result.current.manualIdle).toBe(true));
    expect(mocks.getSourceQuotaView).not.toHaveBeenCalled();
  });

  it("lets Refresh all query rows that wait for a manual refresh", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    function QuotaRow() {
      const { manualIdle, data } = useClaudeAccountQuota("acc");
      return (
        <span>
          {manualIdle
            ? "idle"
            : data?.status === "lines"
              ? "loaded"
              : "pending"}
        </span>
      );
    }
    render(
      <>
        <QuotaRow />
        <RefreshAllQuotaButton />
      </>,
      { wrapper: wrapperFor(newClient()) },
    );
    await screen.findByText("idle");
    expect(mocks.getSourceQuotaView).not.toHaveBeenCalled();

    fireEvent.click(
      screen.getByRole("button", { name: zh.authCenter.quota.refreshAll }),
    );
    await screen.findByText("loaded");
    expect(mocks.getSourceQuotaView).toHaveBeenCalledTimes(1);
  });

  it("marks only the refreshed query as manual while its refresh is in flight", async () => {
    mocks.getSettings.mockResolvedValue({});
    let release: () => void = () => {};
    let hold = false;
    mocks.getSourceQuotaView.mockImplementation(
      ({ accountId }: { accountId: string }) =>
        accountId === "slow" && hold
          ? new Promise((resolve) => {
              release = () => resolve(reply());
            })
          : Promise.resolve(reply()),
    );
    const client = newClient();
    const wrapper = wrapperFor(client);
    const slow = renderHook(() => useClaudeAccountQuota("slow"), { wrapper });
    await waitFor(() => expect(slow.result.current.isSuccess).toBe(true));
    expect(lastTrigger("claude", "slow")).toBe("auto");

    // 用户点了这一行的刷新，请求还没回来
    hold = true;
    let refreshing: Promise<unknown> = Promise.resolve();
    act(() => {
      refreshing = slow.result.current.refetch();
    });
    await waitFor(() => expect(lastTrigger("claude", "slow")).toBe("manual"));

    // 这期间另一行自己发起的查询不是用户点的
    const other = renderHook(() => useClaudeAccountQuota("other"), { wrapper });
    await waitFor(() => expect(other.result.current.isSuccess).toBe(true));
    expect(lastTrigger("claude", "other")).toBe("auto");

    await act(async () => {
      release();
      await refreshing;
    });
    // 刷新结束后，这一行自己再发的请求也回到 auto
    hold = false;
    await act(async () => {
      await client.refetchQueries({
        queryKey: ["claude_official", "quota", "slow"],
      });
    });
    expect(lastTrigger("claude", "slow")).toBe("auto");
  });

  it("clears the manual mark when the refresh throws or is cancelled", async () => {
    mocks.getSettings.mockResolvedValue({});
    const client = newClient();
    const queryKey = ["claude_official", "quota", "acc"];
    const { result } = renderHook(() => useClaudeAccountQuota("acc"), {
      wrapper: wrapperFor(client),
    });
    await waitFor(() => expect(result.current.isSuccess).toBe(true));

    await expect(
      refreshQuotaManually([queryKey], () => Promise.reject(new Error("boom"))),
    ).rejects.toThrow("boom");
    // 请求发出去之后被取消（卸载、再次刷新）
    await refreshQuotaManually([queryKey], async () => {
      const fetching = client.refetchQueries({ queryKey });
      await client.cancelQueries({ queryKey });
      await fetching;
    });
    // 同一个键同时被两处刷新：先结束的那个不把另一个的标记带走
    let releaseOuter: () => void = () => {};
    const outer = refreshQuotaManually(
      [queryKey],
      () => new Promise<void>((resolve) => (releaseOuter = resolve)),
    );
    await refreshQuotaManually([queryKey], async () => {});
    mocks.getSourceQuotaView.mockClear();
    await act(async () => {
      await client.refetchQueries({ queryKey });
    });
    expect(lastTrigger("claude", "acc")).toBe("manual");
    releaseOuter();
    await outer;

    mocks.getSourceQuotaView.mockClear();
    await act(async () => {
      await client.refetchQueries({ queryKey });
    });
    expect(lastTrigger("claude", "acc")).toBe("auto");
  });

  it("shows a refresh hint instead of nothing while idle", () => {
    const refetch = vi.fn();
    render(
      <I18nextProvider i18n={i18n}>
        <SubscriptionQuotaView
          quota={undefined}
          loading={false}
          refetch={refetch}
          inline
          idle
        />
      </I18nextProvider>,
    );
    expect(screen.getByText(zh.quota.manualIdle)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button"));
    expect(refetch).toHaveBeenCalled();
  });

  it("keeps the idle placeholder spinning during the initial manual fetch", () => {
    const refetch = vi.fn(() => new Promise(() => {}));
    const { rerender } = render(
      <I18nextProvider i18n={i18n}>
        <SubscriptionQuotaView
          quota={undefined}
          loading={false}
          refetch={refetch}
          inline
          idle
        />
      </I18nextProvider>,
    );
    fireEvent.click(screen.getByRole("button"));
    rerender(
      <I18nextProvider i18n={i18n}>
        <SubscriptionQuotaView
          quota={undefined}
          loading
          refetch={refetch}
          inline
          idle
        />
      </I18nextProvider>,
    );
    expect(screen.getByText(zh.quota.manualIdle)).toBeInTheDocument();
    const button = screen.getByRole("button");
    expect(button).toHaveAttribute("aria-busy", "true");
    expect(button).toHaveAttribute("aria-disabled", "true");
    expect(screen.getByTestId("quota-refresh-icon")).toHaveClass(
      "motion-safe:animate-spin",
    );
  });

  it("gates WorkBuddy account quota queries behind the manual-only policy", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    const { result } = renderHook(
      () =>
        useAccountQuota("workbuddy", "wb-1", {
          autoQuery: true,
          autoQueryIntervalMinutes: 5,
          retries: 0,
        }),
      { wrapper: wrapperFor(newClient()) },
    );
    await waitFor(() => expect(result.current.manualIdle).toBe(true));
    expect(mocks.getSourceQuotaView).not.toHaveBeenCalled();

    await act(async () => {
      await result.current.refetch();
    });
    expect(mocks.getSourceQuotaView).toHaveBeenCalledWith(
      account("workbuddy", "wb-1"),
      "manual",
      { lang: undefined },
    );
    await waitFor(() => expect(result.current.manualIdle).toBe(false));
  });

  it("gates CodeBuddy account quota queries behind the manual-only policy", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    const { result } = renderHook(
      () => useAccountQuota("codebuddy", "cb-1", { lang: "zh" }),
      { wrapper: wrapperFor(newClient()) },
    );
    await waitFor(() => expect(result.current.manualIdle).toBe(true));
    expect(mocks.getSourceQuotaView).not.toHaveBeenCalled();

    await act(async () => {
      await result.current.refetch();
    });
    expect(mocks.getSourceQuotaView).toHaveBeenCalledWith(
      account("codebuddy", "cb-1"),
      "manual",
      { lang: "zh" },
    );
    await waitFor(() => expect(result.current.manualIdle).toBe(false));
  });

  it("makes Refresh all skip the WorkBuddy and CodeBuddy backend caches", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    function Rows() {
      const workbuddy = useAccountQuota("workbuddy", "wb-1", { retries: 0 });
      const codebuddy = useAccountQuota("codebuddy", "cb-1", { lang: "zh" });
      return (
        <span>
          {workbuddy.manualIdle || codebuddy.manualIdle ? "idle" : "loaded"}
        </span>
      );
    }
    render(
      <>
        <Rows />
        <RefreshAllQuotaButton />
      </>,
      { wrapper: wrapperFor(newClient()) },
    );
    await screen.findByText("idle");

    fireEvent.click(
      screen.getByRole("button", { name: zh.authCenter.quota.refreshAll }),
    );
    await screen.findByText("loaded");
    expect(lastTrigger("workbuddy", "wb-1")).toBe("manual");
    expect(lastTrigger("codebuddy", "cb-1")).toBe("manual");
    expect(mocks.getSourceQuotaView).toHaveBeenCalledWith(
      account("codebuddy", "cb-1"),
      "manual",
      { lang: "zh" },
    );
  });

  it("saves the Auth Center switch into settings", async () => {
    mocks.getSettings.mockResolvedValue({ language: "zh" });
    render(<AutoQuotaToggle />, { wrapper: wrapperFor(newClient()) });
    const toggle = await screen.findByRole("switch", {
      name: zh.authCenter.autoQuota.title,
    });
    await waitFor(() => expect(toggle).toBeEnabled());
    expect(toggle).toBeChecked();
    fireEvent.click(toggle);
    await waitFor(() =>
      expect(mocks.saveSettings).toHaveBeenCalledWith({
        language: "zh",
        officialQuotaManualOnly: true,
      }),
    );
  });

  // `dsh_account_status(remote)` and `kimi_oauth_status(identify)` only contact
  // DeepSeek / Kimi when their flag is true.
  it("keeps the DeepSeek balance query off the network until a refresh click", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    const { result } = renderHook(() => useDshAccountStatus(), {
      wrapper: wrapperFor(newClient()),
    });
    await waitFor(() => expect(result.current.data?.signedIn).toBe(true));
    expect(mocks.dshAccountStatus.mock.calls).toEqual([[false]]);

    await act(async () => {
      await result.current.refresh();
    });
    expect(mocks.dshAccountStatus).toHaveBeenLastCalledWith(true);
  });

  it("queries the DeepSeek balance on its own when automatic queries are on", async () => {
    mocks.getSettings.mockResolvedValue({});
    const { result } = renderHook(() => useDshAccountStatus(), {
      wrapper: wrapperFor(newClient()),
    });
    await waitFor(() => expect(result.current.data?.signedIn).toBe(true));
    expect(mocks.dshAccountStatus.mock.calls).toEqual([[true]]);
  });

  it("lets Refresh all query the DeepSeek balance when automatic queries are off", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    function Row() {
      const { data } = useDshAccountStatus();
      return <span>{data ? "shown" : "pending"}</span>;
    }
    render(
      <>
        <Row />
        <RefreshAllQuotaButton />
      </>,
      { wrapper: wrapperFor(newClient()) },
    );
    await screen.findByText("shown");
    fireEvent.click(
      screen.getByRole("button", { name: zh.authCenter.quota.refreshAll }),
    );
    await waitFor(() =>
      expect(mocks.dshAccountStatus).toHaveBeenLastCalledWith(true),
    );
  });

  it("does not ask Kimi for account identities from a card while automatic queries are off", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    render(<KimiCard />, {
      wrapper: wrapperFor(newClient()),
    });
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(mocks.getSourceQuotaView).not.toHaveBeenCalled();
    for (const call of mocks.kimiStatus.mock.calls)
      expect(call).toEqual([false]);
  });

  it("queries the DeepSeek balance when automatic queries are turned back on", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    mocks.dshAccountStatus.mockImplementation(async (remote: boolean) => ({
      signedIn: true,
      expired: false,
      wallets: [],
      bonusWallets: [],
      queried: remote,
    }));
    const client = newClient();
    const { result } = renderHook(() => useDshAccountStatus(), {
      wrapper: wrapperFor(client),
    });
    await waitFor(() => expect(result.current.data?.queried).toBe(false));
    expect(mocks.dshAccountStatus.mock.calls).toEqual([[false]]);

    mocks.getSettings.mockResolvedValue({});
    await act(async () => {
      await client.invalidateQueries({ queryKey: ["settings"] });
    });

    await waitFor(() => expect(result.current.data?.queried).toBe(true));
    expect(mocks.dshAccountStatus).toHaveBeenCalledWith(true);
  });

  it("asks Kimi for account identities when automatic queries are turned back on", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    const client = newClient();
    render(<KimiCard />, { wrapper: wrapperFor(client) });
    await waitFor(() => expect(mocks.kimiStatus).toHaveBeenCalled());
    expect(mocks.kimiStatus.mock.calls).toEqual([[false]]);
    expect(mocks.getSourceQuotaView).not.toHaveBeenCalled();

    mocks.getSettings.mockResolvedValue({});
    await act(async () => {
      await client.invalidateQueries({ queryKey: ["settings"] });
    });

    await waitFor(() => expect(mocks.kimiStatus).toHaveBeenCalledWith(true));
  });

  it("updates the DeepSeek login state on window focus when automatic queries are off", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    mocks.dshAccountStatus.mockResolvedValue({
      signedIn: true,
      expired: false,
      wallets: [],
      bonusWallets: [],
      queried: false,
    });
    focusManager.setFocused(true);
    try {
      const { result } = renderHook(() => useDshAccountStatus(), {
        wrapper: wrapperFor(newClient()),
      });
      await waitFor(() => expect(result.current.data?.signedIn).toBe(true));
      expect(mocks.dshAccountStatus.mock.calls).toEqual([[false]]);

      mocks.dshAccountStatus.mockResolvedValue({
        signedIn: false,
        expired: false,
        wallets: [],
        bonusWallets: [],
        queried: false,
      });
      act(() => focusManager.setFocused(false));
      act(() => focusManager.setFocused(true));

      await waitFor(() => expect(result.current.data?.signedIn).toBe(false));
      expect(mocks.dshAccountStatus.mock.calls).toEqual([[false], [false]]);
    } finally {
      focusManager.setFocused(undefined);
    }
  });

  it("keeps a manually queried DeepSeek balance across a local login refresh", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    const local = {
      signedIn: true,
      expired: false,
      issuer: "https://platform.deepseek.com",
      grantFingerprint: "fp-a",
      profile: null,
      wallets: [],
      bonusWallets: [],
      queried: false,
    };
    const remote = {
      ...local,
      queried: true,
      profile: { id: "u1", name: "Jason", contact: null, avatarUrl: null },
      wallets: [{ currency: "CNY", balance: "10.00" }],
    };
    mocks.dshAccountStatus.mockImplementation(async (remoteQuery: boolean) =>
      remoteQuery ? remote : local,
    );
    focusManager.setFocused(true);
    try {
      const { result } = renderHook(() => useDshAccountStatus(), {
        wrapper: wrapperFor(newClient()),
      });
      await waitFor(() => expect(result.current.data?.signedIn).toBe(true));
      await act(async () => {
        await result.current.refresh();
      });
      await waitFor(() => expect(result.current.data?.queried).toBe(true));
      expect(result.current.data?.wallets).toEqual([
        { currency: "CNY", balance: "10.00" },
      ]);

      act(() => focusManager.setFocused(false));
      act(() => focusManager.setFocused(true));
      await waitFor(() =>
        expect(mocks.dshAccountStatus.mock.calls).toEqual([
          [false],
          [true],
          [false],
        ]),
      );
      expect(result.current.data?.queried).toBe(true);
      expect(result.current.data?.profile?.name).toBe("Jason");
      expect(result.current.data?.wallets).toEqual([
        { currency: "CNY", balance: "10.00" },
      ]);
    } finally {
      focusManager.setFocused(undefined);
    }
  });

  it("drops a cached DeepSeek balance when the local login changes", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    const localA = {
      signedIn: true,
      expired: false,
      issuer: "https://platform.deepseek.com",
      grantFingerprint: "fp-a",
      profile: null,
      wallets: [],
      bonusWallets: [],
      queried: false,
    };
    const remoteA = {
      ...localA,
      queried: true,
      profile: { id: "u1", name: "Jason", contact: null, avatarUrl: null },
      wallets: [{ currency: "CNY", balance: "10.00" }],
    };
    mocks.dshAccountStatus.mockImplementation(async (remoteQuery: boolean) =>
      remoteQuery ? remoteA : localA,
    );
    focusManager.setFocused(true);
    try {
      const { result } = renderHook(() => useDshAccountStatus(), {
        wrapper: wrapperFor(newClient()),
      });
      await waitFor(() => expect(result.current.data?.signedIn).toBe(true));
      await act(async () => {
        await result.current.refresh();
      });
      await waitFor(() => expect(result.current.data?.queried).toBe(true));

      mocks.dshAccountStatus.mockResolvedValue({
        ...localA,
        grantFingerprint: "fp-b",
      });
      act(() => focusManager.setFocused(false));
      act(() => focusManager.setFocused(true));
      await waitFor(() => expect(result.current.data?.queried).toBe(false));
      expect(result.current.data?.signedIn).toBe(true);
      expect(result.current.data?.wallets).toEqual([]);
      expect(result.current.data?.profile).toBeNull();
    } finally {
      focusManager.setFocused(undefined);
    }
  });

  // 全局默认间隔和「自动查询额度」存在同一份设置里：读出来显示、改了存回去（留空＝不设，
  // 跟随各来源的默认）；存完让卡片列表重新解析，新的间隔马上生效
  it("reads and saves the global quota interval in settings", async () => {
    let stored: Record<string, unknown> = {
      language: "zh",
      officialQuotaManualOnly: true,
      quotaAutoQueryMinutes: 12,
    };
    mocks.getSettings.mockImplementation(async () => stored);
    mocks.saveSettings.mockReset().mockImplementation(async (next) => {
      stored = next;
    });
    const client = newClient();
    client.setQueryData(["providers", "claude"], { cards: {} });
    // 缓存着的一份额度模型：带着旧间隔
    const cachedView = ["codex_oauth", "quota", "acct-1"];
    client.setQueryData(cachedView, { ...view(), refreshMinutes: 12 });
    render(<QuotaIntervalSetting />, { wrapper: wrapperFor(client) });
    const input = await screen.findByRole("textbox", {
      name: zh.authCenter.quotaInterval.title,
    });
    await waitFor(() => expect(input).toHaveValue("12"));

    fireEvent.change(input, { target: { value: "3" } });
    fireEvent.blur(input);
    await waitFor(() =>
      expect(mocks.saveSettings).toHaveBeenLastCalledWith({
        language: "zh",
        officialQuotaManualOnly: true,
        quotaAutoQueryMinutes: 3,
      }),
    );
    await waitFor(() => expect(input).toHaveValue("3"));
    // 卡片的间隔是后端解析来源时算的：列表重新解析
    await waitFor(() =>
      expect(client.getQueryState(["providers", "claude"])?.isInvalidated).toBe(
        true,
      ),
    );

    // 缓存着的额度模型里带的还是旧间隔：重新问一次后端，调小的间隔马上生效
    await waitFor(() =>
      expect(client.getQueryState(cachedView)?.isInvalidated).toBe(true),
    );

    // 不是 1 以上的整数：不存，改回原来的
    for (const bad of ["0", "abc", "1.5", "-2"]) {
      fireEvent.change(input, { target: { value: bad } });
      expect(input).toHaveAttribute("aria-invalid", "true");
      fireEvent.blur(input);
      await waitFor(() => expect(input).toHaveValue("3"));
    }
    expect(mocks.saveSettings).toHaveBeenCalledTimes(1);

    // 留空：不设
    fireEvent.change(input, { target: { value: "" } });
    fireEvent.blur(input);
    await waitFor(() => expect(mocks.saveSettings).toHaveBeenCalledTimes(2));
    expect(mocks.saveSettings.mock.calls[1][0].quotaAutoQueryMinutes).toBe(
      undefined,
    );
    await waitFor(() => expect(input).toHaveValue(""));

    expect(parseQuotaIntervalInput(" 15 ")).toEqual({ ok: true, minutes: 15 });
    expect(parseQuotaIntervalInput("")).toEqual({
      ok: true,
      minutes: undefined,
    });
    expect(parseQuotaIntervalInput("1441")).toEqual({ ok: false });
  });

  // 账号的额度按账号 id 缓存：账号被移除 / 登出后清掉它的快照；开着「只手动查询额度」时
  // 不因此自己重查
  it("clears a removed Codex account's quota snapshot without auto-refetching in manual-only mode", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    mocks.getSourceQuotaView
      .mockReset()
      .mockResolvedValueOnce(
        reply(quotaViewOfRaw("subscription", { ...quota, planName: "Plus" })),
      )
      .mockResolvedValueOnce(
        reply(
          quotaViewOfRaw("subscription", {
            ...quota,
            tiers: [],
            success: false,
            error: "API error (HTTP 500)",
          }),
        ),
      );

    const client = newClient();
    const { result } = renderHook(
      () => ({
        quota: useAccountQuota("codex", "acct-1"),
        plan: useQuotaPlan(["codex_oauth", "quota", "acct-1"]),
      }),
      { wrapper: wrapperFor(client) },
    );

    await waitFor(() => expect(result.current.quota.manualIdle).toBe(true));
    expect(mocks.getSourceQuotaView).not.toHaveBeenCalled();

    await act(async () => {
      await result.current.quota.refetch();
    });
    await waitFor(() =>
      expect(result.current.quota.data?.status).toBe("lines"),
    );
    expect(result.current.plan).toBe("Plus");
    expect(result.current.quota.manualIdle).toBe(false);

    await act(async () => {
      await invalidateManagedAuthQuotaCaches(client, "codex_oauth", {
        accountId: "acct-1",
      });
    });

    expect(result.current.quota.data).toBeUndefined();
    expect(result.current.quota.manualIdle).toBe(true);
    expect(result.current.plan).toBeNull();
    expect(mocks.getSourceQuotaView).toHaveBeenCalledTimes(1);

    await act(async () => {
      await result.current.quota.refetch();
    });
    await waitFor(() =>
      expect(result.current.quota.data?.status).toBe("failed"),
    );
    expect(result.current.quota.data?.failure?.message).toBe(
      "API error (HTTP 500)",
    );
    expect(result.current.plan).toBeNull();
  });

  // 没绑号的卡跟授权中心的默认账号走：换了默认账号，卡片的来源重新解析，读的是新默认
  // 账号那条缓存——不再显示旧账号的额度；开着「只手动查询额度」时也不因此自己去查
  it("an unbound Codex card stops showing the old default account's quota after the default changes", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    let backendDefault = "acct-1";
    const provider = { id: "card", name: "Codex", settingsConfig: {} };
    const getCards = vi
      .spyOn(providersApi, "getCards")
      .mockImplementation(async () => ({
        card: {
          provider,
          identity: PLAIN_IDENTITY,
          quotaSource: quotaSource(
            { kind: "codexAccount", accountId: null },
            0,
            account("codex", backendDefault),
          ),
          quotaTestSource: null,
        },
      }));
    vi.spyOn(providersApi, "getCurrent").mockResolvedValue("card");

    const client = newClient();
    const { result } = renderHook(
      () => {
        // 应用里列表由 `useProvidersQuery` 取，卡片只读这条缓存
        useQuery(providersQueryOptions("codex"));
        const key = useProviderCardInfo("codex", "card").quotaSource?.key;
        return {
          accountId: key?.kind === "account" ? key.accountId : null,
          quota: useSourceQuotaView(key?.kind === "account" ? key : null),
        };
      },
      { wrapper: wrapperFor(client) },
    );
    try {
      await waitFor(() => expect(result.current.accountId).toBe("acct-1"));
      await waitFor(() => expect(result.current.quota.manualIdle).toBe(true));
      await act(async () => {
        await result.current.quota.refetch();
      });
      await waitFor(() =>
        expect(result.current.quota.data?.status).toBe("lines"),
      );
      expect(lastTrigger("codex", "acct-1")).toBe("manual");
      const queries = mocks.getSourceQuotaView.mock.calls.length;

      // 授权中心把默认账号换成了另一个号
      backendDefault = "acct-2";
      await act(async () => {
        await invalidateManagedAuthQuotaCaches(client, "codex_oauth");
      });

      await waitFor(() => expect(result.current.accountId).toBe("acct-2"));
      expect(result.current.quota.data).toBeUndefined();
      expect(result.current.quota.manualIdle).toBe(true);
      expect(mocks.getSourceQuotaView.mock.calls.length).toBe(queries);
      // 旧账号那条缓存还在（它的账号行、绑了它的卡照常读），只是这张卡不再读它
      expect(
        client.getQueryData(["codex_oauth", "quota", "acct-1"]),
      ).toBeDefined();
    } finally {
      getCards.mockRestore();
      vi.mocked(providersApi.getCurrent).mockRestore();
    }
  });
});
