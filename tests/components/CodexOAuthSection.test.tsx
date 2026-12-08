import { useState } from "react";
import { QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { CodexOAuthSection } from "@/components/providers/forms/CodexOAuthSection";
import { AuthCenterPanel } from "@/components/settings/AuthCenterPanel";
import { createTestQueryClient } from "../utils/testQueryClient";

const mocks = vi.hoisted(() => ({
  useCodexOauth: vi.fn(),
  renderAccountQuota: vi.fn(),
  accountUsers: vi.fn(),
  refreshCodexOauthToken: vi.fn(),
  refreshAllCodexOauthTokens: vi.fn(),
  toastSuccess: vi.fn(),
  toastInfo: vi.fn(),
  toastWarning: vi.fn(),
  toastError: vi.fn(),
}));

vi.mock("@/lib/toast", () => ({
  toast: {
    success: mocks.toastSuccess,
    info: mocks.toastInfo,
    warning: mocks.toastWarning,
    error: mocks.toastError,
  },
}));

vi.mock("@/lib/api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/api")>();
  return {
    ...actual,
    authApi: {
      ...actual.authApi,
      refreshCodexOauthToken: mocks.refreshCodexOauthToken,
      refreshAllCodexOauthTokens: mocks.refreshAllCodexOauthTokens,
    },
  };
});

vi.mock("@/lib/query/accountPlans", () => ({
  useAccountQuotaPlans: () => ({}),
}));

vi.mock("@/components/providers/forms/hooks/useManagedAccountUsers", () => ({
  useManagedAccountUsers: () => mocks.accountUsers,
}));

vi.mock("@/components/providers/forms/hooks/useCodexOauth", () => ({
  useCodexOauth: mocks.useCodexOauth,
}));

vi.mock("@/components/CodexOauthAccountQuota", () => ({
  default: ({ accountId }: { accountId: string }) => {
    mocks.renderAccountQuota(accountId);
    return <div data-testid="account-quota">{accountId}</div>;
  },
}));

vi.mock("@/components/providers/forms/CopilotAuthSection", () => ({
  CopilotAuthSection: () => <div />,
}));

vi.mock("@/components/providers/forms/ClaudeOfficialSection", () => ({
  ClaudeOfficialSection: () => <div />,
}));

vi.mock("@/components/providers/forms/XaiOAuthSection", () => ({
  XaiOAuthSection: () => <div />,
}));

vi.mock("@/components/providers/forms/AgyOAuthSection", () => ({
  AgyOAuthSection: () => <div />,
}));

vi.mock("@/components/providers/KimiAccountLogin", () => ({
  KimiAccountLogin: () => <div />,
}));
vi.mock("@/components/providers/forms/CodebuddyAccountSection", () => ({
  CodebuddyAccountSection: () => <div />,
}));

vi.mock("@/components/settings/auth/WorkBuddyAccountSection", () => ({
  WorkBuddyAccountSection: () => <div />,
}));

vi.mock("@/components/settings/auth/AutoQuotaToggle", () => ({
  AutoQuotaToggle: () => null,
}));
vi.mock("@/components/providers/DshAccount", () => ({
  DshAccountLogin: () => <div />,
}));

