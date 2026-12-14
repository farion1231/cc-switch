import type { ReactElement } from "react";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { WorkBuddyAccountSection } from "@/components/settings/auth/WorkBuddyAccountSection";
import { RefreshAllQuotaButton } from "@/components/settings/auth/RefreshAllQuotaButton";
import { WorkBuddyQuotaFooter } from "@/components/providers/WorkBuddyQuotaFooter";
import type { Provider } from "@/types";

import type { WorkBuddyEdition } from "@/config/workbuddy";

const mocks = vi.hoisted(() => ({
  edition: "cn" as WorkBuddyEdition,
  useManagedAuth: vi.fn(),
  liveState: vi.fn(),
  importCurrent: vi.fn(),
  prepareNewLogin: vi.fn(),
  openApp: vi.fn(),
  setDefault: vi.fn(),
  quota: vi.fn(),
  lastQuota: vi.fn(),
  authGetStatus: vi.fn(),
  toastSuccess: vi.fn(),
  toastError: vi.fn(),
  toastWarning: vi.fn(),
  toastInfo: vi.fn(),
}));

vi.mock("@/hooks/useWorkBuddyEdition", () => ({
  useWorkBuddyEdition: () => mocks.edition,
}));

vi.mock("@/lib/toast", () => ({
  toast: {
    success: mocks.toastSuccess,
    error: mocks.toastError,
    warning: mocks.toastWarning,
    info: mocks.toastInfo,
  },
}));

vi.mock("@/components/providers/forms/hooks/useManagedAuth", () => ({
  useManagedAuth: mocks.useManagedAuth,
}));
vi.mock("@/lib/api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/api")>();
  return {
    ...actual,
    authApi: {
      ...actual.authApi,
      workbuddyAccountLiveState: mocks.liveState,
      workbuddyAccountImportCurrent: mocks.importCurrent,
      workbuddyAccountPrepareNewLogin: mocks.prepareNewLogin,
      workbuddyAccountOpenApp: mocks.openApp,
      authSetDefaultAccount: mocks.setDefault,
      authGetStatus: mocks.authGetStatus,
      workbuddyAccountQuota: mocks.quota,
      workbuddyAccountLastQuota: mocks.lastQuota,
    },
  };
});

const renderWithClient = (ui: ReactElement) =>
  render(
    <QueryClientProvider
      client={
        new QueryClient({
          defaultOptions: {
            queries: { retry: false },
            mutations: { retry: false },
          },
        })
      }
    >
      {ui}
    </QueryClientProvider>,
  );

const baseAuth = () => ({
  accounts: [] as unknown[],
  defaultAccountId: null as string | null,
  isStatusSuccess: true,
  isStatusError: false,
  isRemovingAccount: false,
  removeAccount: vi.fn(),
  logout: vi.fn(),
  refetchStatus: vi.fn(),
});

const account = (id: string, extra: Record<string, unknown> = {}) => ({
  id,
  provider: "workbuddy_account",
  login: id,
  avatar_url: null,
  authenticated_at: 0,
  is_default: false,
  github_domain: "workbuddy",
  requires_reauth: false,
  ...extra,
});

const live = (patch: Record<string, unknown> = {}) => ({
  edition: mocks.edition,
  installed: true,
  running: false,
  signedIn: true,
  recognized: true,
  imported: true,
  ...patch,
});

