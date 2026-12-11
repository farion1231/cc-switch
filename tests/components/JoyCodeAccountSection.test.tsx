import { fireEvent, screen, waitFor } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";
import { JoyCodeAccountSection } from "@/components/settings/auth/JoyCodeAccountSection";
import { RefreshAllQuotaButton } from "@/components/settings/auth/RefreshAllQuotaButton";
import { joyCodeAccountQuery, openJoyCodeAccount } from "@/lib/api/joycode";
import { renderWithQueryClient } from "../utils/testQueryClient";

vi.mock("@/lib/api/joycode", () => ({
  joyCodeAccountQuery: { queryKey: ["joycode", "account"], queryFn: vi.fn() },
  openJoyCodeAccount: vi.fn(),
}));

beforeEach(() => {
  vi.mocked(joyCodeAccountQuery.queryFn).mockReset();
  vi.mocked(openJoyCodeAccount).mockReset();
});

it("opens JoyCode for login and refreshes its local identity from Refresh All", async () => {
  vi.mocked(joyCodeAccountQuery.queryFn).mockResolvedValue(null);
  renderWithQueryClient(
    <>
      <JoyCodeAccountSection helpSide="top" />
      <RefreshAllQuotaButton />
    </>,
  );
  fireEvent.click(
    await screen.findByRole("button", { name: "joycode.accountSignIn" }),
  );
  await waitFor(() => expect(openJoyCodeAccount).toHaveBeenCalledOnce());
  expect(screen.getByText("joycode.accountSignedOut")).toBeInTheDocument();
  vi.mocked(joyCodeAccountQuery.queryFn).mockResolvedValue({
    name: "Demo User",
    account: "demo.erp",
    tenant: "JD",
  });
  fireEvent.click(
    screen.getByRole("button", {
      name: /全部刷新|authCenter.quota.refreshAll/,
    }),
  );
  expect(await screen.findByText("Demo User")).toBeInTheDocument();
  expect(screen.getByText("demo.erp · JD")).toBeInTheDocument();
  expect(
    screen.getByRole("button", { name: "joycode.accountManage" }),
  ).toBeEnabled();
});

it("distinguishes unreadable state from signed out and retries", async () => {
  vi.mocked(joyCodeAccountQuery.queryFn)
    .mockRejectedValueOnce(new Error("invalid file"))
    .mockResolvedValue({ name: null, account: null, tenant: null });
  renderWithQueryClient(<JoyCodeAccountSection helpSide="bottom" />);
  expect(
    await screen.findByText("joycode.accountReadFailed"),
  ).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "common.retry" }));
  expect(
    await screen.findByText("joycode.accountSignedIn"),
  ).toBeInTheDocument();
  vi.mocked(openJoyCodeAccount).mockRejectedValueOnce(new Error("no handler"));
  fireEvent.click(
    screen.getByRole("button", { name: "joycode.accountManage" }),
  );
  expect(
    await screen.findByText(/joycode.accountOpenFailed/),
  ).toBeInTheDocument();
});