describe("CodexOAuthSection", () => {
  let scrollIntoViewDescriptor: PropertyDescriptor | undefined;

  beforeEach(() => {
    scrollIntoViewDescriptor = Object.getOwnPropertyDescriptor(
      HTMLElement.prototype,
      "scrollIntoView",
    );
    Object.defineProperty(HTMLElement.prototype, "scrollIntoView", {
      configurable: true,
      value: vi.fn(),
    });
    mocks.accountUsers.mockReset();
    mocks.accountUsers.mockReturnValue([]);
    mocks.toastSuccess.mockReset();
    mocks.toastInfo.mockReset();
    mocks.toastWarning.mockReset();
    mocks.toastError.mockReset();
    mocks.refreshCodexOauthToken.mockReset();
    mocks.refreshCodexOauthToken.mockResolvedValue({
      accountId: "account-1",
      login: "user@example.com",
      status: "refreshed",
      requiresReauth: false,
    });
    mocks.refreshAllCodexOauthTokens.mockReset();
    mocks.refreshAllCodexOauthTokens.mockResolvedValue({
      total: 2,
      refreshed: 1,
      skipped: 1,
      failed: 0,
      rateLimited: false,
      results: [],
    });
    mocks.useCodexOauth.mockReturnValue({
      accounts: [
        {
          id: "account-1",
          provider: "codex_oauth",
          login: "user@example.com",
          avatar_url: null,
          authenticated_at: 0,
          is_default: true,
          github_domain: "",
          reauth_required: false,
          requires_reauth: false,
        },
        {
          id: "account-2",
          provider: "codex_oauth",
          login: "second@example.com",
          avatar_url: null,
          authenticated_at: 1,
          is_default: false,
          github_domain: "",
          reauth_required: false,
          requires_reauth: false,
        },
      ],
      defaultAccountId: "account-1",
      isStatusSuccess: true,
      isStatusError: false,
      hasAnyAccount: true,
      pollingState: "idle",
      deviceCode: null,
      error: null,
      isPolling: false,
      isAddingAccount: false,
      isRemovingAccount: false,
      isSettingDefaultAccount: false,
      addAccount: vi.fn(),
      reauthAccount: vi.fn(),
      retryAuth: vi.fn(),
      removeAccount: vi.fn(),
      setDefaultAccount: vi.fn(),
      cancelAuth: vi.fn(),
      logout: vi.fn(),
      refetchStatus: vi.fn(),
    });
  });

  afterEach(() => {
    if (scrollIntoViewDescriptor) {
      Object.defineProperty(
        HTMLElement.prototype,
        "scrollIntoView",
        scrollIntoViewDescriptor,
      );
    } else {
      Reflect.deleteProperty(HTMLElement.prototype, "scrollIntoView");
    }
  });

  it("does not render account quota by default", () => {
    render(<CodexOAuthSection />);

    expect(mocks.renderAccountQuota).not.toHaveBeenCalled();
    expect(screen.queryByTestId("account-quota")).not.toBeInTheDocument();
  });

  it("renders account quota in Auth Center", () => {
    render(
      <QueryClientProvider client={createTestQueryClient()}>
        <AuthCenterPanel />
      </QueryClientProvider>,
    );

    expect(mocks.renderAccountQuota).toHaveBeenCalledWith("account-1");
    expect(mocks.renderAccountQuota).toHaveBeenCalledWith("account-2");
    expect(
      screen.getAllByTestId("account-quota").map((quota) => quota.textContent),
    ).toEqual(["account-1", "account-2"]);
  });

  it("shows how many providers use each account", () => {
    mocks.accountUsers.mockImplementation((ids: string[]) =>
      ids.includes("account-1")
        ? [
            {
              appId: "claude",
              providerId: "p1",
              name: "ChatGPT A",
              viaDefault: false,
            },
            {
              appId: "codex",
              providerId: "p2",
              name: "OpenAI Official",
              viaDefault: false,
            },
          ]
        : [],
    );
    render(<CodexOAuthSection />);

    // 只有在用的账号才写，0 个不显示
    expect(screen.getAllByText("2 个供应商在用")).toHaveLength(1);
  });

  it("asks before removing an account and names the affected providers", async () => {
    const user = userEvent.setup();
    const authResult = mocks.useCodexOauth();
    mocks.accountUsers.mockImplementation((ids: string[]) =>
      ids.includes("account-1")
        ? [
            {
              appId: "claude",
              providerId: "p1",
              name: "ChatGPT A",
              viaDefault: false,
            },
            {
              appId: "claude-desktop",
              providerId: "p3",
              name: "ChatGPT Desktop",
              viaDefault: true,
            },
          ]
        : [],
    );
    render(<CodexOAuthSection />);

    // 删除收进账号行的 ⋯
    await user.click(
      screen.getByRole("button", { name: "user@example.com 的更多操作" }),
    );
    await user.click(
      await screen.findByRole("menuitem", { name: "删除账号…" }),
    );
    expect(authResult.removeAccount).not.toHaveBeenCalled();

    const dialog = await screen.findByRole("alertdialog");
    expect(dialog).toHaveTextContent("删除账号「user@example.com」？");
    // 指定了这个账号的会坏；跟着默认账号的（还有别的账号）改用新的默认账号
    expect(dialog).toHaveTextContent(
      "这些供应商会无法使用，直到重新登录或改选别的账号：",
    );
    expect(dialog).toHaveTextContent("Claude Code：ChatGPT A");
    expect(dialog).toHaveTextContent(
      "这些供应商用的是默认账号，删除后改用新的默认账号：",
    );
    expect(dialog).toHaveTextContent("Claude Desktop：ChatGPT Desktop");

    const confirm = screen.getByRole("button", { name: "删除账号" });
    expect(confirm.className).toContain("bg-danger");
    await user.click(confirm);
    expect(authResult.removeAccount).toHaveBeenCalledWith("account-1");
  });

  it("has no remove-all entry in the header with several accounts", () => {
    render(<CodexOAuthSection />);

    // 标题行只有「添加账号」，删账号只走每一行自己的 ⋯
    expect(
      screen.queryByRole("button", { name: /注销所有账号|删除全部/ }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "ChatGPT 的更多操作" }),
    ).not.toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "添加账号" }),
    ).toBeInTheDocument();
  });

  it("reauthenticates the selected legacy account in place", async () => {
    const user = userEvent.setup();
    const authResult = mocks.useCodexOauth();
    const reauthAccount = vi.fn();
    mocks.useCodexOauth.mockReturnValue({
      ...authResult,
      reauthAccount,
      accounts: [
        {
          ...authResult.accounts[0],
          reauth_required: true,
        },
      ],
    });

    render(<CodexOAuthSection />);
    // 需要重新登录的账号：徽标 + 原因写在第二行，额度不显示
    expect(screen.getByText("需要重新登录")).toBeInTheDocument();
    expect(screen.getByText("id_token")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "重新登录" }));

    expect(reauthAccount).toHaveBeenCalledWith("account-1");
    expect(authResult.addAccount).not.toHaveBeenCalled();
  });

  it("allows an existing account to reauthenticate in place", async () => {
    const user = userEvent.setup();
    const authResult = mocks.useCodexOauth();
    const reauthAccount = vi.fn();
    mocks.useCodexOauth.mockReturnValue({
      ...authResult,
      reauthAccount,
      accounts: [authResult.accounts[0]],
    });

    render(<CodexOAuthSection />);
    // 正常账号的「重新登录」在 ⋯ 里
    expect(
      screen.queryByRole("button", { name: "重新登录" }),
    ).not.toBeInTheDocument();
    await user.click(
      screen.getByRole("button", { name: "user@example.com 的更多操作" }),
    );
    await user.click(await screen.findByRole("menuitem", { name: "重新登录" }));

    expect(reauthAccount).toHaveBeenCalledWith("account-1");
  });

  it("sets another account as default from its menu", async () => {
    const user = userEvent.setup();
    const authResult = mocks.useCodexOauth();
    render(<CodexOAuthSection />);

    // 默认账号的 ⋯ 里没有「设为默认」
    await user.click(
      screen.getByRole("button", { name: "user@example.com 的更多操作" }),
    );
    expect(
      screen.queryByRole("menuitem", { name: "设为默认" }),
    ).not.toBeInTheDocument();
    await user.keyboard("{Escape}");

    await user.click(
      screen.getByRole("button", { name: "second@example.com 的更多操作" }),
    );
    await user.click(await screen.findByRole("menuitem", { name: "设为默认" }));
    expect(authResult.setDefaultAccount).toHaveBeenCalledWith("account-2");
  });

  it("shows the device code while waiting for authorization", () => {
    const authResult = mocks.useCodexOauth();
    mocks.useCodexOauth.mockReturnValue({
      ...authResult,
      pollingState: "polling",
      isPolling: true,
      isAddingAccount: true,
      deviceCode: {
        provider: "codex_oauth",
        device_code: "dc",
        user_code: "7KQP-3XRD",
        verification_uri: "https://auth.openai.com/codex/device",
        expires_in: 900,
        interval: 5,
      },
    });
    render(<CodexOAuthSection />);

    expect(
      screen.getByText("添加 ChatGPT 账号 · 等待授权中…"),
    ).toBeInTheDocument();
    expect(screen.getByText("7KQP-3XRD")).toBeInTheDocument();
    // 同一组正在登录时，「添加账号」不能再点，原因指向等待块
    const add = screen.getByRole("button", { name: "添加账号" });
    expect(add).toHaveAttribute("aria-disabled", "true");
    expect(add).toHaveAttribute("aria-describedby", "auth-pending-chatgpt");
  });

  it("reopens browser login without showing device-code controls", async () => {
    const { settingsApi } = await import("@/lib/api");
    const openExternal = vi
      .spyOn(settingsApi, "openExternal")
      .mockResolvedValue();
    const authResult = mocks.useCodexOauth();
    mocks.useCodexOauth.mockReturnValue({
      ...authResult,
      pollingState: "polling",
      isPolling: true,
      isAddingAccount: true,
      deviceCode: {
        provider: "codex_oauth",
        device_code: "browser:flow",
        user_code: "",
        verification_uri:
          "https://auth.openai.com/oauth/authorize?state=fixture",
        expires_in: 900,
        interval: 1,
      },
    });
    try {
      render(<CodexOAuthSection />);
      expect(
        screen.getByText(/已在浏览器打开 ChatGPT 的登录页/),
      ).toBeInTheDocument();
      expect(
        screen.queryByText("在浏览器中输入验证码："),
      ).not.toBeInTheDocument();
      expect(
        screen.queryByRole("button", { name: "复制验证码" }),
      ).not.toBeInTheDocument();
      expect(
        screen.getAllByRole("button", { name: "重新打开登录页" }),
      ).toHaveLength(1);
      await userEvent.click(
        screen.getByRole("button", { name: "重新打开登录页" }),
      );
      expect(openExternal).toHaveBeenCalledWith(
        "https://auth.openai.com/oauth/authorize?state=fixture",
      );
    } finally {
      openExternal.mockRestore();
    }
  });

  it("selects a specific account when multiple accounts are managed", async () => {
    const user = userEvent.setup();
    const onAccountSelect = vi.fn();
    const ControlledSection = () => {
      const [selectedAccountId, setSelectedAccountId] = useState<string | null>(
        "account-1",
      );
      return (
        <CodexOAuthSection
          mode="select"
          selectedAccountId={selectedAccountId}
          onAccountSelect={(accountId) => {
            onAccountSelect(accountId);
            setSelectedAccountId(accountId);
          }}
        />
      );
    };
    render(<ControlledSection />);

    await user.click(screen.getByRole("combobox"));
    await user.click(
      await screen.findByRole("option", { name: /second@example\.com/ }),
    );

    expect(onAccountSelect).toHaveBeenCalledWith("account-2");
    expect(screen.getByRole("combobox")).toHaveTextContent(
      "second@example.com",
    );
  });

  it("locks the native card to the current Codex login", async () => {
    const user = userEvent.setup();
    render(
      <CodexOAuthSection
        mode="select"
        selectedAccountId={null}
        onAccountSelect={vi.fn()}
        noneOptionLabel="Use Codex current login"
        nativeLoginOnly
      />,
    );

    const selector = screen.getByRole("combobox");
    expect(selector).toBeDisabled();
    expect(selector).toHaveTextContent("Use Codex current login");
    await user.click(selector);
    expect(
      screen.queryByRole("option", { name: /user@example\.com/ }),
    ).not.toBeInTheDocument();
  });

  it("requires a managed account on managed Official cards", async () => {
    const user = userEvent.setup();
    render(
      <CodexOAuthSection
        mode="select"
        selectedAccountId="account-1"
        onAccountSelect={vi.fn()}
        noneOptionLabel="Use Codex current login"
        allowUnboundSelection={false}
      />,
    );

    await user.click(screen.getByRole("combobox"));
    expect(
      screen.queryByRole("option", { name: "Use Codex current login" }),
    ).not.toBeInTheDocument();
    expect(
      screen.getByRole("option", { name: /second@example\.com/ }),
    ).toBeInTheDocument();
  });

  it("shows a disabled account prompt before a managed account is selected", () => {
    render(
      <CodexOAuthSection
        mode="select"
        selectedAccountId={null}
        onAccountSelect={vi.fn()}
        allowUnboundSelection={false}
      />,
    );

    const accountPlaceholder = screen.getByText("请选择登录方式");
    expect(accountPlaceholder.parentElement).toHaveClass(
      "text-sm",
      "font-normal",
      "text-fg-2",
    );
  });

  it("does not default a new Official card to the current Codex login", async () => {
    const user = userEvent.setup();
    const onAccountSelect = vi.fn();
    const onSelectionConfirmed = vi.fn();
    render(
      <CodexOAuthSection
        mode="select"
        selectedAccountId={null}
        onAccountSelect={onAccountSelect}
        onSelectionConfirmed={onSelectionConfirmed}
        noneOptionLabel="Follow Codex login"
        noneOptionDescription="The account changes with the current Codex CLI login"
        allowUnboundSelection
        requireExplicitSelection
        onManageAccounts={vi.fn()}
      />,
    );

    expect(screen.getByRole("combobox")).toHaveTextContent("请选择登录方式");

    await user.click(screen.getByRole("combobox"));
    const optionLabels = (await screen.findAllByRole("option")).map(
      (option) => option.textContent,
    );
    const manageOptionIndex = optionLabels.findIndex((label) =>
      label?.includes("添加或管理 ChatGPT 账号"),
    );
    const nativeOptionIndex = optionLabels.findIndex((label) =>
      label?.includes("Follow Codex login"),
    );

    expect(optionLabels.indexOf("user@example.com")).toBeLessThan(
      manageOptionIndex,
    );
    expect(manageOptionIndex).toBeLessThan(nativeOptionIndex);
    expect(nativeOptionIndex).toBe(optionLabels.length - 1);
    expect(
      document.querySelectorAll('[data-account-divider="true"]'),
    ).toHaveLength(2);

    await user.click(
      await screen.findByRole("option", { name: /Follow Codex login/ }),
    );

    expect(onSelectionConfirmed).toHaveBeenCalledTimes(1);
    expect(onAccountSelect).toHaveBeenCalledWith(null);
  });

  it("keeps an offline unbound choice available when account status fails", async () => {
    const user = userEvent.setup();
    const authResult = mocks.useCodexOauth();
    mocks.useCodexOauth.mockReturnValue({
      ...authResult,
      accounts: [],
      isStatusSuccess: false,
      isStatusError: true,
      hasAnyAccount: false,
    });
    const onAccountSelect = vi.fn();
    const onSelectionConfirmed = vi.fn();

    render(
      <CodexOAuthSection
        mode="select"
        selectedAccountId={null}
        onAccountSelect={onAccountSelect}
        onSelectionConfirmed={onSelectionConfirmed}
        noneOptionLabel="Follow Codex login"
        allowUnboundSelection
        allowUnboundSelectionWithoutStatus
        requireExplicitSelection
      />,
    );

    expect(screen.getByRole("alert")).toBeInTheDocument();
    await user.click(screen.getByRole("combobox"));
    await user.click(
      await screen.findByRole("option", { name: "Follow Codex login" }),
    );
    expect(onAccountSelect).toHaveBeenCalledWith(null);
    expect(onSelectionConfirmed).toHaveBeenCalledOnce();
  });

  it("does not label a retained managed binding as native login when status fails", () => {
    const authResult = mocks.useCodexOauth();
    mocks.useCodexOauth.mockReturnValue({
      ...authResult,
      accounts: [],
      isStatusSuccess: false,
      isStatusError: true,
      hasAnyAccount: false,
    });

    render(
      <CodexOAuthSection
        mode="select"
        selectedAccountId="account-1"
        onAccountSelect={vi.fn()}
        noneOptionLabel="Follow Codex login"
        allowUnboundSelection
        allowUnboundSelectionWithoutStatus
      />,
    );

    expect(screen.getByRole("combobox")).toHaveTextContent("无法读取账号信息");
    expect(screen.getByRole("combobox")).not.toHaveTextContent(
      "Follow Codex login",
    );
  });

  it("keeps a retained managed binding in loading state while status is pending", () => {
    const authResult = mocks.useCodexOauth();
    mocks.useCodexOauth.mockReturnValue({
      ...authResult,
      accounts: [],
      isStatusSuccess: false,
      isStatusError: false,
      hasAnyAccount: false,
    });

    render(
      <CodexOAuthSection
        mode="select"
        selectedAccountId="account-1"
        onAccountSelect={vi.fn()}
        noneOptionLabel="Follow Codex login"
        allowUnboundSelection
        allowUnboundSelectionWithoutStatus
      />,
    );

    expect(screen.getByRole("combobox")).toHaveTextContent("正在加载账号…");
    expect(screen.getByRole("combobox")).not.toHaveTextContent(
      "Follow Codex login",
    );
  });

  it("labels a missing managed binding as unavailable after status loads", () => {
    const authResult = mocks.useCodexOauth();
    mocks.useCodexOauth.mockReturnValue({
      ...authResult,
      accounts: [],
      isStatusSuccess: true,
      isStatusError: false,
      hasAnyAccount: false,
    });

    render(
      <CodexOAuthSection
        mode="select"
        selectedAccountId="account-1"
        onAccountSelect={vi.fn()}
        noneOptionLabel="Follow Codex login"
        allowUnboundSelection
      />,
    );

    expect(screen.getByRole("combobox")).toHaveTextContent("绑定的账号不可用");
    expect(screen.getByRole("combobox")).not.toHaveTextContent(
      "Follow Codex login",
    );
  });

  it("truncates a long account login while preserving its full text", async () => {
    const user = userEvent.setup();
    const longLogin =
      "a-very-long-personal-account-name-that-must-not-expand-the-card@example.com";
    const authResult = mocks.useCodexOauth();
    mocks.useCodexOauth.mockReturnValue({
      ...authResult,
      accounts: [
        {
          ...authResult.accounts[0],
          id: "long-account",
          login: longLogin,
        },
      ],
      defaultAccountId: "long-account",
    });

    render(
      <CodexOAuthSection
        mode="select"
        selectedAccountId="long-account"
        onAccountSelect={vi.fn()}
      />,
    );

    expect(screen.getByTitle(longLogin)).toHaveClass("truncate");
    expect(screen.getByRole("combobox")).toHaveTextContent(longLogin);

    await user.click(screen.getByRole("combobox"));
    const option = await screen.findByRole("option", { name: longLogin });
    expect(screen.getByRole("listbox")).toHaveClass(
      "w-[var(--radix-select-trigger-width)]",
      "max-w-[var(--radix-select-content-available-width)]",
    );
    expect(option.querySelector(`[title="${longLogin}"]`)).toHaveClass(
      "truncate",
    );
  });

  it("does not attach Codex CLI guidance to a generic unbound choice", async () => {
    const user = userEvent.setup();
    render(
      <CodexOAuthSection
        mode="select"
        selectedAccountId={null}
        onAccountSelect={vi.fn()}
      />,
    );

    await user.click(screen.getByRole("combobox"));
    const option = await screen.findByRole("option", {
      name: "使用默认账号",
    });
    expect(option).not.toHaveTextContent("Codex CLI");
  });

  it("reports automatic invalidation separately from a user choice", async () => {
    const user = userEvent.setup();
    const authResult = mocks.useCodexOauth();
    const onAccountSelect = vi.fn();
    const onSelectionConfirmed = vi.fn();
    const onSelectionInvalidated = vi.fn();
    const props = {
      mode: "select" as const,
      selectedAccountId: "account-1",
      onAccountSelect,
      onSelectionConfirmed,
      onSelectionInvalidated,
    };
    const { rerender } = render(<CodexOAuthSection {...props} />);

    mocks.useCodexOauth.mockReturnValue({
      ...authResult,
      accounts: authResult.accounts.filter(
        (account: { id: string }) => account.id !== "account-1",
      ),
    });
    rerender(<CodexOAuthSection {...props} />);

    await waitFor(() => expect(onSelectionInvalidated).toHaveBeenCalledOnce());
    expect(onAccountSelect).toHaveBeenCalledWith(null);
    expect(onSelectionConfirmed).not.toHaveBeenCalled();

    rerender(<CodexOAuthSection {...props} selectedAccountId={null} />);
    await user.click(screen.getByRole("combobox"));
    await user.click(
      await screen.findByRole("option", { name: "second@example.com" }),
    );
    expect(onAccountSelect).toHaveBeenLastCalledWith("account-2");
    expect(onSelectionConfirmed).toHaveBeenCalledOnce();
  });

  it("displays token expiry state with appropriate emphasis", () => {
    const nowMs = Date.now();
    const authResult = mocks.useCodexOauth();
    mocks.useCodexOauth.mockReturnValue({
      ...authResult,
      accounts: [
        {
          ...authResult.accounts[0],
          id: "acc-days",
          login: "days@example.com",
          token_expires_at: nowMs + (5 * 24 + 2) * 3_600_000,
        },
        {
          ...authResult.accounts[1],
          id: "acc-hours",
          login: "hours@example.com",
          token_expires_at: nowMs + 5.5 * 3_600_000,
        },
        {
          ...authResult.accounts[1],
          id: "acc-expired",
          login: "expired@example.com",
          token_expires_at: nowMs - 60_000,
        },
      ],
    });

    render(<CodexOAuthSection />);

    const daysNode = screen.getByText("Token 约 5 天后过期");
    expect(daysNode).toBeInTheDocument();
    expect(daysNode).toHaveAttribute("title");
    expect(daysNode.getAttribute("title")).not.toBe("");
    const hoursNode = screen.getByText("Token 约 5 小时后过期");
    expect(hoursNode).toHaveClass("text-warning-text");
    const expiredNode = screen.getByText("Token 已过期");
    expect(expiredNode).toHaveClass("text-danger-text");
  });

  it("supports single-account ensure and force RT refresh from the account menu", async () => {
    const user = userEvent.setup();
    const authResult = mocks.useCodexOauth();
    render(<CodexOAuthSection />);

    await user.click(
      screen.getByRole("button", { name: "user@example.com 的更多操作" }),
    );
    await user.click(
      await screen.findByRole("menuitem", { name: "检查并续期 Token" }),
    );

    await waitFor(() =>
      expect(mocks.refreshCodexOauthToken).toHaveBeenCalledWith("account-1", {
        force: false,
      }),
    );
    expect(authResult.refetchStatus).toHaveBeenCalled();

    await user.click(
      screen.getByRole("button", { name: "second@example.com 的更多操作" }),
    );
    await user.click(
      await screen.findByRole("menuitem", { name: "强制刷新 RT" }),
    );

    await waitFor(() =>
      expect(mocks.refreshCodexOauthToken).toHaveBeenLastCalledWith(
        "account-2",
        { force: true },
      ),
    );
  });

  it("shows distinct toasts for force-refresh cooldown and invalidated credentials", async () => {
    const user = userEvent.setup();
    mocks.refreshCodexOauthToken
      .mockResolvedValueOnce({
        accountId: "account-1",
        login: "user@example.com",
        status: "skippedCooldown",
        cooldownRemainingSecs: 42,
        requiresReauth: false,
      })
      .mockResolvedValueOnce({
        accountId: "account-2",
        login: "second@example.com",
        status: "failed",
        error: "Refresh Token 失效或已过期",
        requiresReauth: true,
      });

    render(<CodexOAuthSection />);

    await user.click(
      screen.getByRole("button", { name: "user@example.com 的更多操作" }),
    );
    await user.click(
      await screen.findByRole("menuitem", { name: "强制刷新 RT" }),
    );

    await waitFor(() =>
      expect(mocks.toastInfo).toHaveBeenCalledWith(
        "user@example.com 刚刚刷新过，请约 42 秒后再强制刷新。",
      ),
    );

    await user.click(
      screen.getByRole("button", { name: "second@example.com 的更多操作" }),
    );
    await user.click(
      await screen.findByRole("menuitem", { name: "强制刷新 RT" }),
    );

    await waitFor(() =>
      expect(mocks.toastError).toHaveBeenCalledWith(
        "second@example.com 的登录凭据已失效，请重新登录。",
      ),
    );
  });

  it("triggers batch token renewal from the ChatGPT header button and guards synchronous double-clicks", async () => {
    let resolveBatch!: (value: unknown) => void;
    mocks.refreshAllCodexOauthTokens.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          resolveBatch = resolve;
        }),
    );
    const authResult = mocks.useCodexOauth();
    render(<CodexOAuthSection />);

    const renewButton = screen.getByRole("button", { name: "续期 Token" });
    fireEvent.click(renewButton);
    fireEvent.click(renewButton);

    await waitFor(() =>
      expect(mocks.refreshAllCodexOauthTokens).toHaveBeenCalledTimes(1),
    );
    expect(mocks.refreshAllCodexOauthTokens).toHaveBeenCalledWith({
      force: false,
    });

    resolveBatch({
      total: 2,
      refreshed: 1,
      skipped: 1,
      failed: 0,
      rateLimited: false,
      results: [],
    });

    await waitFor(() => expect(authResult.refetchStatus).toHaveBeenCalled());
  });

  it("hides batch renew when all accounts require reauth and reports batch rate limit or failure details", async () => {
    const user = userEvent.setup();
    const authResult = mocks.useCodexOauth();

    mocks.useCodexOauth.mockReturnValueOnce({
      ...authResult,
      accounts: authResult.accounts.map((account: Record<string, unknown>) => ({
        ...account,
        reauth_required: true,
      })),
    });
    const { rerender } = render(<CodexOAuthSection />);
    expect(
      screen.queryByRole("button", { name: "续期 Token" }),
    ).not.toBeInTheDocument();

    mocks.useCodexOauth.mockReturnValue(authResult);
    rerender(<CodexOAuthSection />);

    mocks.refreshAllCodexOauthTokens
      .mockResolvedValueOnce({
        total: 2,
        refreshed: 0,
        skipped: 0,
        failed: 2,
        rateLimited: true,
        results: [
          {
            accountId: "account-1",
            login: "user@example.com",
            status: "failed",
            error: "429",
            requiresReauth: false,
          },
        ],
      })
      .mockResolvedValueOnce({
        total: 2,
        refreshed: 1,
        skipped: 0,
        failed: 1,
        rateLimited: false,
        results: [
          {
            accountId: "account-1",
            login: "user@example.com",
            status: "refreshed",
            requiresReauth: false,
          },
          {
            accountId: "account-2",
            login: "second@example.com",
            status: "failed",
            error: "Refresh Token 失效或已过期",
            requiresReauth: true,
          },
        ],
      });

    await user.click(screen.getByRole("button", { name: "续期 Token" }));
    await waitFor(() =>
      expect(mocks.toastWarning).toHaveBeenCalledWith(
        "触发限流（429），已中止其余账号：成功 0 个，跳过 0 个，失败 2 个。",
      ),
    );

    await user.click(screen.getByRole("button", { name: "续期 Token" }));
    await waitFor(() =>
      expect(mocks.toastWarning).toHaveBeenCalledWith(
        "续期完成：成功 1 个，跳过 0 个，失败 1 个（second@example.com：Refresh Token 失效或已过期）。",
      ),
    );
  });
});
