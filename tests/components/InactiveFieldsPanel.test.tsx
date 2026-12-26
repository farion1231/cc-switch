import type { ReactNode } from "react";
import {
  act,
  fireEvent,
  render,
  renderHook,
  screen,
  waitFor,
} from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { http, HttpResponse } from "msw";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { InactiveFieldsPanel } from "@/components/providers/forms/InactiveFieldsPanel";
import { useSwitchProviderMutation } from "@/lib/query/mutations";
import { server } from "../msw/server";
import { createTestQueryClient } from "../utils/testQueryClient";

const copyTextMock = vi.fn();
vi.mock("@/lib/clipboard", () => ({
  copyText: (...args: unknown[]) => copyTextMock(...args),
}));

const toastSuccess = vi.fn();
const toastError = vi.fn();
vi.mock("@/lib/toast", () => ({
  toast: {
    success: (...args: unknown[]) => toastSuccess(...args),
    error: (...args: unknown[]) => toastError(...args),
    warning: vi.fn(),
    info: vi.fn(),
  },
}));

beforeEach(() => {
  copyTextMock.mockReset().mockResolvedValue(undefined);
  toastSuccess.mockReset();
  toastError.mockReset();
});

// 复制都要经 @/lib/clipboard：macOS / Windows 的 WebView 剪贴板会拒写（#10561）
describe("clipboard callers route through the native helper", () => {
  it("copies an inactive field value and confirms only after the write", async () => {
    render(
      <InactiveFieldsPanel
        fields={[{ path: ["model_reasoning_effort"], value: "high" }]}
        hint="hint"
        action={{ kind: "copy", copiedText: "copied" }}
      />,
    );

    fireEvent.click(
      screen.getByRole("button", { name: "model_reasoning_effort" }),
    );

    await waitFor(() => expect(toastSuccess).toHaveBeenCalledWith("copied"));
    expect(copyTextMock).toHaveBeenCalledWith("high");
  });

  it("does not claim success when the copy fails", async () => {
    copyTextMock.mockRejectedValue(new Error("denied"));
    render(
      <InactiveFieldsPanel
        fields={[{ path: ["model"], value: "gpt" }]}
        hint="hint"
        action={{ kind: "copy", copiedText: "copied" }}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "model" }));

    await waitFor(() => expect(copyTextMock).toHaveBeenCalledWith("gpt"));
    expect(toastSuccess).not.toHaveBeenCalled();
  });

  it("copies the switch failure detail from the error toast action", async () => {
    server.use(
      http.post("http://tauri.local/switch_provider", () =>
        HttpResponse.json("boom", { status: 500 }),
      ),
    );
    const client = createTestQueryClient();
    const wrapper = ({ children }: { children: ReactNode }) => (
      <QueryClientProvider client={client}>{children}</QueryClientProvider>
    );
    const { result } = renderHook(() => useSwitchProviderMutation("claude"), {
      wrapper,
    });

    await act(async () => {
      await result.current.mutateAsync("provider-b").catch(() => undefined);
    });

    await waitFor(() => expect(toastError).toHaveBeenCalled());
    const options = toastError.mock.calls[0][1] as {
      action: { onClick: () => void };
    };
    options.action.onClick();
    expect(copyTextMock).toHaveBeenCalledTimes(1);
    expect(String(copyTextMock.mock.calls[0][0])).toContain("boom");
    client.clear();
  });
});
