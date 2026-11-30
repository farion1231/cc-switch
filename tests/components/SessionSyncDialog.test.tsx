import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { SessionSyncDialog } from "@/components/sessions/SessionSyncDialog";
import { sessionsApi } from "@/lib/api/sessions";
import i18n from "i18next";
import zh from "@/i18n/locales/zh.json";
import type { SessionMeta } from "@/types";

const dialog = vi.hoisted(() => ({ open: vi.fn() }));
vi.mock("@tauri-apps/plugin-dialog", () => dialog);

const session: SessionMeta = {
  providerId: "codex",
  sessionId: "123e4567-e89b-12d3-a456-426614174000",
  title: "Portable conversation",
  sourcePath: "/sessions/original.jsonl",
  projectDir: "/project",
};
const remote = {
  revision: "a".repeat(64),
  providerId: "codex" as const,
  sessionId: session.sessionId,
  title: session.title!,
  projectDir: "/remote-project",
  createdAt: 1,
};

function mount() {
  const client = new QueryClient();
  const onClose = vi.fn();
  const view = render(
    <QueryClientProvider client={client}>
      <SessionSyncDialog
        sessions={[
          session,
          { ...session, providerId: "hermes", title: "Other tool" },
        ]}
        onClose={onClose}
      />
    </QueryClientProvider>,
  );
  return { ...view, client, onClose };
}

const passphraseInput = () => screen.getByLabelText(/共享加密口令/);

describe("SessionSyncDialog", () => {
  beforeEach(() => {
    i18n.addResourceBundle(
      "zh",
      "translation",
      { sessionSync: zh.sessionSync },
      true,
      true,
    );
    vi.restoreAllMocks();
    Element.prototype.scrollIntoView ??= vi.fn();
    dialog.open.mockReset();
  });

  it("requires a passphrase and explicit session selection before uploading", async () => {
    const upload = vi
      .spyOn(sessionsApi, "uploadRevision")
      .mockResolvedValue(remote);
    mount();
    expect(screen.getByRole("button", { name: "上传加密修订" })).toBeDisabled();
    expect(
      screen.queryByRole("option", { name: /Other tool/ }),
    ).not.toBeInTheDocument();
    fireEvent.change(passphraseInput(), {
      target: { value: "shared test passphrase" },
    });
    expect(screen.getByRole("button", { name: "上传加密修订" })).toBeDisabled();
    await userEvent.click(screen.getByRole("combobox"));
    expect(
      screen.queryByRole("option", { name: /Other tool/ }),
    ).not.toBeInTheDocument();
    await userEvent.click(
      screen.getByRole("option", { name: /Portable conversation/ }),
    );
    await userEvent.click(screen.getByRole("button", { name: "上传加密修订" }));
    await waitFor(() =>
      expect(upload).toHaveBeenCalledWith(
        {
          providerId: "codex",
          sessionId: session.sessionId,
          sourcePath: session.sourcePath,
        },
        "shared test passphrase",
      ),
    );
    expect(await screen.findByRole("status")).toHaveTextContent(
      "加密会话已上传",
    );
  });

  it("restores only after choosing a local project and clears listings after changing passphrases", async () => {
    vi.spyOn(sessionsApi, "listRevisions").mockResolvedValue([remote]);
    const restore = vi
      .spyOn(sessionsApi, "restoreRevision")
      .mockResolvedValue("/sessions/new.jsonl");
    const { client } = mount();
    const invalidate = vi.spyOn(client, "invalidateQueries");
    fireEvent.change(passphraseInput(), {
      target: { value: "shared test passphrase" },
    });
    await userEvent.click(screen.getByRole("button", { name: "加载远端会话" }));
    const button = await screen.findByRole("button", { name: "恢复为新会话" });
    dialog.open.mockResolvedValueOnce(null);
    await userEvent.click(button);
    await waitFor(() => expect(dialog.open).toHaveBeenCalledTimes(1));
    expect(restore).not.toHaveBeenCalled();
    dialog.open.mockResolvedValueOnce("/local-project");
    await waitFor(() => expect(button).toBeEnabled());
    await userEvent.click(button);
    await waitFor(() =>
      expect(restore).toHaveBeenCalledWith(
        remote.revision,
        "/local-project",
        "shared test passphrase",
      ),
    );
    expect(invalidate).toHaveBeenCalledWith({ queryKey: ["sessions"] });
    fireEvent.change(passphraseInput(), {
      target: { value: "another test passphrase" },
    });
    expect(
      screen.queryByRole("button", { name: "恢复为新会话" }),
    ).not.toBeInTheDocument();
  });

  it("shows decryption errors and drops the passphrase when unmounted", async () => {
    vi.spyOn(sessionsApi, "listRevisions").mockRejectedValue(
      new Error("Unable to decrypt sessions"),
    );
    const first = mount();
    fireEvent.change(passphraseInput(), {
      target: { value: "shared test passphrase" },
    });
    await userEvent.click(screen.getByRole("button", { name: "加载远端会话" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Unable to decrypt sessions",
    );
    first.unmount();
    mount();
    expect(passphraseInput()).toHaveValue("");
  });
});
