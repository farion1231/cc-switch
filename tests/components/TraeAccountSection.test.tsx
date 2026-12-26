import type { ReactElement } from "react";
import { QueryClientProvider } from "@tanstack/react-query";
import { render as rtlRender, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { TraeAccountSection } from "@/components/settings/auth/TraeAccountSection";
import { createTestQueryClient } from "../utils/testQueryClient";

const mocks = vi.hoisted(() => ({
  list: vi.fn(),
  upsert: vi.fn(),
  remove: vi.fn(),
  switchAccount: vi.fn(),
}));

vi.mock("@/lib/api/trae", () => ({
  traeApi: {
    list: mocks.list,
    upsert: mocks.upsert,
    remove: mocks.remove,
    switchAccount: mocks.switchAccount,
  },
}));

const render = (ui: ReactElement) =>
  rtlRender(
    <QueryClientProvider client={createTestQueryClient()}>
      {ui}
    </QueryClientProvider>,
  );

const account = (id: string, name: string, isDefault = false) => ({
  id,
  name,
  url: `https://${id}/v1/chat/completions`,
  keyTail: "abcd",
  vendor: null,
  addedAt: 0,
  isDefault,
});

describe("TraeAccountSection", () => {
  beforeEach(() => {
    mocks.list.mockReset();
    mocks.upsert.mockReset();
    mocks.remove.mockReset();
    mocks.switchAccount.mockReset();
    mocks.list.mockResolvedValue([
      account("api.deepseek.com", "DeepSeek", true),
      account("api.example.com", "Example"),
    ]);
    mocks.upsert.mockResolvedValue(account("api.example.com", "Example"));
    mocks.remove.mockResolvedValue(true);
    mocks.switchAccount.mockResolvedValue(undefined);
  });

  it("lists accounts and switches or removes them from the account menu", async () => {
    render(<TraeAccountSection />);

    expect(await screen.findByText("DeepSeek")).toBeInTheDocument();
    expect(
      screen.getByText(/api\.deepseek\.com\/v1\/chat\/completions/),
    ).toBeInTheDocument();
    expect(screen.getAllByText(/abcd/).length).toBeGreaterThan(0);
    expect(screen.getByText("Example")).toBeInTheDocument();
    expect(screen.getByText("trae.account.current")).toBeInTheDocument();

    await userEvent.click(
      screen.getByRole("button", { name: "Example 的更多操作" }),
    );
    await userEvent.click(
      await screen.findByRole("menuitem", { name: "trae.account.switch" }),
    );
    await waitFor(() =>
      expect(mocks.switchAccount).toHaveBeenCalledWith("api.example.com"),
    );

    await userEvent.click(
      screen.getByRole("button", { name: "DeepSeek 的更多操作" }),
    );
    await userEvent.click(
      await screen.findByRole("menuitem", { name: /删除账号/ }),
    );
    await waitFor(() =>
      expect(mocks.remove).toHaveBeenCalledWith("api.deepseek.com"),
    );
  });

  it("adds an API-key account keyed by the endpoint host", async () => {
    render(<TraeAccountSection />);
    await screen.findByText("DeepSeek");

    await userEvent.click(screen.getByRole("button", { name: "添加账号" }));
    await userEvent.type(screen.getByLabelText("trae.account.name"), "Example");
    await userEvent.type(
      screen.getByLabelText("trae.account.url"),
      "https://api.example.com/v1/chat/completions",
    );
    await userEvent.type(
      screen.getByLabelText("trae.account.key"),
      "sk-test-1234",
    );
    await userEvent.click(screen.getByRole("button", { name: "common.save" }));

    await waitFor(() =>
      expect(mocks.upsert).toHaveBeenCalledWith({
        accountId: "api.example.com",
        name: "Example",
        url: "https://api.example.com/v1/chat/completions",
        apiKey: "sk-test-1234",
      }),
    );
  });
});
