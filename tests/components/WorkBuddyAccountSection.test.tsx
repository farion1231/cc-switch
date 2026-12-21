import type { ReactElement } from "react";
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { http, HttpResponse } from "msw";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { WorkBuddyAccountSection } from "@/components/settings/auth/WorkBuddyAccountSection";
import { WorkBuddyAccountQuota } from "@/components/settings/auth/AccountQuota";
import { RefreshAllQuotaButton } from "@/components/settings/auth/RefreshAllQuotaButton";
import { WorkBuddyQuotaFooter } from "@/components/providers/WorkBuddyQuotaFooter";
import {
  WORKBUDDY_LIVE_KEY,
  workbuddyLiveKey,
  workbuddyStatusKey,
} from "@/components/providers/workbuddyOfficial";
import type { Provider } from "@/types";
import { server } from "../msw/server";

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

    // 初始先回显本地快照并挂载可刷新按钮，等首次自动查询发出后再模拟后端返回 not_signed_in 竞态
    await waitFor(() => {
      expect(screen.getByTestId("quota-refresh-icon")).toBeInTheDocument();
      expect(mocks.quota).toHaveBeenCalledTimes(1);
    });
    expect(screen.getByText("workbuddy.quota.leftOf")).toBeInTheDocument();

    // 后端已退出登录，随后触发的 status 刷新同步反映未登录状态
    mocks.authGetStatus.mockResolvedValue({
      provider: "workbuddy_account",
      authenticated: false,
      default_account_id: null,
      accounts: [],
    });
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

  it("keeps Refresh All skipped during a manual-mode not_running race and recovers after WorkBuddy restarts", async () => {
    server.use(
      http.post("http://tauri.local/get_settings", () =>
        HttpResponse.json({ officialQuotaManualOnly: true }),
      ),
    );
    let resolveRaceLiveCheck:
      | ((value: ReturnType<typeof live>) => void)
      | null = null;
    let isRunning = true;
    const auth = baseAuth();
    auth.accounts = [account("u-1")];
    auth.defaultAccountId = "u-1";
    mocks.useManagedAuth.mockReturnValue(auth);
    mocks.liveState.mockImplementation(async () =>
      live({ running: isRunning }),
    );
    mocks.authGetStatus.mockResolvedValue({
      provider: "workbuddy_account",
      authenticated: true,
      default_account_id: "u-1",
      accounts: [],
    });
    const snapshot = {
      planName: "Pro",
      isPaid: true,
      total: 1500,
      remaining: 750,
      used: 750,
      queriedAt: Date.now() - 60_000,
    };
    mocks.lastQuota.mockResolvedValue(snapshot);
    mocks.quota
      .mockImplementationOnce(async () => {
        // 竞态瞬间：客户端已退出，下一次 liveState 轮询尚未返回（挂起）
        isRunning = false;
        mocks.liveState.mockImplementationOnce(
          () =>
            new Promise((resolve) => {
              resolveRaceLiveCheck = resolve;
            }),
        );
        return {
          snapshot,
          current: true,
          unavailable: "not_running",
          error: null,
        };
      })
      .mockResolvedValueOnce({
        snapshot: {
          ...snapshot,
          remaining: 1350,
          used: 150,
          queriedAt: Date.now(),
        },
        current: true,
        unavailable: null,
        error: null,
      });

    const client = new QueryClient({
      defaultOptions: {
        queries: { retry: false },
        mutations: { retry: false },
      },
    });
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

    render(
      <QueryClientProvider client={client}>
        <RefreshAllQuotaButton />
        <WorkBuddyAccountSection />
        <WorkBuddyQuotaFooter provider={provider} />
      </QueryClientProvider>,
    );

    // 1. 手动模式初始运行中：回显本地快照，双端均可刷新，不自动拉取 WBIPC
    const rowRefresh = await screen.findByRole("button", {
      name: "刷新 u-1 的额度",
    });
    await waitFor(() =>
      expect(rowRefresh).toHaveAttribute("aria-disabled", "false"),
    );
    expect(screen.getByTestId("quota-refresh-icon")).toBeInTheDocument();
    expect(mocks.quota).not.toHaveBeenCalled();

    // 2. 竞态：客户端刚退出、liveState 尚未返回 false，用户点 ↻ 返回 unavailable: "not_running"
    await userEvent.click(rowRefresh);
    await waitFor(() =>
      expect(rowRefresh).toHaveAttribute("aria-disabled", "true"),
    );
    expect(mocks.toastInfo).toHaveBeenCalledWith(
      "workbuddy.quota.staleNotRunning",
    );
    expect(screen.queryByTestId("quota-refresh-icon")).not.toBeInTheDocument();
    expect(mocks.quota).toHaveBeenCalledTimes(1);

    // 竞态下（live 缓存仍显示旧的 running: true），「全部刷新」必须与单行 ↻ 一致跳过 WorkBuddy（meta.refreshable 口径对齐）
    await userEvent.click(screen.getByRole("button", { name: "全部刷新" }));
    expect(mocks.quota).toHaveBeenCalledTimes(1);

    // 3. 挂起的 liveState 轮询返回 running: false，随后用户重启 WorkBuddy（running: true）
    await act(async () => {
      resolveRaceLiveCheck?.(live({ running: false }));
      await Promise.resolve();
    });
    await waitFor(() =>
      expect(screen.queryByText("WorkBuddy 正在运行")).not.toBeInTheDocument(),
    );

    isRunning = true;
    await act(async () => {
      await client.invalidateQueries({ queryKey: WORKBUDDY_LIVE_KEY });
    });
    expect(await screen.findByText("WorkBuddy 正在运行")).toBeInTheDocument();

    // 4. 恢复后不再锁死：授权中心 ↻ 重新可用、卡片 ↻ 重新出现、全部刷新可重新拉取实时额度
    await waitFor(() =>
      expect(rowRefresh).toHaveAttribute("aria-disabled", "false"),
    );
    expect(await screen.findByTestId("quota-refresh-icon")).toBeInTheDocument();

    await userEvent.click(screen.getByRole("button", { name: "全部刷新" }));
    expect(
      await screen.findByRole("meter", {
        name: "workbuddy.quota.credits: 1,350",
      }),
    ).toBeInTheDocument();
    expect(mocks.quota).toHaveBeenCalledTimes(2);
  });

  it("recovers WorkBuddyQuotaFooter from a manual-mode not_running / not_current race via newer live/status timestamps even without a snapshot", async () => {
    server.use(
      http.post("http://tauri.local/get_settings", () =>
        HttpResponse.json({ officialQuotaManualOnly: true }),
      ),
    );
    const tRace = Date.now() - 10_000;
    const client = new QueryClient({
      defaultOptions: {
        queries: { retry: false },
        mutations: { retry: false },
      },
    });
    client.setQueryData(
      ["workbuddy-account-quota", "u-1"],
      {
        snapshot: null,
        current: true,
        unavailable: "not_running",
        error: null,
      },
      { updatedAt: tRace },
    );
    // 较晚的 live/status 时间戳（未经过 WorkBuddyAccountSection 的 false->true 重置）同样能解除陈旧竞态
    client.setQueryData(workbuddyLiveKey("cn"), live({ running: true }), {
      updatedAt: tRace + 5_000,
    });
    client.setQueryData(
      workbuddyStatusKey("cn"),
      {
        provider: "workbuddy_account",
        authenticated: true,
        default_account_id: "u-1",
        accounts: [],
      },
      { updatedAt: tRace + 5_000 },
    );
    mocks.liveState.mockResolvedValue(live({ running: true }));
    mocks.authGetStatus.mockResolvedValue({
      provider: "workbuddy_account",
      authenticated: true,
      default_account_id: "u-1",
      accounts: [],
    });
    mocks.lastQuota.mockResolvedValue(null);
    mocks.quota.mockResolvedValueOnce({
      snapshot: {
        planName: "Pro",
        isPaid: true,
        total: 1500,
        remaining: 1400,
        used: 100,
        queriedAt: Date.now(),
      },
      current: true,
      unavailable: null,
      error: null,
    });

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

    render(
      <QueryClientProvider client={client}>
        <WorkBuddyQuotaFooter provider={provider} />
        <RefreshAllQuotaButton />
      </QueryClientProvider>,
    );

    // 不显示陈旧的 openToQuery，恢复为手动待查占位并可被「全部刷新」触发
    expect(await screen.findByText("quota.manualIdle")).toBeInTheDocument();
    expect(
      screen.queryByText("workbuddy.quota.openToQuery"),
    ).not.toBeInTheDocument();

    await userEvent.click(screen.getByRole("button", { name: "全部刷新" }));
    expect(
      await screen.findByText("workbuddy.quota.leftOf"),
    ).toBeInTheDocument();
    expect(mocks.quota).toHaveBeenCalledTimes(1);
  });

  it("auto-fetches live quota in auto mode when a stale WorkBuddy race cache is superseded by workbuddyLiveKey without invalidateWorkBuddyQuotaCaches", async () => {
    server.use(
      http.post("http://tauri.local/get_settings", () => HttpResponse.json({})),
    );
    const client = new QueryClient({
      defaultOptions: {
        queries: { retry: false },
        mutations: { retry: false },
      },
    });
    client.setQueryData(["settings"], {});
    mocks.lastQuota.mockResolvedValue(null);
    mocks.quota
      .mockResolvedValueOnce({
        snapshot: null,
        current: true,
        unavailable: "not_running",
        error: null,
      })
      .mockResolvedValueOnce({
        snapshot: {
          planName: "Pro",
          isPaid: true,
          total: 1500,
          remaining: 1400,
          used: 100,
          queriedAt: Date.now(),
        },
        current: true,
        unavailable: null,
        error: null,
      });

    render(
      <QueryClientProvider client={client}>
        <WorkBuddyAccountQuota
          accountId="u-1"
          login="u-1"
          isCurrent
          isRunning
        />
      </QueryClientProvider>,
    );

    // 首次自动查遇到竞态 not_running
    expect(
      await screen.findByText("workbuddy.quota.openToQuery"),
    ).toBeInTheDocument();
    expect(mocks.quota).toHaveBeenCalledTimes(1);

    // 共享 live 缓存稍后直接更新为 running: true（未走 invalidateWorkBuddyQuotaCaches）
    const raceAt =
      client.getQueryState(["workbuddy-account-quota", "u-1"])?.dataUpdatedAt ??
      Date.now();
    act(() => {
      client.setQueryData(workbuddyLiveKey("cn"), live({ running: true }), {
        updatedAt: raceAt + 5_000,
      });
    });

    // 自动模式下不能被裸 cached.reset() 卡死在空白 pending 态，必须自动重查并渲染积分
    expect(
      await screen.findByRole("meter", {
        name: "Pro: 1,400",
      }),
    ).toBeInTheDocument();
    expect(mocks.quota).toHaveBeenCalledTimes(2);
  });

  it("recovers from a same-millisecond transient not_current race in manual mode once workbuddyStatusKey confirms the account is current", async () => {
    server.use(
      http.post("http://tauri.local/get_settings", () =>
        HttpResponse.json({ officialQuotaManualOnly: true }),
      ),
    );
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-10-04T12:00:00.000Z"));
    try {
      const snapshot = {
        planName: "Pro",
        isPaid: true,
        total: 1500,
        remaining: 750,
        used: 750,
        queriedAt: Date.now() - 60_000,
      };
      const client = new QueryClient({
        defaultOptions: {
          queries: { retry: false },
          mutations: { retry: false },
        },
      });
      client.setQueryData(["settings"], { officialQuotaManualOnly: true });
      mocks.liveState.mockResolvedValue(live({ running: true }));
      mocks.authGetStatus.mockResolvedValue({
        provider: "workbuddy_account",
        authenticated: true,
        default_account_id: "u-1",
        accounts: [],
      });
      mocks.lastQuota.mockResolvedValue(snapshot);
      mocks.quota
        .mockResolvedValueOnce({
          snapshot,
          current: false,
          unavailable: "not_current",
          error: null,
        })
        .mockResolvedValueOnce({
          snapshot: {
            ...snapshot,
            remaining: 1350,
            used: 150,
            queriedAt: Date.now(),
          },
          current: true,
          unavailable: null,
          error: null,
        });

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

      render(
        <QueryClientProvider client={client}>
          <WorkBuddyQuotaFooter provider={provider} />
          <WorkBuddyAccountQuota
            accountId="u-1"
            login="u-1"
            isCurrent
            isRunning
          />
          <RefreshAllQuotaButton />
        </QueryClientProvider>,
      );

      await act(async () => {
        await vi.advanceTimersByTimeAsync(0);
      });
      const rowRefresh = screen.getByRole("button", {
        name: "刷新 u-1 的额度",
      });
      expect(rowRefresh).toHaveAttribute("aria-disabled", "false");

      // 在同一毫秒内：点刷新返回瞬态 not_current，随后 status 重查确认仍是当前号 u-1
      await act(async () => {
        fireEvent.click(rowRefresh);
        await vi.advanceTimersByTimeAsync(0);
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(0);
      });

      // 不应被同毫秒时间戳相等永久锁死：授权中心 ↻、卡片 ↻ 与「全部刷新」均立刻恢复可用
      expect(
        screen.getByRole("button", { name: "刷新 u-1 的额度" }),
      ).toHaveAttribute("aria-disabled", "false");
      expect(screen.getByTestId("quota-refresh-icon")).toBeInTheDocument();

      await act(async () => {
        fireEvent.click(screen.getByRole("button", { name: "全部刷新" }));
        await vi.advanceTimersByTimeAsync(0);
      });
      expect(
        screen.getByRole("meter", { name: "Pro: 1,350" }),
      ).toBeInTheDocument();
      expect(mocks.quota).toHaveBeenCalledTimes(2);
    } finally {
      vi.useRealTimers();
    }
  });

  it("bounds auto-mode retries when workbuddyLiveKey says running while workbuddy_account_quota keeps returning not_running", async () => {
    server.use(
      http.post("http://tauri.local/get_settings", () => HttpResponse.json({})),
    );
    mocks.liveState.mockResolvedValue(live({ running: true }));
    mocks.authGetStatus.mockResolvedValue({
      provider: "workbuddy_account",
      authenticated: true,
      default_account_id: "u-1",
      accounts: [],
    });
    mocks.lastQuota.mockResolvedValue(null);
    mocks.quota.mockResolvedValue({
      snapshot: null,
      current: true,
      unavailable: "not_running",
      error: null,
    });

    const client = new QueryClient({
      defaultOptions: {
        queries: { retry: false },
        mutations: { retry: false },
      },
    });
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

    render(
      <QueryClientProvider client={client}>
        <WorkBuddyQuotaFooter provider={provider} />
        <WorkBuddyAccountQuota
          accountId="u-1"
          login="u-1"
          isCurrent
          isRunning
        />
      </QueryClientProvider>,
    );

    await waitFor(() =>
      expect(screen.getAllByText("workbuddy.quota.openToQuery")).toHaveLength(
        2,
      ),
    );
    await new Promise((resolve) => setTimeout(resolve, 100));
    expect(screen.getAllByText("workbuddy.quota.openToQuery")).toHaveLength(2);
    expect(mocks.quota.mock.calls.length).toBeLessThanOrEqual(2);
  });

  it("keeps openToQuery placeholder and clickable refresh across subsequent 5s live-state polls in auto mode when IPC keeps returning not_running", async () => {
    server.use(
      http.post("http://tauri.local/get_settings", () => HttpResponse.json({})),
    );
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-10-04T12:00:00.000Z"));
    try {
      mocks.liveState.mockResolvedValue(live({ running: true }));
      mocks.authGetStatus.mockResolvedValue({
        provider: "workbuddy_account",
        authenticated: true,
        default_account_id: "u-1",
        accounts: [],
      });
      mocks.lastQuota.mockResolvedValue(null);
      mocks.quota.mockResolvedValue({
        snapshot: null,
        current: true,
        unavailable: "not_running",
        error: null,
      });

      const client = new QueryClient({
        defaultOptions: {
          queries: { retry: false },
          mutations: { retry: false },
        },
      });
      client.setQueryData(["settings"], {});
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

      render(
        <QueryClientProvider client={client}>
          <WorkBuddyQuotaFooter provider={provider} />
          <WorkBuddyAccountQuota
            accountId="u-1"
            login="u-1"
            isCurrent
            isRunning
          />
        </QueryClientProvider>,
      );

      // 初始自动查询与限次重查完成
      await act(async () => {
        await vi.advanceTimersByTimeAsync(100);
      });
      expect(screen.getAllByText("workbuddy.quota.openToQuery")).toHaveLength(
        2,
      );
      expect(mocks.quota.mock.calls.length).toBeLessThanOrEqual(2);

      // 跨过多轮 5 秒 live-state 轮询（共 15 秒）：两处都不能消失成空白，且 ↻ 保持可点、不再自动循环重查
      const callsBeforePoll = mocks.quota.mock.calls.length;
      for (let i = 0; i < 3; i += 1) {
        await act(async () => {
          await vi.advanceTimersByTimeAsync(5_000);
        });
      }
      expect(mocks.quota).toHaveBeenCalledTimes(callsBeforePoll);
      expect(screen.getAllByText("workbuddy.quota.openToQuery")).toHaveLength(
        2,
      );
      expect(screen.getByTestId("quota-refresh-icon")).toBeInTheDocument();
      const rowRefresh = screen.getByRole("button", {
        name: "刷新 u-1 的额度",
      });
      expect(rowRefresh).toHaveAttribute("aria-disabled", "false");

      // 客户端本地接口仍未就绪时手动点 ↻：仅发 1 次请求（不额外自动重查）、提示「仅运行时可查」而非误称「显示的是上次查到的结果」
      await act(async () => {
        fireEvent.click(rowRefresh);
        await vi.advanceTimersByTimeAsync(0);
      });
      expect(mocks.quota).toHaveBeenCalledTimes(callsBeforePoll + 1);
      expect(mocks.toastInfo).toHaveBeenCalledWith(
        "workbuddy.quota.onlyWhileRunning",
      );
      expect(mocks.toastInfo).not.toHaveBeenCalledWith(
        "workbuddy.quota.staleNotRunning",
      );

      // 下一次 5 秒轮询后 ↻ 再次放开，接口就绪后手动点 ↻ 能立刻查回实时额度
      await act(async () => {
        await vi.advanceTimersByTimeAsync(5_000);
      });
      expect(rowRefresh).toHaveAttribute("aria-disabled", "false");
      mocks.quota.mockResolvedValueOnce({
        snapshot: {
          planName: "Pro",
          isPaid: true,
          total: 1500,
          remaining: 1350,
          used: 150,
          queriedAt: Date.now(),
        },
        current: true,
        unavailable: null,
        error: null,
      });
      await act(async () => {
        fireEvent.click(rowRefresh);
        await vi.advanceTimersByTimeAsync(0);
      });
      expect(
        screen.getByRole("meter", { name: "Pro: 1,350" }),
      ).toBeInTheDocument();
      expect(screen.getByText("workbuddy.quota.leftOf")).toBeInTheDocument();
    } finally {
      vi.useRealTimers();
    }
  });

  it("keeps updated-at time and failure hint visible when auto query fails with a cached snapshot", async () => {
    server.use(
      http.post("http://tauri.local/get_settings", () => HttpResponse.json({})),
    );
    const now = Date.now();
    const snapshot = {
      planName: "Pro",
      isPaid: true,
      total: 1500,
      remaining: 900,
      used: 600,
      queriedAt: now - 10 * 60_000,
    };
    mocks.liveState.mockResolvedValue(live({ running: true }));
    mocks.authGetStatus.mockResolvedValue({
      provider: "workbuddy_account",
      authenticated: true,
      default_account_id: "u-1",
      accounts: [],
    });
    mocks.lastQuota.mockResolvedValue(snapshot);
    mocks.quota.mockResolvedValue({
      snapshot,
      current: true,
      unavailable: "failed",
      error: "HTTP 502",
    });

    const client = new QueryClient({
      defaultOptions: {
        queries: { retry: false },
        mutations: { retry: false },
      },
    });
    client.setQueryData(["settings"], {});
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

    render(
      <QueryClientProvider client={client}>
        <WorkBuddyQuotaFooter provider={provider} />
        <WorkBuddyAccountQuota
          accountId="u-1"
          login="u-1"
          isCurrent
          isRunning
        />
      </QueryClientProvider>,
    );

    // 卡片保留旧积分数值、显示「xx 更新」并在悬停提示里说明失败原因，同时保持 ↻ 可点
    expect(
      await screen.findByText("workbuddy.quota.leftOf"),
    ).toBeInTheDocument();
    const updatedLine = await screen.findByText("quota.updatedAt");
    expect(updatedLine).toBeInTheDocument();
    const cardRefreshButton = updatedLine.closest("button");
    expect(cardRefreshButton).not.toBeNull();
    expect(cardRefreshButton?.getAttribute("title")).toContain(
      "workbuddy.quota.staleFailed",
    );
    expect(screen.getByTestId("quota-refresh-icon")).toBeInTheDocument();

    // 授权中心同样保留失败原因悬停、更新时间与可点 ↻
    const meter = screen.getByRole("meter", { name: "Pro: 900" });
    expect(meter.closest("[title]")?.getAttribute("title")).toContain(
      "workbuddy.quota.staleFailed",
    );
    expect(screen.getByText("usage.minutesAgo")).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "刷新 u-1 的额度" }),
    ).toHaveAttribute("aria-disabled", "false");
  });

  it("marks cached snapshot stale when auto query rejects with an error", async () => {
    server.use(
      http.post("http://tauri.local/get_settings", () => HttpResponse.json({})),
    );
    const snapshot = {
      planName: "Pro",
      isPaid: true,
      total: 1500,
      remaining: 900,
      used: 600,
      queriedAt: Date.now() - 10 * 60_000,
    };
    mocks.liveState.mockResolvedValue(live({ running: true }));
    mocks.authGetStatus.mockResolvedValue({
      provider: "workbuddy_account",
      authenticated: true,
      default_account_id: "u-1",
      accounts: [],
    });
    mocks.lastQuota.mockResolvedValue(snapshot);
    mocks.quota.mockRejectedValue(new Error("IPC transport error"));

    const client = new QueryClient({
      defaultOptions: {
        queries: { retry: false },
        mutations: { retry: false },
      },
    });
    client.setQueryData(["settings"], {});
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

    render(
      <QueryClientProvider client={client}>
        <WorkBuddyQuotaFooter provider={provider} />
      </QueryClientProvider>,
    );

    const updatedLine = await screen.findByText("quota.updatedAt");
    expect(updatedLine.closest("button")?.getAttribute("title")).toContain(
      "workbuddy.quota.staleFailed",
    );
    expect(screen.getByTestId("quota-refresh-icon")).toBeInTheDocument();
  });

  it("shows stale info toast and avoids fake success when manual refresh hits not_signed_in while local file still has the same account", async () => {
    server.use(
      http.post("http://tauri.local/get_settings", () =>
        HttpResponse.json({ officialQuotaManualOnly: true }),
      ),
    );
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-10-04T12:00:00.000Z"));
    try {
      const snapshot = {
        planName: "Pro",
        isPaid: true,
        total: 1500,
        remaining: 900,
        used: 600,
        queriedAt: Date.now() - 10 * 60_000,
      };
      const client = new QueryClient({
        defaultOptions: {
          queries: { retry: false },
          mutations: { retry: false },
        },
      });
      client.setQueryData(["settings"], { officialQuotaManualOnly: true });
      mocks.liveState.mockResolvedValue(live({ running: true }));
      mocks.authGetStatus.mockResolvedValue({
        provider: "workbuddy_account",
        authenticated: true,
        default_account_id: "u-1",
        accounts: [],
      });
      mocks.lastQuota.mockResolvedValue(snapshot);
      mocks.quota.mockResolvedValue({
        snapshot,
        current: true,
        unavailable: "not_signed_in",
        error: null,
      });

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

      render(
        <QueryClientProvider client={client}>
          <WorkBuddyQuotaFooter provider={provider} />
          <WorkBuddyAccountQuota
            accountId="u-1"
            login="u-1"
            isCurrent
            isRunning
          />
        </QueryClientProvider>,
      );

      await act(async () => {
        await vi.advanceTimersByTimeAsync(0);
      });
      const cardButton = screen
        .getByText("workbuddy.quota.leftOf")
        .closest("button");
      expect(cardButton).not.toBeNull();

      await act(async () => {
        fireEvent.click(cardButton!);
        await vi.advanceTimersByTimeAsync(0);
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(650);
      });

      expect(mocks.toastInfo).toHaveBeenCalledWith(
        "workbuddy.quota.staleNotSignedIn",
      );
      expect(
        screen.queryByTestId("quota-refresh-succeeded"),
      ).not.toBeInTheDocument();
      expect(screen.getByTestId("quota-refresh-failed")).toBeInTheDocument();

      // 本地登录文件仍是 u-1 时，不能被 resetQueries 清掉陈旧态：卡片仍显示「xx 更新」与登录失效提示，双端 ↻ 保持可点
      const updatedLine = screen.getByText("quota.updatedAt");
      expect(updatedLine.closest("button")?.getAttribute("title")).toContain(
        "workbuddy.quota.staleNotSignedIn",
      );
      const meter = screen.getByRole("meter", { name: "Pro: 900" });
      expect(meter.closest("[title]")?.getAttribute("title")).toContain(
        "workbuddy.quota.staleNotSignedIn",
      );
      expect(
        screen.getByRole("button", { name: "刷新 u-1 的额度" }),
      ).toHaveAttribute("aria-disabled", "false");
    } finally {
      vi.useRealTimers();
    }
  });

  it("keeps staleNotSignedIn hint and clickable refresh in auto mode when billing returns 401/403 (not_signed_in) while local file still has the same account", async () => {
    server.use(
      http.post("http://tauri.local/get_settings", () => HttpResponse.json({})),
    );
    const snapshot = {
      planName: "Pro",
      isPaid: true,
      total: 1500,
      remaining: 900,
      used: 600,
      queriedAt: Date.now() - 10 * 60_000,
    };
    mocks.liveState.mockResolvedValue(live({ running: true }));
    mocks.authGetStatus.mockResolvedValue({
      provider: "workbuddy_account",
      authenticated: true,
      default_account_id: "u-1",
      accounts: [],
    });
    mocks.lastQuota.mockResolvedValue(snapshot);
    mocks.quota.mockResolvedValue({
      snapshot,
      current: true,
      unavailable: "not_signed_in",
      error: null,
    });

    const client = new QueryClient({
      defaultOptions: {
        queries: { retry: false },
        mutations: { retry: false },
      },
    });
    client.setQueryData(["settings"], {});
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

    render(
      <QueryClientProvider client={client}>
        <WorkBuddyQuotaFooter provider={provider} />
        <WorkBuddyAccountQuota
          accountId="u-1"
          login="u-1"
          isCurrent
          isRunning
        />
      </QueryClientProvider>,
    );

    const updatedLine = await screen.findByText("quota.updatedAt");
    const cardButton = updatedLine.closest("button");
    expect(cardButton).not.toBeNull();
    expect(cardButton?.getAttribute("title")).toContain(
      "workbuddy.quota.staleNotSignedIn",
    );
    expect(cardButton?.getAttribute("title")).not.toContain(
      "workbuddy.quota.staleNotCurrent",
    );
    expect(screen.getByTestId("quota-refresh-icon")).toBeInTheDocument();

    const meter = screen.getByRole("meter", { name: "Pro: 900" });
    expect(meter.closest("[title]")?.getAttribute("title")).toContain(
      "workbuddy.quota.staleNotSignedIn",
    );
    expect(
      screen.getByRole("button", { name: "刷新 u-1 的额度" }),
    ).toHaveAttribute("aria-disabled", "false");
    expect(mocks.quota).toHaveBeenCalledTimes(1);
  });

  it("surfaces rejection failure on both card and Auth Center when manual retry rejects after a stale not_running placeholder", async () => {
    server.use(
      http.post("http://tauri.local/get_settings", () => HttpResponse.json({})),
    );
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-10-04T12:00:00.000Z"));
    try {
      mocks.liveState.mockResolvedValue(live({ running: true }));
      mocks.authGetStatus.mockResolvedValue({
        provider: "workbuddy_account",
        authenticated: true,
        default_account_id: "u-1",
        accounts: [],
      });
      mocks.lastQuota.mockResolvedValue(null);
      mocks.quota.mockResolvedValue({
        snapshot: null,
        current: true,
        unavailable: "not_running",
        error: null,
      });

      const client = new QueryClient({
        defaultOptions: {
          queries: { retry: false },
          mutations: { retry: false },
        },
      });
      client.setQueryData(["settings"], {});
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

      render(
        <QueryClientProvider client={client}>
          <WorkBuddyQuotaFooter provider={provider} />
          <WorkBuddyAccountQuota
            accountId="u-1"
            login="u-1"
            isCurrent
            isRunning
          />
        </QueryClientProvider>,
      );

      await act(async () => {
        await vi.advanceTimersByTimeAsync(100);
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(5_000);
      });
      const rowRefresh = screen.getByRole("button", {
        name: "刷新 u-1 的额度",
      });
      expect(rowRefresh).toHaveAttribute("aria-disabled", "false");

      mocks.quota.mockRejectedValueOnce(new Error("IPC transport error"));
      await act(async () => {
        fireEvent.click(rowRefresh);
        await vi.advanceTimersByTimeAsync(0);
      });

      expect(mocks.toastInfo).not.toHaveBeenCalled();
      expect(screen.getByText("quota.failed")).toBeInTheDocument();
      expect(screen.getByText("额度查询失败")).toBeInTheDocument();
      expect(screen.getAllByText("IPC transport error")).toHaveLength(2);
      expect(
        screen.queryByText("workbuddy.quota.openToQuery"),
      ).not.toBeInTheDocument();
      expect(screen.getByTestId("quota-refresh-icon")).toBeInTheDocument();
      expect(rowRefresh).toHaveAttribute("aria-disabled", "false");
    } finally {
      vi.useRealTimers();
    }
  });
});
