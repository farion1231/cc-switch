import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { TooltipProvider } from "@/components/ui/tooltip";
import { XaiOAuthSection } from "@/components/providers/forms/XaiOAuthSection";

const mockUseXaiOauth = vi.hoisted(() => vi.fn());
const mockOpenExternal = vi.hoisted(() => vi.fn(() => Promise.resolve()));

vi.mock("@/lib/api", () => ({
  settingsApi: { openExternal: mockOpenExternal },
}));

vi.mock("@/lib/query/accountPlans", () => ({
  useAccountQuotaPlans: () => ({}),
}));

vi.mock("@/components/providers/forms/hooks/useXaiOauth", () => ({
  useXaiOauth: mockUseXaiOauth,
}));

// 「N 个供应商在用」要读供应商列表（React Query）；这里不关心，给空
vi.mock("@/components/providers/forms/hooks/useManagedAccountUsers", () => ({
  useManagedAccountUsers: () => () => [],
}));

describe("XaiOAuthSection", () => {
  beforeEach(() => {
    mockUseXaiOauth.mockReturnValue({
      accounts: [
        {
          id: "expired-account",
          login: "expired@example.com",
          avatar_url: null,
          authenticated_at: 1,
          github_domain: "x.ai",
          requires_reauth: true,
        },
        {
          id: "usable-account",
          login: "usable@example.com",
          avatar_url: null,
          authenticated_at: 2,
          github_domain: "x.ai",
          requires_reauth: false,
        },
      ],
      defaultAccountId: "usable-account",
      hasAnyAccount: true,
      isAuthenticated: true,
      pollingState: "idle",
      deviceCode: null,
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
    });
  });

  it("keeps a selected account visible when it requires reauthentication", () => {
    render(
      <XaiOAuthSection
        selectedAccountId="expired-account"
        onAccountSelect={vi.fn()}
      />,
    );

    expect(screen.getByRole("combobox")).toHaveTextContent(
      "expired@example.com",
    );
    expect(screen.getByRole("combobox")).toHaveTextContent("凭据已失效");
  });

  it("opens the verification URL via settingsApi.openExternal while polling", async () => {
    mockOpenExternal.mockClear();
    mockUseXaiOauth.mockReturnValue({
      ...mockUseXaiOauth(),
      pollingState: "polling",
      isPolling: true,
      deviceCode: {
        user_code: "ABCD-1234",
        verification_uri: "https://accounts.x.ai/device",
      },
    });

    render(
      <TooltipProvider>
        <XaiOAuthSection
          selectedAccountId="usable-account"
          onAccountSelect={vi.fn()}
        />
      </TooltipProvider>,
    );

    const link = screen.getByRole("link", {
      name: "https://accounts.x.ai/device",
    });
    expect(link).not.toHaveAttribute("target");
    await userEvent.click(link);

    expect(mockOpenExternal).toHaveBeenCalledWith(
      "https://accounts.x.ai/device",
    );
  });
});
