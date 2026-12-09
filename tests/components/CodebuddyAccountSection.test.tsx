import type { ReactElement } from "react";
import { QueryClientProvider } from "@tanstack/react-query";
import {
  render as rtlRender,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { CodebuddyAccountSection } from "@/components/providers/forms/CodebuddyAccountSection";
import { codebuddyRegion } from "@/components/providers/forms/CodebuddyLogin";
import { RefreshAllQuotaButton } from "@/components/settings/auth/RefreshAllQuotaButton";
import { setProviders } from "../msw/state";
import { createTestQueryClient } from "../utils/testQueryClient";

const mocks = vi.hoisted(() => ({
  useManagedAuth: vi.fn(),
  live: vi.fn(),
  importCurrent: vi.fn(),
  openTerminal: vi.fn(),
  quota: vi.fn(),
  setDefault: vi.fn(),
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
      codebuddyAccountLive: mocks.live,
      codebuddyAccountImportCurrent: mocks.importCurrent,
      codebuddyAccountOpenLoginTerminal: mocks.openTerminal,
      authSetDefaultAccount: mocks.setDefault,
    },
  };
});
// `mocks.quota` 站在后端取数处的位置（给 CodeBuddy 计费接口归一出来的原始结果）；界面经额度
// 命令拿到的是后端替它算出的展示模型
vi.mock("@/lib/api/subscription", async () => ({
  subscriptionApi: {
    getSourceQuotaView: (
      await import("../utils/quotaBackend")
    ).sourceViewFromRaw("codebuddy", (key, trigger, lang) =>
      mocks.quota(key.accountId, lang, trigger),
    ),
  },
}));

const render = (ui: ReactElement) =>
  rtlRender(
    <QueryClientProvider client={createTestQueryClient()}>
      {ui}
    </QueryClientProvider>,
  );

const baseAuth = () => ({
  accounts: [] as unknown[],
  defaultAccountId: null as string | null,
  isStatusSuccess: true,
  isStatusError: false,
  pollingState: "idle" as const,
  deviceCode: null as unknown,
  error: null,
  isPolling: false,
  isAddingAccount: false,
  isRemovingAccount: false,
  isSettingDefaultAccount: false,
  addAccount: vi.fn(),
  removeAccount: vi.fn(),
  setDefaultAccount: vi.fn(),
  reauthAccount: vi.fn(),
  cancelAuth: vi.fn(),
  cancelAuthAndWait: vi.fn(() => Promise.resolve()),
  logout: vi.fn(),
  refetchStatus: vi.fn(),
});

const account = (uid: string, domain: string, login: string) => ({
  id: `${uid}@${domain}`,
  provider: "codebuddy_oauth",
  login,
  avatar_url: null,
  authenticated_at: 0,
  is_default: false,
  github_domain: domain,
  requires_reauth: false,
});

const liveState = (state: string, extra = {}) => ({
  state,
  account_id: null,
  label: null,
  domain: null,
  ...extra,
});

/** 2099-01-01 正午（UTC） */
const FAR = Date.UTC(2099, 0, 1, 12);

const quotaResult = (extra = {}) => ({
  credentialStatus: "valid",
  success: true,
  planName: "体验版",
  isPaid: false,
  enterprise: false,
  unlimited: false,
  total: 200,
  remaining: 150,
  used: 50,
  expiries: null,
  error: null,
  queriedAt: Date.now(),
  ...extra,
});