describe("WorkBuddyAccountSection", () => {
  beforeEach(() => {
    for (const [key, mock] of Object.entries(mocks)) {
      if (key !== "edition" && typeof mock === "function") mock.mockReset();
    }
    mocks.edition = "cn";
    mocks.liveState.mockImplementation(async () => live());
    mocks.openApp.mockResolvedValue(undefined);
    mocks.lastQuota.mockResolvedValue(null);
    mocks.authGetStatus.mockResolvedValue({
      provider: "workbuddy_account",
      authenticated: true,
      default_account_id: "u-1",
      accounts: [],
    });
    mocks.quota.mockResolvedValue({
      snapshot: null,
      current: false,
      unavailable: "not_current",
      error: null,
    });
  });

  it("shows local snapshots and disables refresh when WorkBuddy is not running or account is non-current", async () => {
    const auth = baseAuth();
    auth.accounts = [account("u-1"), account("u-2")];
    auth.defaultAccountId = "u-1";
    mocks.useManagedAuth.mockReturnValue(auth);
    mocks.lastQuota.mockImplementation(async (id: string) =>
      id === "u-1"
        ? {
            planName: "体验版",
            isPaid: false,
            total: 1500,
            remaining: 750,
            used: 750,
            queriedAt: Date.now() - 60_000,
          }
        : null,
    );
    renderWithClient(<WorkBuddyAccountSection />);

    // 套餐在账号第二行（与其他服务一致），额度列只写积分，不重复套餐
    const meter = await screen.findByRole("meter", {
      name: "workbuddy.quota.credits: 750",
    });
    expect(await screen.findByText(/体验版/)).toBeInTheDocument();
    expect(meter.closest("[title]")?.getAttribute("title")).toContain(
      "workbuddy.quota.staleNotRunning",
    );
    // 没查到过的非当前账号显示低调灰字占位且不发实时查询
    expect(screen.getAllByRole("meter")).toHaveLength(1);
    expect(
      await screen.findByText("切到这个号后才能查额度"),
    ).toBeInTheDocument();
    expect(mocks.quota).not.toHaveBeenCalled();

    // 不可实时刷新时 ↻ 置灰禁用，点击不发 WBIPC、不弹 toast
    const u1Refresh = screen.getByRole("button", { name: "刷新 u-1 的额度" });
    const u2Refresh = screen.getByRole("button", { name: "刷新 u-2 的额度" });
    expect(u1Refresh).toHaveAttribute("aria-disabled", "true");
    expect(u2Refresh).toHaveAttribute("aria-disabled", "true");
    await userEvent.click(u1Refresh);
    await userEvent.click(u2Refresh);
    expect(mocks.quota).not.toHaveBeenCalled();
    expect(mocks.toastInfo).not.toHaveBeenCalled();
  });

  it("refreshes only the current WorkBuddy account while running, and skips non-current or stopped accounts in Refresh All", async () => {
    const auth = baseAuth();
    auth.accounts = [account("u-1"), account("u-2")];
    auth.defaultAccountId = "u-1";
    mocks.useManagedAuth.mockReturnValue(auth);
    mocks.liveState.mockResolvedValue(live({ running: true }));
    mocks.quota.mockResolvedValue({
      snapshot: {
        planName: "Pro",
        isPaid: true,
        total: 1500,
        remaining: 1200,
        used: 300,
        queriedAt: Date.now(),
      },
      current: true,
      unavailable: null,
      error: null,
    });
    renderWithClient(
      <>
        <RefreshAllQuotaButton />
        <WorkBuddyAccountSection />
      </>,
    );

    expect(
      await screen.findByRole("meter", {
        name: "workbuddy.quota.credits: 1,200",
      }),
    ).toBeInTheDocument();
    expect(mocks.quota).toHaveBeenCalledTimes(1);
    expect(mocks.quota).toHaveBeenCalledWith("u-1", false);

    const u1Refresh = screen.getByRole("button", { name: "刷新 u-1 的额度" });
    const u2Refresh = screen.getByRole("button", { name: "刷新 u-2 的额度" });
    expect(u1Refresh).toHaveAttribute("aria-disabled", "false");
    expect(u2Refresh).toHaveAttribute("aria-disabled", "true");

    mocks.quota.mockClear();
    await userEvent.click(u1Refresh);
    await waitFor(() => expect(mocks.quota).toHaveBeenCalledWith("u-1", true));

    // 页头「全部刷新」只刷新当前且运行中的 u-1，跳过非当前号 u-2
    mocks.quota.mockClear();
    await userEvent.click(screen.getByRole("button", { name: "全部刷新" }));
    await waitFor(() => expect(mocks.quota).toHaveBeenCalledWith("u-1", true));
    expect(mocks.quota).toHaveBeenCalledTimes(1);
  });

  it("skips WorkBuddy in Refresh All when the client is not running", async () => {
    const auth = baseAuth();
    auth.accounts = [account("u-1")];
    auth.defaultAccountId = "u-1";
    mocks.useManagedAuth.mockReturnValue(auth);
    mocks.liveState.mockResolvedValue(live({ running: false }));
    mocks.lastQuota.mockResolvedValue({
      planName: "体验版",
      isPaid: false,
      total: 1500,
      remaining: 750,
      used: 750,
      queriedAt: Date.now() - 60_000,
    });
    renderWithClient(
      <>
        <RefreshAllQuotaButton />
        <WorkBuddyAccountSection />
      </>,
    );

    await screen.findByRole("meter", {
      name: "workbuddy.quota.credits: 750",
    });
    await userEvent.click(screen.getByRole("button", { name: "全部刷新" }));
    expect(mocks.quota).not.toHaveBeenCalled();
  });

  it("shows read-only snapshot without refresh button on WorkBuddyQuotaFooter when non-current or stopped, while keeping expiry breakdown clickable", async () => {
    const now = Date.now();
    mocks.liveState.mockResolvedValue(live({ running: false }));
    mocks.authGetStatus.mockResolvedValue({
      provider: "workbuddy_account",
      authenticated: true,
      default_account_id: "u-1",
      accounts: [],
    });
    mocks.lastQuota.mockImplementation(async (id: string) =>
      id === "u-1"
        ? {
            planName: "Pro",
            isPaid: true,
            total: 1500,
            remaining: 600,
            used: 900,
            queriedAt: now - 3600_000,
            expiries: [
              { credits: 200, expiresAt: now + 2 * 86_400_000 },
              { credits: 400, expiresAt: now + 20 * 86_400_000 },
            ],
          }
        : null,
    );
    const makeProvider = (id: string): Provider => ({
      id: `p-${id}`,
      name: `WorkBuddy ${id}`,
      settingsConfig: {},
      category: "official",
      meta: {
        authBinding: {
          source: "managed_account",
          authProvider: "workbuddy_account",
          accountId: id,
        },
      },
    });

    renderWithClient(
      <>
        <WorkBuddyQuotaFooter provider={makeProvider("u-1")} />
        <WorkBuddyQuotaFooter provider={makeProvider("u-2")} />
      </>,
    );

    expect(
      await screen.findByText("workbuddy.quota.leftOf"),
    ).toBeInTheDocument();
    expect(
      await screen.findByText("切到这个号后才能查额度"),
    ).toBeInTheDocument();
    expect(mocks.quota).not.toHaveBeenCalled();
    expect(screen.queryByTestId("quota-refresh-icon")).not.toBeInTheDocument();

    // 不可实时刷新时仍保留多日期到期明细下拉弹窗
    await userEvent.click(
      screen.getByRole("button", { name: "workbuddy.quota.expiryShowAll" }),
    );
    expect(
      await screen.findByRole("dialog", {
        name: "workbuddy.quota.expiryTitle",
      }),
    ).toBeInTheDocument();
  });

  it("marks the account WorkBuddy uses", async () => {
    const auth = baseAuth();
    auth.accounts = [
      account("u-1", { account_kind: "personal" }),
      account("u-2"),
    ];
    auth.defaultAccountId = "u-1";
    mocks.useManagedAuth.mockReturnValue(auth);
    renderWithClient(<WorkBuddyAccountSection />);

    expect(mocks.useManagedAuth).toHaveBeenCalledWith(
      "workbuddy_account",
      undefined,
      undefined,
      { queryKeyScope: "cn" },
    );
    const current = screen.getByText("u-1").parentElement!;
    expect(within(current).getByText("WorkBuddy 在用")).toBeInTheDocument();
    expect(screen.getByText(/personal/)).toBeInTheDocument();
    expect(
      screen.getByText(
        "快照只在这台电脑上有效（登录凭据绑定本机），不会随云同步，换电脑后需要重新收录。",
      ),
    ).toBeInTheDocument();

    // 分组没有「删除全部账号」：只能逐个删除
    expect(
      screen.queryByRole("button", { name: "WorkBuddy 的更多操作" }),
    ).not.toBeInTheDocument();

    // 在用的号 ⋯ 里没有切换项（已经在用），只有重新登录和删除
    await userEvent.click(
      screen.getByRole("button", { name: "u-1 的更多操作" }),
    );
    expect(
      await screen.findByRole("menuitem", { name: /删除/ }),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("menuitem", { name: "重新登录" }),
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("menuitem", { name: /切换/ }),
    ).not.toBeInTheDocument();
    expect(mocks.setDefault).not.toHaveBeenCalled();
  });

  it("switches WorkBuddy to another account from its menu", async () => {
    const auth = baseAuth();
    auth.accounts = [account("u-1"), account("u-2")];
    auth.defaultAccountId = "u-1";
    mocks.useManagedAuth.mockReturnValue(auth);
    mocks.setDefault.mockResolvedValue(undefined);
    renderWithClient(<WorkBuddyAccountSection />);

    await userEvent.click(
      screen.getByRole("button", { name: "u-2 的更多操作" }),
    );
    await userEvent.click(
      await screen.findByRole("menuitem", {
        name: "切换 WorkBuddy 到这个账号",
      }),
    );

    // 和供应商列表的官方卡走同一个切号命令
    await waitFor(() =>
      expect(mocks.setDefault).toHaveBeenCalledWith("workbuddy_account", "u-2"),
    );
    expect(mocks.toastSuccess).toHaveBeenCalledWith(
      "workbuddy.official.switched",
      expect.anything(),
    );
  });

  it("asks to quit WorkBuddy before switching while it runs", async () => {
    const auth = baseAuth();
    auth.accounts = [account("u-1"), account("u-2")];
    auth.defaultAccountId = "u-1";
    mocks.useManagedAuth.mockReturnValue(auth);
    mocks.liveState.mockResolvedValue(live({ running: true }));
    renderWithClient(<WorkBuddyAccountSection />);

    await userEvent.click(
      screen.getByRole("button", { name: "u-2 的更多操作" }),
    );
    await userEvent.click(
      await screen.findByRole("menuitem", {
        name: "切换 WorkBuddy 到这个账号",
      }),
    );

    await waitFor(() =>
      expect(mocks.toastError).toHaveBeenCalledWith(
        "workbuddy.official.quitFirst",
        expect.anything(),
      ),
    );
    expect(mocks.setDefault).not.toHaveBeenCalled();
  });

  it("imports the current sign-in from the header Add account", async () => {
    mocks.useManagedAuth.mockReturnValue(baseAuth());
    mocks.importCurrent.mockResolvedValue({
      account: account("u-1"),
      created: true,
    });
    renderWithClient(<WorkBuddyAccountSection />);

    await userEvent.click(screen.getByRole("button", { name: /添加账号/ }));
    await waitFor(() => expect(mocks.importCurrent).toHaveBeenCalledOnce());
  });

  it("explains how to add another account when the current one is known", async () => {
    const auth = baseAuth();
    auth.accounts = [account("u-1")];
    auth.defaultAccountId = "u-1";
    mocks.useManagedAuth.mockReturnValue(auth);
    mocks.importCurrent.mockResolvedValue({
      account: account("u-1"),
      created: false,
    });
    mocks.prepareNewLogin.mockResolvedValue(account("u-1"));
    renderWithClient(<WorkBuddyAccountSection />);

    await userEvent.click(screen.getByRole("button", { name: /添加账号/ }));
    expect(
      await screen.findByText("当前登录的账号已在列表里（副本已更新）"),
    ).toBeInTheDocument();
    await userEvent.click(
      screen.getByRole("button", { name: "登录另一个账号" }),
    );
    await waitFor(() => expect(mocks.prepareNewLogin).toHaveBeenCalledOnce());
    await waitFor(() => expect(mocks.openApp).toHaveBeenCalledOnce());
  });

  it("offers to open WorkBuddy when it isn't signed in", async () => {
    mocks.useManagedAuth.mockReturnValue(baseAuth());
    mocks.liveState.mockResolvedValue(live({ signedIn: false }));
    mocks.importCurrent.mockRejectedValue(new Error("not signed in"));
    renderWithClient(<WorkBuddyAccountSection />);

    await userEvent.click(screen.getByRole("button", { name: /添加账号/ }));
    expect(
      await screen.findByText("WorkBuddy 当前没有登录"),
    ).toBeInTheDocument();
    await userEvent.click(
      screen.getByRole("button", { name: "打开 WorkBuddy" }),
    );
    expect(mocks.openApp).toHaveBeenCalledOnce();
  });

  it("warns while WorkBuddy is running", async () => {
    const auth = baseAuth();
    auth.accounts = [account("u-1")];
    mocks.useManagedAuth.mockReturnValue(auth);
    mocks.liveState.mockResolvedValue(live({ running: true }));
    renderWithClient(<WorkBuddyAccountSection />);

    expect(await screen.findByText("WorkBuddy 正在运行")).toBeInTheDocument();
  });

  describe("sign in again", () => {
    it("shows the inline button only on expired accounts and starts a new login for it", async () => {
      const auth = baseAuth();
      auth.accounts = [
        account("u-1", { login: "Alice", requires_reauth: true }),
        account("u-2"),
      ];
      auth.defaultAccountId = "u-2";
      mocks.useManagedAuth.mockReturnValue(auth);
      mocks.prepareNewLogin.mockResolvedValue(account("u-2"));
      renderWithClient(<WorkBuddyAccountSection />);

      // 只有过期的那行有行内按钮
      const buttons = screen.getAllByRole("button", { name: "重新登录" });
      expect(buttons).toHaveLength(1);
      await userEvent.click(buttons[0]);

      await waitFor(() =>
        expect(mocks.prepareNewLogin).toHaveBeenCalledWith("u-1"),
      );
      await waitFor(() => expect(mocks.openApp).toHaveBeenCalledOnce());
      expect(mocks.toastSuccess).toHaveBeenCalledWith(
        expect.stringContaining("请登录 Alice"),
      );
    });

    it("offers sign in again in every account's menu", async () => {
      const auth = baseAuth();
      auth.accounts = [account("u-1"), account("u-2")];
      auth.defaultAccountId = "u-1";
      mocks.useManagedAuth.mockReturnValue(auth);
      mocks.prepareNewLogin.mockResolvedValue(account("u-1"));
      renderWithClient(<WorkBuddyAccountSection />);

      expect(
        screen.queryByRole("button", { name: "重新登录" }),
      ).not.toBeInTheDocument();
      await userEvent.click(
        screen.getByRole("button", { name: "u-1 的更多操作" }),
      );
      await userEvent.click(
        await screen.findByRole("menuitem", { name: "重新登录" }),
      );
      await waitFor(() =>
        expect(mocks.prepareNewLogin).toHaveBeenCalledWith("u-1"),
      );
      await waitFor(() => expect(mocks.openApp).toHaveBeenCalledOnce());
    });

    it("explains signing in again inside WorkBuddy while it runs", async () => {
      const auth = baseAuth();
      auth.accounts = [
        account("u-1", { login: "Alice", requires_reauth: true }),
      ];
      mocks.useManagedAuth.mockReturnValue(auth);
      mocks.liveState.mockResolvedValue(live({ running: true }));
      mocks.prepareNewLogin.mockRejectedValue(
        new Error("WorkBuddy is running"),
      );
      renderWithClient(<WorkBuddyAccountSection />);

      await userEvent.click(screen.getByRole("button", { name: "重新登录" }));
      await waitFor(() =>
        expect(mocks.toastError).toHaveBeenCalledWith(
          "WorkBuddy 正在运行，没法让它停在登录页",
          expect.objectContaining({
            description: expect.stringContaining("重新登录 Alice"),
          }),
        ),
      );
      expect(mocks.openApp).not.toHaveBeenCalled();
    });

    it("reports when the same account signed in again and its snapshot was replaced", async () => {
      const auth = baseAuth();
      auth.accounts = [account("u-1", { login: "Alice" })];
      mocks.useManagedAuth.mockReturnValue(auth);
      const outcome = {
        id: 101,
        targetId: "u-1",
        targetLogin: "Alice",
        accountId: "u-1",
        login: "Alice",
        sameAccount: true,
        created: false,
      };
      mocks.liveState.mockResolvedValue({ ...live(), reauth: outcome });
      renderWithClient(<WorkBuddyAccountSection />);

      await waitFor(() =>
        expect(mocks.toastSuccess).toHaveBeenCalledWith("Alice 已重新登录。"),
      );
      expect(auth.refetchStatus).toHaveBeenCalled();
      expect(mocks.toastWarning).not.toHaveBeenCalled();
    });

    it("says a different account was added when the sign-in isn't the original one", async () => {
      const auth = baseAuth();
      auth.accounts = [account("u-1", { login: "Alice" }), account("u-3")];
      mocks.useManagedAuth.mockReturnValue(auth);
      mocks.liveState.mockResolvedValue({
        ...live(),
        reauth: {
          id: 102,
          targetId: "u-1",
          targetLogin: "Alice",
          accountId: "u-3",
          login: "u-3",
          sameAccount: false,
          created: true,
        },
      });
      renderWithClient(<WorkBuddyAccountSection />);

      await waitFor(() =>
        expect(mocks.toastWarning).toHaveBeenCalledWith(
          "登录的不是 Alice，已把 u-3 作为新账号收录。",
        ),
      );
      expect(mocks.toastSuccess).not.toHaveBeenCalled();
    });
  });

  it("renders WorkBuddy AI for the global edition and keeps switching/importing scoped", async () => {
    mocks.edition = "global";
    const auth = baseAuth();
    auth.accounts = [
      account("ai:u-ai", {
        login: "Alice AI",
        github_domain: "workbuddy-ai",
        is_default: true,
      }),
      account("ai:u-ai-2", {
        login: "Bob AI",
        github_domain: "workbuddy-ai",
      }),
    ];
    auth.defaultAccountId = "ai:u-ai";
    mocks.useManagedAuth.mockReturnValue(auth);
    mocks.setDefault.mockResolvedValue(undefined);
    mocks.liveState.mockResolvedValue(
      live({
        edition: "global",
        running: false,
        imported: false,
        uncollectedLogin: "Carol AI",
      }),
    );
    mocks.importCurrent.mockResolvedValue({
      account: account("ai:carol", {
        login: "Carol AI",
        github_domain: "workbuddy-ai",
      }),
      created: true,
    });
    renderWithClient(<WorkBuddyAccountSection />);

    expect(
      screen.getByRole("region", { name: "WorkBuddy AI" }),
    ).toBeInTheDocument();
    expect(
      await screen.findByText(
        "WorkBuddy AI 当前登着 Carol AI，还没收录到这里。",
      ),
    ).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "收录" }));
    await waitFor(() =>
      expect(mocks.importCurrent).toHaveBeenCalledWith("global"),
    );

    await userEvent.click(
      screen.getByRole("button", { name: "Bob AI 的更多操作" }),
    );
    await userEvent.click(
      await screen.findByRole("menuitem", {
        name: "切换 WorkBuddy AI 到这个账号",
      }),
    );
    await waitFor(() =>
      expect(mocks.setDefault).toHaveBeenCalledWith(
        "workbuddy_account",
        "ai:u-ai-2",
      ),
    );
  });

  it("collects the uncollected login even while the selected edition is running", async () => {
    mocks.edition = "global";
    const auth = baseAuth();
    auth.accounts = [
      account("ai:existing", {
        login: "Existing",
        github_domain: "workbuddy-ai",
      }),
    ];
    mocks.useManagedAuth.mockReturnValue(auth);
    mocks.liveState.mockResolvedValue(
      live({
        edition: "global",
        running: true,
        imported: false,
        uncollectedLogin: "Alice",
      }),
    );
    mocks.importCurrent.mockResolvedValue({
      account: account("ai:alice", { github_domain: "workbuddy-ai" }),
      created: true,
    });
    renderWithClient(<WorkBuddyAccountSection />);

    expect(
      await screen.findByText("WorkBuddy AI 正在运行"),
    ).toBeInTheDocument();
    expect(
      screen.getByText("WorkBuddy AI 当前登着 Alice，还没收录到这里。"),
    ).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "收录" }));
    await waitFor(() =>
      expect(mocks.importCurrent).toHaveBeenCalledWith("global"),
    );
    expect(mocks.importCurrent).toHaveBeenCalledTimes(1);
  });

  it("ignores reauth outcomes belonging to the other edition", async () => {
    mocks.edition = "cn";
    const auth = baseAuth();
    auth.accounts = [account("u-1")];
    mocks.useManagedAuth.mockReturnValue(auth);
    mocks.liveState.mockResolvedValue({
      ...live({ edition: "cn" }),
      reauth: {
        id: 202,
        edition: "global",
        targetId: "ai:u-1",
        targetLogin: "Alice AI",
        accountId: "ai:u-1",
        login: "Alice AI",
        sameAccount: true,
        created: false,
      },
    });
    renderWithClient(<WorkBuddyAccountSection />);

    await screen.findByText("u-1");
    expect(mocks.toastSuccess).not.toHaveBeenCalled();
    expect(mocks.toastWarning).not.toHaveBeenCalled();
  });

  it("shows a non-silent warning when the selected edition client is not detected", async () => {
    mocks.edition = "global";
    mocks.useManagedAuth.mockReturnValue(baseAuth());
    mocks.liveState.mockResolvedValue(
      live({
        edition: "global",
        installed: false,
        signedIn: false,
        recognized: false,
        imported: false,
      }),
    );
    renderWithClient(<WorkBuddyAccountSection />);

    expect(
      await screen.findByText("未检测到 WorkBuddy AI 客户端"),
    ).toBeInTheDocument();
  });

  it("does not spuriously invalidate fresh cached quota on initial mount when WorkBuddy is already running", async () => {
    const auth = baseAuth();
    auth.accounts = [account("u-1")];
    auth.defaultAccountId = "u-1";
    mocks.useManagedAuth.mockReturnValue(auth);
    mocks.liveState.mockResolvedValue(live({ running: true }));
    const now = Date.now();
    const freshSnapshot = {
      planName: "Pro",
      isPaid: true,
      total: 1500,
      remaining: 1100,
      used: 400,
      queriedAt: now - 5_000,
    };
    mocks.lastQuota.mockResolvedValue(freshSnapshot);

    const client = new QueryClient({
      defaultOptions: {
        queries: { retry: false },
        mutations: { retry: false },
      },
    });
    client.setQueryData(
      ["workbuddy-account-quota", "u-1"],
      {
        snapshot: freshSnapshot,
        current: true,
        unavailable: null,
        error: null,
      },
      { updatedAt: now - 5_000 },
    );

    render(
      <QueryClientProvider client={client}>
        <WorkBuddyAccountSection />
      </QueryClientProvider>,
    );

    expect(await screen.findByText("WorkBuddy 正在运行")).toBeInTheDocument();
    expect(
      screen.getByRole("meter", { name: "workbuddy.quota.credits: 1,100" }),
    ).toBeInTheDocument();
    expect(mocks.quota).not.toHaveBeenCalled();
  });

  it("switches WorkBuddyQuotaFooter to read-only without fake checkmark on not_signed_in race", async () => {
    const now = Date.now();
    const snapshot = {
      planName: "Pro",
      isPaid: true,
      total: 1500,
      remaining: 900,
      used: 600,
      queriedAt: now - 60_000,
    };
    mocks.liveState.mockResolvedValue(live({ running: true }));
    mocks.authGetStatus.mockResolvedValue({
      provider: "workbuddy_account",
      authenticated: true,
      default_account_id: "u-1",
      accounts: [],
    });
    mocks.lastQuota.mockResolvedValue(snapshot);
    let resolveQuota!: (value: unknown) => void;
    mocks.quota.mockImplementation(
      () =>
        new Promise((resolve) => {
          resolveQuota = resolve;
        }),
    );

    const provider: Provider = {
      id: "p-u1",
      name: "WorkBuddy u-1",
      settingsConfig: {},
      category: "official",
      meta: {
        authBinding: {
          source: "managed_account",
          authProvider: "workbuddy_account",
          accountId: "u-1",
        },
      },
    };

    renderWithClient(<WorkBuddyQuotaFooter provider={provider} />);

    // 初始先回显本地快照并挂载可刷新按钮，随后后端返回 not_signed_in 竞态
    await waitFor(() =>
      expect(screen.getByTestId("quota-refresh-icon")).toBeInTheDocument(),
    );
    expect(screen.getByText("workbuddy.quota.leftOf")).toBeInTheDocument();

    resolveQuota({
      snapshot,
      current: false,
      unavailable: "not_signed_in",
      error: null,
    });

    await waitFor(() =>
      expect(
        screen.queryByTestId("quota-refresh-icon"),
      ).not.toBeInTheDocument(),
    );
    expect(screen.getByText("workbuddy.quota.leftOf")).toBeInTheDocument();
    expect(
      screen.queryByTestId("quota-refresh-succeeded"),
    ).not.toBeInTheDocument();
  });
});
