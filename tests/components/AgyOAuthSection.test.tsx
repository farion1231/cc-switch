import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { AgyOAuthSection } from "@/components/providers/forms/AgyOAuthSection";

const mocks = vi.hoisted(() => ({
  useManagedAuth: vi.fn(),
  openExternal: vi.fn(),
  openLoginTerminal: vi.fn(() => Promise.resolve()),
  toastSuccess: vi.fn(),
  toastInfo: vi.fn(),
}));

vi.mock("@/lib/toast", () => ({
  toast: {
    success: mocks.toastSuccess,
    error: vi.fn(),
    warning: vi.fn(),
    info: mocks.toastInfo,
  },
}));

vi.mock("@/lib/query/accountPlans", () => ({
  useAccountQuotaPlans: () => ({}),
}));

vi.mock("@/components/providers/forms/hooks/useManagedAuth", () => ({
  useManagedAuth: mocks.useManagedAuth,
}));
// 「N 个供应商在用」要读供应商列表（React Query）；这里不关心，给空
vi.mock("@/components/providers/forms/hooks/useManagedAccountUsers", () => ({
  useManagedAccountUsers: () => () => [],
}));
// 额度列单独查询（React Query）；这里只看每个号有没有挂上
vi.mock("@/components/settings/auth/AccountQuota", () => ({
  AgyAccountQuota: ({ accountId }: { accountId: string }) => (
    <span data-testid="agy-quota">{accountId}</span>
  ),
}));
vi.mock("@/lib/api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/api")>();
  return {
    ...actual,
    settingsApi: { ...actual.settingsApi, openExternal: mocks.openExternal },
    authApi: {
      ...actual.authApi,
      agyAccountOpenLoginTerminal: mocks.openLoginTerminal,
    },
  };
});

const baseAuth = () => ({
  accounts: [] as unknown[],
  defaultAccountId: null as string | null,
  isStatusSuccess: true,
  isStatusError: false,
  pollingState: "idle" as "idle" | "polling" | "success" | "error",
  lastCompletedAccount: null as unknown,
  deviceCode: null as unknown,
  error: null,
  isPolling: false,
  isAddingAccount: false,
  isRemovingAccount: false,
  isSettingDefaultAccount: false,
  addAccount: vi.fn(),
  removeAccount: vi.fn(),
  setDefaultAccount: vi.fn(),
  cancelAuth: vi.fn(),
  logout: vi.fn(),
  refetchStatus: vi.fn(),
});

const account = (id: string, login: string) => ({
  id,
  provider: "agy_oauth",
  login,
  avatar_url: null,
  authenticated_at: 0,
  is_default: false,
  github_domain: "google.com",
  requires_reauth: false,
});

