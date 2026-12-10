import { QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { CodexTakeoverNotice } from "@/components/providers/CodexTakeoverNotice";
import { createTestQueryClient } from "../utils/testQueryClient";

const invokeMock = vi.hoisted(() => vi.fn());

vi.mock("@tauri-apps/api/core", () => ({ invoke: invokeMock }));
vi.mock("@/components/providers/CodexRestoreLogin", () => ({
  CodexRestoreLogin: () => <button type="button">restore-login</button>,
}));

function status(overrides: Partial<Record<string, unknown>> = {}) {
  return {
    placeholder: true,
    proven: false,
    declaredByCard: false,
    stashCandidates: 0,
    managedCandidates: 0,
    needsRecovery: false,
    ...overrides,
  };
}

function renderNotice() {
  const client = createTestQueryClient();
  return render(
    <QueryClientProvider client={client}>
      <CodexTakeoverNotice />
    </QueryClientProvider>,
  );
}

describe("CodexTakeoverNotice", () => {
  beforeEach(() => {
    invokeMock.mockReset();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("hides itself when Codex is not on a placeholder key", async () => {
    invokeMock.mockResolvedValue(
      status({ placeholder: false, needsRecovery: false }),
    );
    const { container } = renderNotice();
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("codex_takeover_status"),
    );
    expect(container).toBeEmptyDOMElement();
  });

  // review #8390 第 5 条：用户自己 `codex login --api-key`、卡里也声明同一份 Key 时，
  // 形状和「接管期占位」完全一样，但不能报成损坏。
  it("stays hidden for a legitimate api-key login with nothing to restore", async () => {
    invokeMock.mockResolvedValue(
      status({ placeholder: true, declaredByCard: true, needsRecovery: false }),
    );
    const { container } = renderNotice();
    await waitFor(() => expect(invokeMock).toHaveBeenCalled());
    expect(container).toBeEmptyDOMElement();
  });

  it("claims a placeholder takeover only when the proof says so", async () => {
    invokeMock.mockResolvedValue(
      status({
        proven: true,
        stashCandidates: 2,
        managedCandidates: 1,
        needsRecovery: true,
      }),
    );
    renderNotice();

    const alert = await screen.findByTestId("codex-takeover-notice");
    expect(alert).toHaveTextContent("with a placeholder API key");
    expect(alert).toHaveTextContent("2 in the login stash");
    expect(alert).toHaveTextContent("1 managed accounts");
    expect(screen.getByText("restore-login")).toBeInTheDocument();
  });

  it("softens the title when the card declares the key itself", async () => {
    invokeMock.mockResolvedValue(
      status({ declaredByCard: true, stashCandidates: 1, needsRecovery: true }),
    );
    renderNotice();

    const alert = await screen.findByTestId("codex-takeover-notice");
    expect(alert).toHaveTextContent("declared by the current card");
    expect(alert).not.toHaveTextContent("placeholder API key");
  });

  it("offers the restore entry without a proof when a login can be recovered", async () => {
    invokeMock.mockResolvedValue(
      status({ stashCandidates: 1, needsRecovery: true }),
    );
    renderNotice();

    const alert = await screen.findByTestId("codex-takeover-notice");
    expect(alert).toHaveTextContent("Codex is signed in with an API key");
    expect(screen.getByText("restore-login")).toBeInTheDocument();
  });

  it("asks the user to sign in again when nothing can be restored", async () => {
    invokeMock.mockResolvedValue(status({ proven: true, needsRecovery: true }));
    renderNotice();

    const alert = await screen.findByTestId("codex-takeover-notice");
    expect(alert).toHaveTextContent("Sign in again");
    expect(screen.queryByText("restore-login")).toBeNull();
  });

  it("rechecks periodically so the banner disappears after a restore", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    invokeMock
      .mockResolvedValueOnce(status({ proven: true, needsRecovery: true }))
      .mockResolvedValue(status({ placeholder: false, needsRecovery: false }));

    renderNotice();
    await waitFor(() => expect(invokeMock).toHaveBeenCalledTimes(1));

    // 3 秒后重新检测：状态已经修好，横幅消失。
    await act(async () => {
      await vi.advanceTimersByTimeAsync(3_100);
    });
    await waitFor(() =>
      expect(invokeMock.mock.calls.length).toBeGreaterThan(1),
    );
    await waitFor(() =>
      expect(screen.queryByTestId("codex-takeover-notice")).toBeNull(),
    );
  });

  it("stays hidden when detection fails", async () => {
    invokeMock.mockRejectedValue(new Error("boom"));
    const { container } = renderNotice();
    await waitFor(() => expect(invokeMock).toHaveBeenCalled());
    expect(container).toBeEmptyDOMElement();
  });
});
