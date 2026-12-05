import {
  QueryClient,
  QueryClientProvider,
  focusManager,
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
import {
  invalidateManagedAuthQuotaCaches,
  useClaudeAccountQuota,
  useCodexOauthQuotaByAccountId,
  useCodebuddyAccountQuota,
  useCodexOauthQuota,
} from "@/lib/query/subscription";
import { useQuotaPlan } from "@/lib/query/accountPlans";
import { useWorkBuddyAccountQuota } from "@/components/providers/workbuddyQuota";
import { useDshAccountStatus } from "@/components/providers/DshAccount";
import KimiAccountQuotaFooter from "@/components/KimiAccountQuotaFooter";
import { SubscriptionQuotaView } from "@/components/SubscriptionQuotaFooter";
import { AutoQuotaToggle } from "@/components/settings/auth/AutoQuotaToggle";
import { RefreshAllQuotaButton } from "@/components/settings/auth/RefreshAllQuotaButton";
import zh from "@/i18n/locales/zh.json";

const mocks = vi.hoisted(() => ({
  getClaudeAccountQuota: vi.fn(),
  getDshCodexQuota: vi.fn(),
  getCodexOauthQuota: vi.fn(),
  workbuddyAccountQuota: vi.fn(),
  codebuddyAccountQuota: vi.fn(),
  getSettings: vi.fn(),
  saveSettings: vi.fn(),
  dshAccountStatus: vi.fn(),
  kimiStatus: vi.fn(),
  kimiQuota: vi.fn(),
}));
vi.mock("@/lib/api/dsh", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/api/dsh")>()),
  dshApi: { accountStatus: mocks.dshAccountStatus },
}));
vi.mock("@/lib/api/kimiOAuth", () => ({
  kimiOAuthApi: { status: mocks.kimiStatus, quota: mocks.kimiQuota },
}));
vi.mock("@/lib/api/subscription", () => ({
  subscriptionApi: {
    getClaudeAccountQuota: mocks.getClaudeAccountQuota,
    getDshCodexQuota: mocks.getDshCodexQuota,
    getCodexOauthQuota: mocks.getCodexOauthQuota,
  },
}));
vi.mock("@/lib/api/settings", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/api/settings")>()),
  settingsApi: { get: mocks.getSettings, save: mocks.saveSettings },
}));
vi.mock("@/lib/api", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/api")>()),
  authApi: {
    workbuddyAccountQuota: mocks.workbuddyAccountQuota,
    codebuddyAccountQuota: mocks.codebuddyAccountQuota,
  },
  settingsApi: { get: mocks.getSettings, save: mocks.saveSettings },
}));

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
  tiers: [],
  extraUsage: null,
  error: null,
  queriedAt: 1,
};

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
    mocks.getDshCodexQuota.mockReset().mockResolvedValue(quota);
    mocks.getClaudeAccountQuota.mockReset().mockResolvedValue(quota);
    mocks.getCodexOauthQuota.mockReset().mockResolvedValue(quota);
    mocks.workbuddyAccountQuota.mockReset().mockResolvedValue({
      snapshot: null,
      current: false,
      unavailable: "not_running",
    });
    mocks.codebuddyAccountQuota.mockReset().mockResolvedValue({
      queriedAt: 1,
    });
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
    mocks.kimiQuota.mockReset().mockResolvedValue(quota);
    mocks.saveSettings.mockReset().mockResolvedValue(true);
  });

  it("queries on its own when automatic queries are on", async () => {
    mocks.getSettings.mockResolvedValue({});
    const { result } = renderHook(() => useClaudeAccountQuota("acc"), {
      wrapper: wrapperFor(newClient()),
    });
    await waitFor(() => expect(result.current.isSuccess).toBe(true));
    expect(mocks.getClaudeAccountQuota).toHaveBeenCalledTimes(1);
    expect(result.current.manualIdle).toBe(false);
  });

  it("waits for a refresh click when automatic queries are off", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    const { result } = renderHook(
      () => useClaudeAccountQuota("acc", { autoQuery: true }),
      { wrapper: wrapperFor(newClient()) },
    );
    await waitFor(() => expect(result.current.manualIdle).toBe(true));
    expect(mocks.getClaudeAccountQuota).not.toHaveBeenCalled();

    await act(async () => {
      await result.current.refetch();
    });
    expect(mocks.getClaudeAccountQuota).toHaveBeenCalledTimes(1);
    await waitFor(() => expect(result.current.data?.success).toBe(true));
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
    expect(mocks.getClaudeAccountQuota).not.toHaveBeenCalled();
    expect(result.current.manualIdle).toBe(false);
    await act(async () => resolveSettings({ officialQuotaManualOnly: true }));
    await waitFor(() => expect(result.current.manualIdle).toBe(true));
    expect(mocks.getClaudeAccountQuota).not.toHaveBeenCalled();
  });

  it("lets Refresh all query rows that wait for a manual refresh", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    function QuotaRow() {
      const { manualIdle, data } = useClaudeAccountQuota("acc");
      return (
        <span>
          {manualIdle ? "idle" : data?.success ? "loaded" : "pending"}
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
    expect(mocks.getClaudeAccountQuota).not.toHaveBeenCalled();

    fireEvent.click(
      screen.getByRole("button", { name: zh.authCenter.quota.refreshAll }),
    );
    await screen.findByText("loaded");
    expect(mocks.getClaudeAccountQuota).toHaveBeenCalledTimes(1);
  });

  it("refreshes the bound DSH Codex account on demand with its own quota cache", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    const client = newClient();
    const { result } = renderHook(
      () =>
        useCodexOauthQuotaByAccountId("acc", { useDsh: true, autoQuery: true }),
      { wrapper: wrapperFor(client) },
    );
    await waitFor(() => expect(result.current.manualIdle).toBe(true));
    expect(mocks.getDshCodexQuota).not.toHaveBeenCalled();
    render(<RefreshAllQuotaButton />, { wrapper: wrapperFor(client) });
    fireEvent.click(
      screen.getByRole("button", { name: zh.authCenter.quota.refreshAll }),
    );
    await waitFor(() => expect(result.current.data?.success).toBe(true));
    expect(mocks.getDshCodexQuota).toHaveBeenCalledTimes(1);
    expect(mocks.getDshCodexQuota).toHaveBeenCalledWith("acc");
    expect(
      client.getQueryData(["codex_oauth", "quota", "acc"]),
    ).toBeUndefined();
  });

  it("keeps two synthetic DSH accounts' quota isolated during account removal", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    mocks.getDshCodexQuota.mockImplementation(async (id: string) => ({
      ...quota,
      planName: id === "synthetic-a" ? "Plus" : "Pro",
    }));
    const client = newClient();
    const { result } = renderHook(
      () => ({
        a: useCodexOauthQuotaByAccountId("synthetic-a", { useDsh: true }),
        b: useCodexOauthQuotaByAccountId("synthetic-b", { useDsh: true }),
      }),
      { wrapper: wrapperFor(client) },
    );
    await waitFor(() =>
      expect(result.current.a.manualIdle && result.current.b.manualIdle).toBe(
        true,
      ),
    );
    await act(async () => {
      await Promise.all([
        result.current.a.refetch(),
        result.current.b.refetch(),
      ]);
    });
    await waitFor(() => {
      expect(result.current.a.data?.planName).toBe("Plus");
      expect(result.current.b.data?.planName).toBe("Pro");
    });
    await act(async () => {
      await invalidateManagedAuthQuotaCaches(client, "codex_oauth", {
        accountId: "synthetic-a",
      });
    });
    await waitFor(() => expect(result.current.a.manualIdle).toBe(true));
    expect(result.current.a.data).toBeUndefined();
    expect(result.current.b.data?.planName).toBe("Pro");
    await act(async () => {
      await invalidateManagedAuthQuotaCaches(client, "codex_oauth", {
        allAccounts: true,
      });
    });
    await waitFor(() => expect(result.current.b.manualIdle).toBe(true));
    expect(result.current.b.data).toBeUndefined();
    expect(mocks.getDshCodexQuota).toHaveBeenCalledTimes(2);
  });

  it.each([
    { options: { accountId: "acc" }, cleared: true },
    { options: { allAccounts: true }, cleared: true },
    { options: { accountId: "another-account" }, cleared: false },
    { options: undefined, cleared: false },
  ])(
    "resets only affected DSH quota after an Auth Center change: $options",
    async ({ options, cleared }) => {
      mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
      mocks.getDshCodexQuota.mockResolvedValue({ ...quota, planName: "Plus" });
      const client = newClient();
      const key = ["dsh_codex_oauth", "quota", "acc"];
      client.setQueryData(["dsh-codex-account"], "acc");
      client.setQueryData(["providers", "dsh"], { "openai-codex": {} });
      const { result } = renderHook(
        () => ({
          quota: useCodexOauthQuotaByAccountId("acc", { useDsh: true }),
          plan: useQuotaPlan(key),
        }),
        { wrapper: wrapperFor(client) },
      );
      await waitFor(() => expect(result.current.quota.manualIdle).toBe(true));
      await act(async () => {
        await result.current.quota.refetch();
      });
      await waitFor(() => expect(result.current.plan).toBe("Plus"));

      await act(async () => {
        await invalidateManagedAuthQuotaCaches(client, "codex_oauth", options);
      });
      await waitFor(() => {
        expect(result.current.quota.manualIdle).toBe(cleared);
        expect(result.current.plan).toBe(cleared ? null : "Plus");
        if (cleared) expect(result.current.quota.data).toBeUndefined();
      });
      expect(mocks.getDshCodexQuota).toHaveBeenCalledTimes(1);
      for (const key of [["dsh-codex-account"], ["providers", "dsh"]]) {
        expect(client.getQueryState(key)?.isInvalidated).toBe(
          options !== undefined,
        );
      }
    },
  );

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
      () => useWorkBuddyAccountQuota("wb-1", { autoRefresh: true }),
      { wrapper: wrapperFor(newClient()) },
    );
    await waitFor(() => expect(result.current.manualIdle).toBe(true));
    expect(mocks.workbuddyAccountQuota).not.toHaveBeenCalled();

    await act(async () => {
      await result.current.refresh();
    });
    expect(mocks.workbuddyAccountQuota).toHaveBeenCalledWith("wb-1", true);
    await waitFor(() => expect(result.current.manualIdle).toBe(false));
  });

  it("gates CodeBuddy account quota queries behind the manual-only policy", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    const { result } = renderHook(
      () => useCodebuddyAccountQuota("cb-1", "zh"),
      { wrapper: wrapperFor(newClient()) },
    );
    await waitFor(() => expect(result.current.manualIdle).toBe(true));
    expect(mocks.codebuddyAccountQuota).not.toHaveBeenCalled();

    await act(async () => {
      await result.current.refresh();
    });
    expect(mocks.codebuddyAccountQuota).toHaveBeenCalledWith(
      "cb-1",
      "zh",
      true,
    );
    await waitFor(() => expect(result.current.manualIdle).toBe(false));
  });

  it("makes Refresh all skip the WorkBuddy and CodeBuddy backend caches", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    function Rows() {
      const workbuddy = useWorkBuddyAccountQuota("wb-1");
      const codebuddy = useCodebuddyAccountQuota("cb-1", "zh");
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
    expect(mocks.workbuddyAccountQuota).toHaveBeenCalledWith("wb-1", true);
    expect(mocks.codebuddyAccountQuota).toHaveBeenCalledWith(
      "cb-1",
      "zh",
      true,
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
    render(
      <KimiAccountQuotaFooter accountId="kimi-a" name="Kimi" isCurrent />,
      {
        wrapper: wrapperFor(newClient()),
      },
    );
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(mocks.kimiQuota).not.toHaveBeenCalled();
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
    render(
      <KimiAccountQuotaFooter accountId="kimi-a" name="Kimi" isCurrent />,
      { wrapper: wrapperFor(client) },
    );
    await waitFor(() => expect(mocks.kimiStatus).toHaveBeenCalled());
    expect(mocks.kimiStatus.mock.calls).toEqual([[false]]);
    expect(mocks.kimiQuota).not.toHaveBeenCalled();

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

  it("clears the default Codex quota snapshot on account switch without auto-refetching in manual-only mode", async () => {
    mocks.getSettings.mockResolvedValue({ officialQuotaManualOnly: true });
    mocks.getCodexOauthQuota
      .mockResolvedValueOnce({
        ...quota,
        tool: "codex",
        planName: "Plus",
      })
      .mockResolvedValueOnce({
        ...quota,
        tool: "codex",
        success: false,
        error: "API error (HTTP 500)",
        planName: null,
      });

    const client = newClient();
    const { result } = renderHook(
      () => ({
        quota: useCodexOauthQuota(undefined),
        plan: useQuotaPlan(["codex_oauth", "quota", "default"]),
      }),
      { wrapper: wrapperFor(client) },
    );

    await waitFor(() => expect(result.current.quota.manualIdle).toBe(true));
    expect(mocks.getCodexOauthQuota).not.toHaveBeenCalled();

    await act(async () => {
      await result.current.quota.refetch();
    });
    await waitFor(() => expect(result.current.quota.data?.success).toBe(true));
    expect(result.current.plan).toBe("Plus");
    expect(result.current.quota.manualIdle).toBe(false);

    await act(async () => {
      await invalidateManagedAuthQuotaCaches(client, "codex_oauth");
    });

    expect(result.current.quota.data).toBeUndefined();
    expect(result.current.quota.manualIdle).toBe(true);
    expect(result.current.plan).toBeNull();
    expect(mocks.getCodexOauthQuota).toHaveBeenCalledTimes(1);

    await act(async () => {
      await result.current.quota.refetch();
    });
    await waitFor(() => expect(result.current.quota.data?.success).toBe(false));
    expect(result.current.quota.data?.error).toBe("API error (HTTP 500)");
    expect(result.current.plan).toBeNull();
  });
});