describe("CodebuddyAccountSection", () => {
  beforeEach(() => {
    mocks.useManagedAuth.mockReset();
    mocks.live.mockReset();
    mocks.importCurrent.mockReset();
    mocks.openTerminal.mockReset();
    mocks.quota.mockReset();
    mocks.setDefault.mockReset();
    mocks.setDefault.mockResolvedValue(undefined);
    mocks.live.mockResolvedValue(liveState("collected"));
    mocks.quota.mockResolvedValue(quotaResult());
  });

  it("lists accounts with their site and switches CodeBuddy from the account menu", async () => {
    const auth = baseAuth();
    auth.accounts = [
      account("100", "www.codebuddy.cn", "alice"),
      { ...account("200", "www.codebuddy.ai", "bob"), requires_reauth: true },
      account("300", "www.codebuddy.ai", "carol"),
    ];
    auth.defaultAccountId = "100@www.codebuddy.cn";
    mocks.useManagedAuth.mockReturnValue(auth);
    render(<CodebuddyAccountSection />);

    expect(mocks.useManagedAuth).toHaveBeenCalledWith(
      "codebuddy_oauth",
      undefined,
      undefined,
      expect.objectContaining({ onLoginComplete: expect.any(Function) }),
    );
    const current = screen.getByText("alice").parentElement!;
    expect(within(current).getByText("CodeBuddy 在用")).toBeInTheDocument();
    expect(screen.getAllByText(/国内版/).length).toBeGreaterThan(0);
    // 名字各不相同：和 WorkBuddy 一样不显示 UID
    expect(screen.queryByText(/UID/)).not.toBeInTheDocument();
    // 底部说明副本只在本机
    expect(screen.getByText(/账号副本只保存在这台电脑上/)).toBeInTheDocument();
    expect(screen.getByText(/登录已过期，需要重新登录/)).toBeInTheDocument();

    // 分组没有「删除全部账号」：只能逐个删除
    expect(
      screen.queryByRole("button", { name: "CodeBuddy 的更多操作" }),
    ).not.toBeInTheDocument();

    // 和 WorkBuddy 一样，账号菜单里能把 CodeBuddy 切到这个号（走通用切号命令）
    await userEvent.click(
      screen.getByRole("button", { name: "carol 的更多操作" }),
    );
    expect(
      await screen.findByRole("menuitem", { name: /删除/ }),
    ).toBeInTheDocument();
    await userEvent.click(
      screen.getByRole("menuitem", { name: "切换 CodeBuddy 到这个账号" }),
    );
    await waitFor(() =>
      expect(mocks.setDefault).toHaveBeenCalledWith(
        "codebuddy_oauth",
        "300@www.codebuddy.ai",
      ),
    );

    // 正在用的号不给切换
    await userEvent.click(
      screen.getByRole("button", { name: "alice 的更多操作" }),
    );
    expect(
      await screen.findByRole("menuitem", { name: /删除/ }),
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("menuitem", { name: /切换/ }),
    ).not.toBeInTheDocument();
  });

  it("offers to collect an uncollected sign-in", async () => {
    mocks.useManagedAuth.mockReturnValue(baseAuth());
    mocks.live.mockResolvedValue(
      liveState("uncollected", {
        account_id: "100@www.codebuddy.ai",
        label: "alice",
        domain: "www.codebuddy.ai",
      }),
    );
    mocks.importCurrent.mockResolvedValue(
      account("100", "www.codebuddy.ai", "alice"),
    );
    render(<CodebuddyAccountSection />);

    expect(
      await screen.findByText(/CodeBuddy 现在登着 alice · 国际版/),
    ).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "收录当前账号" }));
    await waitFor(() => expect(mocks.importCurrent).toHaveBeenCalledOnce());
  });

  it("warns when the sign-in file can't be read", async () => {
    mocks.useManagedAuth.mockReturnValue(baseAuth());
    mocks.live.mockResolvedValue(liveState("unrecognized"));
    render(<CodebuddyAccountSection />);
    expect(
      await screen.findByText("CodeBuddy 的登录文件格式认不出"),
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "收录当前账号" }),
    ).not.toBeInTheDocument();
  });

  it("shows the terminal sign-in hint and can reopen the terminal", async () => {
    const auth = baseAuth();
    Object.assign(auth, {
      isPolling: true,
      isAddingAccount: true,
      pollingState: "polling",
      deviceCode: {
        provider: "codebuddy_oauth",
        device_code: "flow",
        user_code: "",
        verification_uri: "",
        expires_in: 900,
        interval: 2,
      },
    });
    mocks.useManagedAuth.mockReturnValue(auth);
    mocks.openTerminal.mockResolvedValue(undefined);
    render(<CodebuddyAccountSection />);

    expect(
      screen.getByText(/没有出现登录界面就输入 \/login/),
    ).toBeInTheDocument();
    // 这次登录没有让 CodeBuddy 退出原来的登录：按钮就是普通的取消
    expect(screen.getByRole("button", { name: "取消" })).toBeInTheDocument();
    expect(screen.queryByText(/已在浏览器打开/)).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "重新打开终端" }));
    expect(mocks.openTerminal).toHaveBeenCalledOnce();
  });

  it("signs in directly when CodeBuddy is not signed in", async () => {
    const auth = baseAuth();
    mocks.useManagedAuth.mockReturnValue(auth);
    mocks.live.mockResolvedValue(liveState("none"));
    render(<CodebuddyAccountSection />);
    await waitFor(() => expect(mocks.live).toHaveBeenCalled());
    // 空状态不再有登录按钮，标题行的「添加账号」始终在
    await userEvent.click(
      await screen.findByRole("button", { name: /添加账号/ }),
    );
    expect(auth.addAccount).toHaveBeenCalledOnce();
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("confirms before signing CodeBuddy out to add an account, and can restore it", async () => {
    const auth = baseAuth();
    auth.accounts = [account("100", "www.codebuddy.cn", "alice")];
    auth.defaultAccountId = "100@www.codebuddy.cn";
    // 开始登录后进入等待状态
    auth.addAccount.mockImplementation(() => {
      Object.assign(auth, {
        isPolling: true,
        isAddingAccount: true,
        pollingState: "polling",
        deviceCode: {
          provider: "codebuddy_oauth",
          device_code: "flow",
          user_code: "",
          verification_uri: "",
          expires_in: 900,
          interval: 2,
        },
      });
    });
    auth.cancelAuthAndWait.mockImplementation(() => {
      Object.assign(auth, {
        isPolling: false,
        isAddingAccount: false,
        pollingState: "idle",
        deviceCode: null,
      });
      return Promise.resolve();
    });
    mocks.useManagedAuth.mockImplementation(() => auth);
    mocks.live.mockResolvedValue(
      liveState("collected", {
        account_id: "100@www.codebuddy.cn",
        label: "alice",
        domain: "www.codebuddy.cn",
      }),
    );
    render(<CodebuddyAccountSection />);
    await screen.findByText("alice");
    // 等凭据状态读回来（已登录），授权中心标题行的「添加账号」才会先确认
    await waitFor(() => expect(mocks.live).toHaveBeenCalled());
    await new Promise((resolve) => setTimeout(resolve, 0));
    await userEvent.click(screen.getByRole("button", { name: /添加账号/ }));
    const dialog = await screen.findByRole("dialog");
    expect(
      within(dialog).getByText(/CodeBuddy 现在登着 alice · 国内版/),
    ).toBeInTheDocument();
    expect(
      within(dialog).getByText(/正在运行的 CodeBuddy 会话会暂时变为未登录/),
    ).toBeInTheDocument();
    // 还没确认就不动 CodeBuddy
    expect(auth.addAccount).not.toHaveBeenCalled();
    await userEvent.click(
      within(dialog).getByRole("button", { name: "继续登录" }),
    );
    expect(auth.addAccount).toHaveBeenCalledOnce();

    expect(
      await screen.findByText(/已让 CodeBuddy 暂时退出原来的登录/),
    ).toBeInTheDocument();
    const restore = screen.getByRole("button", { name: "恢复原来的登录" });
    const liveCalls = mocks.live.mock.calls.length;
    await userEvent.click(restore);
    expect(auth.cancelAuthAndWait).toHaveBeenCalledOnce();
    // 恢复后重新读一次凭据状态
    await waitFor(() =>
      expect(mocks.live.mock.calls.length).toBeGreaterThan(liveCalls),
    );
  });

  it("re-signing in an account also confirms first", async () => {
    const auth = baseAuth();
    auth.accounts = [account("100", "www.codebuddy.cn", "alice")];
    mocks.useManagedAuth.mockReturnValue(auth);
    mocks.live.mockResolvedValue(liveState("uncollected", { label: "bob" }));
    render(<CodebuddyAccountSection />);
    await waitFor(() => expect(mocks.live).toHaveBeenCalled());
    await screen.findByText(/CodeBuddy 现在登着 bob/);
    await userEvent.click(
      screen.getByRole("button", { name: "alice 的更多操作" }),
    );
    await userEvent.click(
      await screen.findByRole("menuitem", { name: /重新登录/ }),
    );
    const dialog = await screen.findByRole("dialog");
    await userEvent.click(
      within(dialog).getByRole("button", { name: "继续登录" }),
    );
    expect(auth.reauthAccount).toHaveBeenCalledWith("100@www.codebuddy.cn");
  });

  it("shows the UID only to tell accounts with the same name apart", async () => {
    const auth = baseAuth();
    auth.accounts = [
      account("100", "www.codebuddy.cn", "131****9287"),
      account("200", "www.codebuddy.cn", "131****9287"),
      account("300", "www.codebuddy.cn", "carol"),
    ];
    mocks.useManagedAuth.mockReturnValue(auth);
    render(<CodebuddyAccountSection />);

    expect(screen.getByText(/UID 100/)).toBeInTheDocument();
    expect(screen.getByText(/UID 200/)).toBeInTheDocument();
    expect(screen.queryByText(/UID 300/)).not.toBeInTheDocument();
  });

  it("shows each account's plan and credits, and refreshes past the cache", async () => {
    const auth = baseAuth();
    auth.accounts = [
      account("100", "www.codebuddy.cn", "alice"),
      account("200", "www.codebuddy.cn", "bob"),
    ];
    mocks.useManagedAuth.mockReturnValue(auth);
    mocks.quota.mockImplementation(async (accountId: string) =>
      accountId.startsWith("200")
        ? quotaResult({
            success: false,
            credentialStatus: "refresh_pending",
            planName: null,
          })
        : quotaResult({
            // 很远的将来：积分到没到期，后端生成夹具时就筛过一遍
            expiries: [
              { credits: 120, expiresAt: FAR },
              { credits: 30, expiresAt: FAR + 14 * 86_400_000 },
            ],
          }),
    );
    render(<CodebuddyAccountSection />);

    // 和 WorkBuddy 一样：积分下面另起一行写最早到期的积分（多笔时可点开逐条看）
    expect(
      await screen.findByText("workbuddy.quota.expiry"),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "workbuddy.quota.expiryShowAll" }),
    ).toBeInTheDocument();

    // 套餐在账号行第二行，额度行标签只写「积分」
    expect(await screen.findByText(/体验版/)).toBeInTheDocument();
    expect(
      screen.getByRole("meter", { name: "积分: 150" }),
    ).toBeInTheDocument();
    expect(screen.getByText(/令牌待 CodeBuddy 续期/)).toBeInTheDocument();
    expect(mocks.quota).toHaveBeenCalledWith(
      "100@www.codebuddy.cn",
      "zh",
      "auto",
    );

    await userEvent.click(
      screen.getByRole("button", { name: "刷新 alice 的额度" }),
    );
    await waitFor(() =>
      expect(mocks.quota).toHaveBeenCalledWith(
        "100@www.codebuddy.cn",
        "zh",
        "manual",
      ),
    );
  });

  it("classifies CodeBuddy domains", () => {
    expect(codebuddyRegion("www.codebuddy.ai")).toBe("global");
    expect(codebuddyRegion("https://www.codebuddy.cn")).toBe("mainland");
    expect(codebuddyRegion("copilot.tencent.com")).toBe("mainland");
    expect(codebuddyRegion("example.com")).toBeNull();
    expect(codebuddyRegion("")).toBeNull();
  });

  it("shows bound official cards in the removal warning dialog", async () => {
    setProviders("codebuddy", {
      "codebuddy-official-alice": {
        id: "codebuddy-official-alice",
        name: "Alice Official Card",
        category: "official",
        settingsConfig: {},
        meta: {
          authBinding: {
            source: "managed_account",
            authProvider: "codebuddy_oauth",
            accountId: "100@www.codebuddy.cn",
          },
        },
      },
    });
    const auth = baseAuth();
    auth.accounts = [account("100", "www.codebuddy.cn", "alice")];
    mocks.useManagedAuth.mockReturnValue(auth);
    render(<CodebuddyAccountSection />);

    const usage = await screen.findByText("1 个供应商在用");
    expect(usage).toHaveAttribute("title", "在用的供应商：Alice Official Card");
    await userEvent.click(
      screen.getByRole("button", { name: "alice 的更多操作" }),
    );
    await userEvent.click(
      await screen.findByRole("menuitem", { name: /删除/ }),
    );
    const dialog = await screen.findByRole("alertdialog");
    expect(within(dialog).getByText(/Alice Official Card/)).toBeInTheDocument();
  });

  it("refreshes CodeBuddy quotas past the cache when Refresh All is clicked", async () => {
    const auth = baseAuth();
    auth.accounts = [account("100", "www.codebuddy.cn", "alice")];
    mocks.useManagedAuth.mockReturnValue(auth);
    render(
      <>
        <RefreshAllQuotaButton />
        <CodebuddyAccountSection />
      </>,
    );

    await screen.findByRole("meter", { name: "积分: 150" });
    expect(mocks.quota).toHaveBeenCalledWith(
      "100@www.codebuddy.cn",
      "zh",
      "auto",
    );

    await userEvent.click(screen.getByRole("button", { name: "全部刷新" }));
    await waitFor(() =>
      expect(mocks.quota).toHaveBeenCalledWith(
        "100@www.codebuddy.cn",
        "zh",
        "manual",
      ),
    );
  });
});
