import { fireEvent, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  RaccoonOAuthSection,
  formatRaccoonMultiplier,
} from "@/components/providers/forms/RaccoonOAuthSection";
import { raccoonQuotaState } from "@/components/settings/auth/AccountQuota";
import { writeAuthOpenBrowser } from "@/lib/authLoginLink";
import { renderWithQueryClient } from "../utils/testQueryClient";

const mocks = vi.hoisted(() => ({ invoke: vi.fn(), copy: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));
vi.mock("@/lib/clipboard", () => ({ copyText: mocks.copy }));

function makeStatus(
  accounts: Array<{ id: string; login: string; requires_reauth?: boolean }>,
  defaultId: string | null,
) {
  return {
    provider: "raccoon_oauth",
    authenticated: accounts.some((a) => !a.requires_reauth),
    default_account_id: defaultId,
    accounts: accounts.map((a) => ({
      id: a.id,
      provider: "raccoon_oauth",
      login: a.login,
      avatar_url: null,
      authenticated_at: 1_800_000_000,
      is_default: a.id === defaultId,
      github_domain: "xiaohuanxiong.com",
      reauth_required: false,
      requires_reauth: a.requires_reauth ?? false,
    })),
  };
}

describe("Raccoon OAuth UI helpers", () => {
  it("formats billing multipliers without treating unknown as free", () => {
    expect(formatRaccoonMultiplier("0.25")).toBe("×0.25");
    expect(formatRaccoonMultiplier("x0.05")).toBe("×0.05");
    expect(formatRaccoonMultiplier("×1")).toBe("×1");
    expect(formatRaccoonMultiplier("0")).toBe("免费");
    expect(formatRaccoonMultiplier(null)).toBeNull();
  });

  it("builds points quota state without a fake meter", () => {
    const t = ((
      key: string,
      opts?: { formatted?: string; defaultValue?: string },
    ) =>
      (opts?.defaultValue ?? key).replace(
        "{{formatted}}",
        opts?.formatted ?? "",
      )) as any;
    const state = raccoonQuotaState(
      t,
      {
        success: true,
        availablePoints: 12345,
        requiresReauth: false,
        error: null,
        queriedAt: 1000,
      },
      false,
      "en-US",
    );
    expect(state?.kind).toBe("note");
    if (state?.kind === "note") {
      expect(state.text).toContain("可用积分");
      expect(state.text).toContain("12,345");
    }

    const reauth = raccoonQuotaState(
      t,
      {
        success: false,
        availablePoints: null,
        requiresReauth: true,
        error: "expired",
        queriedAt: 1000,
      },
      false,
    );
    expect(reauth?.kind).toBe("failed");
  });
});

describe("RaccoonOAuthSection", () => {
  beforeEach(() => {
    mocks.invoke.mockReset();
    mocks.copy.mockReset();
    writeAuthOpenBrowser(false);
  });

  it("lists accounts with available points and claims login reward", async () => {
    mocks.invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "auth_get_status") {
        return makeStatus([{ id: "u1", login: "浣熊一号" }], "u1");
      }
      if (cmd === "get_raccoon_oauth_quota") {
        return {
          success: true,
          availablePoints: 8888,
          requiresReauth: false,
          error: null,
          queriedAt: Date.now(),
        };
      }
      if (cmd === "raccoon_oauth_claim_login_reward") {
        return { granted: true, already: false, points: 300, message: "ok" };
      }
      return null;
    });

    renderWithQueryClient(<RaccoonOAuthSection mode="manage" />);

    expect(await screen.findByText("浣熊一号")).toBeTruthy();
    await waitFor(() => {
      expect(
        screen
          .getAllByText(/可用积分/)
          .some((el) => (el.textContent || "").includes("8,888")),
      ).toBe(true);
    });

    fireEvent.click(screen.getByRole("button", { name: /领登录奖励/ }));
    await waitFor(() => {
      expect(mocks.invoke).toHaveBeenCalledWith(
        "raccoon_oauth_claim_login_reward",
        {
          accountId: "u1",
        },
      );
    });
  });

  it("starts OAuth login and completes through pasted callback URL", async () => {
    let loggedIn = false;
    const account = { id: "u-new", login: "新浣熊号", requires_reauth: false };
    mocks.invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "auth_get_status") {
        return loggedIn ? makeStatus([account], "u-new") : makeStatus([], null);
      }
      if (cmd === "auth_start_login") {
        return {
          provider: "raccoon_oauth",
          device_code: "flow-123",
          user_code: "",
          verification_uri:
            "https://xiaohuanxiong.com/code/authorize?state=s1&redirect=http%3A%2F%2F127.0.0.1%3A37913%2Fauth%2Fcallback",
          expires_in: 900,
          interval: 2,
          browser_opened: false,
        };
      }
      if (cmd === "auth_poll_for_account") {
        return loggedIn ? makeStatus([account], "u-new").accounts[0] : null;
      }
      if (cmd === "raccoon_oauth_submit_callback") {
        loggedIn = true;
        return makeStatus([account], "u-new").accounts[0];
      }
      if (cmd === "auth_cancel_login") {
        return true;
      }
      return null;
    });

    const { unmount } = renderWithQueryClient(
      <RaccoonOAuthSection mode="manage" />,
    );

    const addBtn = await screen.findByRole("button", { name: /添加账号/ });
    fireEvent.click(addBtn);

    const toggle = await screen.findByText(/浏览器没有自动跳回/);
    fireEvent.click(toggle);

    const input = await screen.findByLabelText("小浣熊回调链接");
    const callbackUrl = "http://127.0.0.1:37913/auth/callback?code=c1&state=s1";
    fireEvent.change(input, { target: { value: callbackUrl } });
    fireEvent.click(screen.getByRole("button", { name: "提交" }));

    await waitFor(() => {
      expect(mocks.invoke).toHaveBeenCalledWith(
        "raccoon_oauth_submit_callback",
        {
          flowId: "flow-123",
          callbackUrl,
        },
      );
    });

    expect(
      await screen.findByText("新浣熊号", {}, { timeout: 8000 }),
    ).toBeTruthy();
    expect(screen.queryByText(/\{\{[a-zA-Z]+\}\}/)).toBeNull();
    unmount();
  }, 15000);

  it("interpolates the available account count badge in select mode", async () => {
    mocks.invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "auth_get_status") {
        return makeStatus(
          [
            { id: "u1", login: "RaccoonNatalie", requires_reauth: false },
            { id: "u2", login: "失效号", requires_reauth: true },
          ],
          "u1",
        );
      }
      return null;
    });

    renderWithQueryClient(
      <RaccoonOAuthSection
        mode="select"
        selectedAccountId={null}
        onAccountSelect={() => undefined}
      />,
    );

    expect(await screen.findByText("1 个可用账号")).toBeTruthy();
    expect(screen.queryByText(/\{\{[a-zA-Z]+\}\}/)).toBeNull();
  });
});
