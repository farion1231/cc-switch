import { QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { CodexRestoreLogin } from "@/components/providers/CodexRestoreLogin";
import { createTestQueryClient } from "../utils/testQueryClient";

const invoke = vi.hoisted(() => vi.fn());

vi.mock("@tauri-apps/api/core", () => ({ invoke }));

// `expires_at` 是秒级时间戳；用相对当前时间的值，免得用例随系统时钟变味。
const nowSeconds = Math.floor(Date.now() / 1000);
const expiredAt = nowSeconds - 3600;
const freshAt = nowSeconds + 3600;

const preview = {
  candidates: [
    {
      id: "stash-fresh",
      user: "sub:fake-user",
      account: "workspace-fresh",
      expires_at: freshAt,
    },
    {
      id: "stash-expired",
      user: "sub:fake-user",
      account: "workspace-expired",
      expires_at: expiredAt,
    },
  ],
  managed_candidates: [
    {
      id: "managed-ready",
      display_name: "Fake managed account",
      reauth_required: false,
      identity_snapshot: "identity-hash-ready",
    },
    {
      id: "managed-reauth",
      display_name: "Needs sign in",
      reauth_required: true,
      identity_snapshot: null,
    },
  ],
  auth_snapshot: "auth-hash",
  stash_snapshot: "stash-hash",
  takeover_snapshot: "takeover-hash",
  context_snapshot: "context-hash",
  managed_snapshot: "managed-hash",
};

const previewCommands: string[] = [];

function mockPreview() {
  invoke.mockImplementation(async (command: string) =>
    command === "preview_codex_login_restore" ? preview : undefined,
  );
}

function renderRestore() {
  const client = createTestQueryClient();
  const view = render(
    <QueryClientProvider client={client}>
      <CodexRestoreLogin />
    </QueryClientProvider>,
  );
  return { client, ...view };
}

type User = ReturnType<typeof userEvent.setup>;

async function openDialog(user: User) {
  await user.click(
    screen.getByRole("button", { name: /Restore a saved ChatGPT login/i }),
  );
}

// 断言用 i18n 的英文 defaultValue：setupTests 里 i18n 用的是空资源包，
// 所以 t() 会回落到组件里写的 defaultValue。
const confirmButton = () =>
  screen.queryByRole("button", { name: /Restore selected login/i });

const expiredHint = () => /Codex refreshes it after restoring/i;

describe("CodexRestoreLogin", () => {
  beforeEach(() => {
    invoke.mockReset();
    previewCommands.length = 0;
  });

  // 需求 1：`expires_at` 过期不再禁用单选项，只给「恢复后 Codex 自己刷新」的提示，
  // 并且过期的那条要能真的提交上去。
  it("keeps an expired stash candidate selectable, hinted and submittable", async () => {
    mockPreview();
    const user = userEvent.setup();
    renderRestore();

    await openDialog(user);

    const expired = await screen.findByRole("radio", {
      name: /workspace-expired/,
    });
    expect(expired).not.toBeDisabled();
    expect(expired).not.toBeChecked();
    // 过期只提示，不禁用。
    expect(await screen.findByText(expiredHint())).toBeInTheDocument();
    // 还没选之前不能提交。
    expect(confirmButton()).toBeDisabled();
    expect(invoke).toHaveBeenCalledTimes(1);

    await user.click(expired);
    expect(expired).toBeChecked();

    await user.click(confirmButton() as HTMLElement);

    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("restore_codex_login", {
        selectedId: "stash-expired",
        authSnapshot: "auth-hash",
        stashSnapshot: "stash-hash",
        takeoverSnapshot: "takeover-hash",
      }),
    );
    // stash 来源只发两个快照之外的证明字段，不会误走托管命令。
    expect(invoke).not.toHaveBeenCalledWith(
      "restore_codex_managed_login",
      expect.anything(),
    );
  });

  // 需求 2：托管账号提交时，四个参数必须原样来自 preview。
  it("sends the managed snapshots carried by the preview", async () => {
    mockPreview();
    const user = userEvent.setup();
    renderRestore();

    await openDialog(user);
    await user.click(
      await screen.findByRole("radio", { name: /Fake managed account/ }),
    );
    await user.click(confirmButton() as HTMLElement);

    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("restore_codex_managed_login", {
        accountId: "managed-ready",
        identitySnapshot: "identity-hash-ready",
        contextSnapshot: "context-hash",
        managedSnapshot: "managed-hash",
        authSnapshot: "auth-hash",
        stashSnapshot: "stash-hash",
        takeoverSnapshot: "takeover-hash",
      }),
    );
    expect(invoke).not.toHaveBeenCalledWith("restore_codex_login", {
      selectedId: "managed-ready",
      authSnapshot: "auth-hash",
      stashSnapshot: "stash-hash",
      takeoverSnapshot: "takeover-hash",
    });
  });

  // 需求 3：`reauth_required` 的托管候选依旧不可选。
  it("leaves a managed account that needs signing in unselectable", async () => {
    mockPreview();
    const user = userEvent.setup();
    renderRestore();

    await openDialog(user);
    const reauth = await screen.findByRole("radio", {
      name: /Needs sign in/,
    });
    expect(reauth).toBeDisabled();

    await user.click(reauth);
    expect(reauth).not.toBeChecked();
    // 没有选中项，确认按钮保持禁用，两个恢复命令都没发。
    expect(confirmButton()).toBeDisabled();
    expect(invoke).not.toHaveBeenCalledWith(
      "restore_codex_managed_login",
      expect.anything(),
    );
    expect(invoke).not.toHaveBeenCalledWith(
      "restore_codex_login",
      expect.anything(),
    );
  });

  // 需求 4：失败时显示错误、清空 preview，只能重开对话框再来。
  it("shows the error and drops the preview after a failed restore", async () => {
    invoke.mockImplementation(async (command: string) => {
      if (command === "preview_codex_login_restore") {
        previewCommands.push(command);
        return preview;
      }
      throw new Error("snapshot changed");
    });
    const user = userEvent.setup();
    renderRestore();

    await openDialog(user);
    await user.click(
      await screen.findByRole("radio", { name: /workspace-fresh/ }),
    );
    await user.click(confirmButton() as HTMLElement);

    expect(await screen.findByRole("alert")).toHaveTextContent(
      "snapshot changed",
    );
    // preview 被清空：确认按钮和候选一起消失。
    expect(confirmButton()).toBeNull();
    expect(screen.queryByRole("radio")).toBeNull();

    // 关掉再打开才会重新取 preview，错误也一并清掉。
    await user.click(screen.getByRole("button", { name: "Close" }));
    await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());

    await openDialog(user);
    expect(
      await screen.findByRole("radio", { name: /workspace-fresh/ }),
    ).toBeInTheDocument();
    expect(screen.queryByRole("alert")).toBeNull();
    expect(previewCommands).toHaveLength(2);
  });

  // 需求 5：成功后给成功文案，并且 invalidate `codex-takeover-status`。
  it("reports success and invalidates the takeover status query", async () => {
    mockPreview();
    const user = userEvent.setup();
    const { client } = renderRestore();
    const invalidate = vi.spyOn(client, "invalidateQueries");

    await openDialog(user);
    await user.click(
      await screen.findByRole("radio", { name: /workspace-fresh/ }),
    );
    await user.click(confirmButton() as HTMLElement);

    await waitFor(() =>
      expect(screen.getByRole("status")).toHaveTextContent(/Login restored/i),
    );
    await waitFor(() =>
      expect(invalidate).toHaveBeenCalledWith({
        queryKey: ["codex-takeover-status"],
      }),
    );
    expect(screen.queryByRole("alert")).toBeNull();
    expect(confirmButton()).toBeNull();
  });

  // 补充：`expires_at` 为 null（过期时间未知）走同一条提示路径，也不禁用。
  it("treats an unknown expiry as refreshable rather than unusable", async () => {
    invoke.mockImplementation(async (command: string) =>
      command === "preview_codex_login_restore"
        ? {
            ...preview,
            candidates: [
              {
                id: "stash-unknown",
                user: "sub:fake-user",
                account: "workspace-unknown",
                expires_at: null,
              },
            ],
          }
        : undefined,
    );
    const user = userEvent.setup();
    renderRestore();

    await openDialog(user);
    const unknown = await screen.findByRole("radio", {
      name: /workspace-unknown/,
    });
    expect(unknown).not.toBeDisabled();
    expect(await screen.findByText(expiredHint())).toBeInTheDocument();
  });
});