describe("AgyOAuthSection", () => {
  beforeEach(() => {
    mocks.useManagedAuth.mockReset();
    mocks.openExternal.mockReset();
    mocks.toastSuccess.mockReset();
    mocks.toastInfo.mockReset();
  });

  it("marks the account agy is signed in with and switches from the menu", async () => {
    const auth = baseAuth();
    auth.accounts = [
      account("a", "a@example.com"),
      account("b", "b@example.com"),
    ];
    auth.defaultAccountId = "a";
    mocks.useManagedAuth.mockReturnValue(auth);
    render(<AgyOAuthSection />);

    expect(mocks.useManagedAuth).toHaveBeenCalledWith("agy_oauth");
    const current = screen.getByText("a@example.com").parentElement!;
    expect(within(current).getByText("agy 在用")).toBeInTheDocument();

    // 当前那个号的菜单里没有「切换」，另一个号有
    await userEvent.click(
      screen.getByRole("button", { name: "b@example.com 的更多操作" }),
    );
    await userEvent.click(
      await screen.findByRole("menuitem", { name: "切换 agy 到这个账号" }),
    );
    expect(auth.setDefaultAccount).toHaveBeenCalledWith("b");
  });

  it("asks to sign in within agy in the terminal instead of a browser page", async () => {
    const auth = baseAuth();
    Object.assign(auth, {
      isPolling: true,
      isAddingAccount: true,
      pollingState: "polling",
      deviceCode: {
        provider: "agy_oauth",
        device_code: "flow",
        user_code: "",
        verification_uri: "",
        expires_in: 600,
        interval: 2,
      },
    });
    mocks.useManagedAuth.mockReturnValue(auth);
    render(<AgyOAuthSection />);

    expect(screen.getByText(/已在终端打开 agy/)).toBeInTheDocument();
    expect(
      screen.getByText(/先输入 \/logout，再按提示完成登录/),
    ).toBeInTheDocument();
    expect(screen.queryByText(/\/login/)).not.toBeInTheDocument();
    expect(screen.queryByText(/已在浏览器打开/)).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "复制登录链接" }),
    ).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "重新打开终端" }));
    expect(mocks.openLoginTerminal).toHaveBeenCalled();
    expect(mocks.openExternal).not.toHaveBeenCalled();
  });

  it("shows quota for every account that can still sign in", () => {
    const auth = baseAuth();
    auth.accounts = [
      account("a", "a@example.com"),
      { ...account("b", "b@example.com"), requires_reauth: true },
      account("c", "c@example.com"),
    ];
    auth.defaultAccountId = "a";
    mocks.useManagedAuth.mockReturnValue(auth);
    render(<AgyOAuthSection />);

    const quotas = screen
      .getAllByTestId("agy-quota")
      .map((el) => el.textContent);
    // 不只是 agy 在用的号，其他号也查；登录失效的不查
    expect(quotas).toEqual(["a", "c"]);
  });

  it("disables switching while login is busy and clears reauthTarget on cancel", async () => {
    const user = userEvent.setup();
    const accounts = [
      account("a", "a@example.com"),
      account("b", "b@example.com"),
    ];
    let state = {
      ...baseAuth(),
      accounts,
      defaultAccountId: "a",
    };
    mocks.useManagedAuth.mockImplementation(() => state);
    const { rerender } = render(<AgyOAuthSection />);

    // 发起重新登录 a，但取消后应清掉 reauthTarget
    await user.click(
      screen.getByRole("button", { name: "a@example.com 的更多操作" }),
    );
    await user.click(await screen.findByRole("menuitem", { name: "重新登录" }));
    state = {
      ...state,
      isPolling: true,
      isAddingAccount: true,
      pollingState: "polling" as const,
      deviceCode: {
        provider: "agy_oauth",
        device_code: "flow-1",
        user_code: "",
        verification_uri: "",
        expires_in: 600,
        interval: 2,
      },
    };
    rerender(<AgyOAuthSection />);

    // 登录进行中，切换 agy 账号菜单项被禁用
    await user.click(
      screen.getByRole("button", { name: "b@example.com 的更多操作" }),
    );
    const switchItem = await screen.findByRole("menuitem", {
      name: "切换 agy 到这个账号",
    });
    expect(switchItem).toHaveAttribute("aria-disabled", "true");
    await user.keyboard("{Escape}");

    // 取消会清掉 reauthTarget，之后普通登录成功按「已添加」提示
    await user.click(screen.getByRole("button", { name: "取消" }));
    expect(state.cancelAuth).toHaveBeenCalledTimes(1);
    state = {
      ...state,
      isPolling: false,
      isAddingAccount: false,
      pollingState: "success" as const,
      lastCompletedAccount: account("b", "b@example.com"),
      deviceCode: null,
    };
    rerender(<AgyOAuthSection />);
    expect(mocks.toastSuccess).toHaveBeenCalledWith(
      "已添加 Antigravity 账号。",
    );
  });

  it("reports mismatch info toast when reauth completes as a different account", async () => {
    const user = userEvent.setup();
    const accounts = [
      account("a", "a@example.com"),
      account("b", "b@example.com"),
    ];
    let state = {
      ...baseAuth(),
      accounts,
      defaultAccountId: "a",
    };
    mocks.useManagedAuth.mockImplementation(() => state);
    const { rerender } = render(<AgyOAuthSection />);

    await user.click(
      screen.getByRole("button", { name: "a@example.com 的更多操作" }),
    );
    await user.click(await screen.findByRole("menuitem", { name: "重新登录" }));
    state = {
      ...state,
      pollingState: "success" as const,
      lastCompletedAccount: account("b", "b@example.com"),
    };
    rerender(<AgyOAuthSection />);
    expect(mocks.toastInfo).toHaveBeenCalledWith(
      "已收录 b@example.com，原账号 a@example.com 未更新。",
    );
    expect(mocks.toastSuccess).not.toHaveBeenCalled();
  });
});
