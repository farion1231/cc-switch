import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import { describe, it, expect, vi, beforeEach } from "vitest";
import "@testing-library/jest-dom";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";

import { WebdavSyncSection } from "@/components/settings/WebdavSyncSection";
import type { S3SyncSettings, WebDavSyncSettings } from "@/types";

const toastSuccessMock = vi.fn();
const toastErrorMock = vi.fn();
const toastWarningMock = vi.fn();
const toastInfoMock = vi.fn();

vi.mock("sonner", () => ({
  toast: {
    success: (...args: unknown[]) => toastSuccessMock(...args),
    error: (...args: unknown[]) => toastErrorMock(...args),
    warning: (...args: unknown[]) => toastWarningMock(...args),
    info: (...args: unknown[]) => toastInfoMock(...args),
  },
}));

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string) => key,
  }),
}));

vi.mock("@/components/ui/button", () => ({
  Button: ({ children, ...props }: any) => (
    <button {...props}>{children}</button>
  ),
}));

vi.mock("@/components/ui/input", () => ({
  Input: (props: any) => <input {...props} />,
}));

vi.mock("@/components/ui/switch", () => ({
  Switch: ({ checked, onCheckedChange, ...props }: any) => (
    <button
      role="switch"
      aria-checked={checked}
      onClick={() => onCheckedChange?.(!checked)}
      {...props}
    />
  ),
}));

vi.mock("@/components/ui/select", () => ({
  Select: ({ value, onValueChange, children }: any) => (
    <select
      data-testid="webdav-preset-select"
      value={value}
      onChange={(event) => onValueChange?.(event.target.value)}
    >
      {children}
    </select>
  ),
  SelectTrigger: ({ children }: any) => <>{children}</>,
  SelectValue: () => null,
  SelectContent: ({ children }: any) => <>{children}</>,
  SelectItem: ({ value, children }: any) => (
    <option value={value}>{children}</option>
  ),
}));

vi.mock("@/components/ui/dialog", () => ({
  Dialog: ({ open, children }: any) => (open ? <div>{children}</div> : null),
  DialogContent: ({ children }: any) => <div>{children}</div>,
  DialogDescription: ({ children }: any) => <div>{children}</div>,
  DialogFooter: ({ children }: any) => <div>{children}</div>,
  DialogHeader: ({ children }: any) => <div>{children}</div>,
  DialogTitle: ({ children }: any) => <h2>{children}</h2>,
}));

const { settingsApiMock } = vi.hoisted(() => ({
  settingsApiMock: {
    webdavTestConnection: vi.fn(),
    webdavSyncSaveSettings: vi.fn(),
    webdavSyncFetchRemoteInfo: vi.fn(),
    webdavSynchronize: vi.fn(),
    webdavSyncUpload: vi.fn(),
    webdavSyncDownload: vi.fn(),
    webdavSyncClearSettings: vi.fn(),
    s3TestConnection: vi.fn(),
    s3SyncSaveSettings: vi.fn(),
    s3SyncFetchRemoteInfo: vi.fn(),
    s3SyncUpload: vi.fn(),
    s3SyncDownload: vi.fn(),
    s3SyncClearSettings: vi.fn(),
  },
}));

vi.mock("@/lib/api", () => ({
  settingsApi: settingsApiMock,
}));

const baseConfig: WebDavSyncSettings = {
  enabled: true,
  baseUrl: "https://dav.example.com/dav/",
  username: "alice",
  password: "secret",
  remoteRoot: "cc-switch-sync",
  profile: "default",
  autoSync: false,
  status: {},
};

const baseS3Config: S3SyncSettings = {
  enabled: true,
  region: "us-east-1",
  bucket: "my-bucket",
  accessKeyId: "AKIDEXAMPLE",
  secretAccessKey: "s3-secret",
  endpoint: "",
  remoteRoot: "cc-switch-sync",
  profile: "default",
  autoSync: false,
  status: {},
};

function renderSection(config?: WebDavSyncSettings, s3Config?: S3SyncSettings) {
  const client = new QueryClient({
    defaultOptions: {
      queries: { retry: false },
      mutations: { retry: false },
    },
  });
  const view = render(
    <QueryClientProvider client={client}>
      <WebdavSyncSection config={config} s3Config={s3Config} />
    </QueryClientProvider>,
  );
  return { ...view, client };
}

describe("WebdavSyncSection", () => {
  beforeEach(() => {
    toastSuccessMock.mockReset();
    toastErrorMock.mockReset();
    toastWarningMock.mockReset();
    toastInfoMock.mockReset();
    settingsApiMock.webdavTestConnection.mockReset();
    settingsApiMock.webdavSyncSaveSettings.mockReset();
    settingsApiMock.webdavSyncFetchRemoteInfo.mockReset();
    settingsApiMock.webdavSynchronize.mockReset();
    settingsApiMock.webdavSynchronize.mockResolvedValue({
      status: "unchanged",
      applied: false,
    });
    settingsApiMock.webdavSyncUpload.mockReset();
    settingsApiMock.webdavSyncDownload.mockReset();
    settingsApiMock.webdavSyncClearSettings.mockReset();
    settingsApiMock.webdavSyncClearSettings.mockResolvedValue({
      success: true,
    });
    settingsApiMock.s3TestConnection.mockReset();
    settingsApiMock.s3SyncSaveSettings.mockReset();
    settingsApiMock.s3SyncFetchRemoteInfo.mockReset();
    settingsApiMock.s3SyncUpload.mockReset();
    settingsApiMock.s3SyncDownload.mockReset();
    settingsApiMock.s3SyncClearSettings.mockReset();
    settingsApiMock.s3SyncClearSettings.mockResolvedValue({ success: true });

    settingsApiMock.webdavSyncSaveSettings.mockResolvedValue({ success: true });
    settingsApiMock.s3TestConnection.mockResolvedValue({
      success: true,
      message: "ok",
    });
    settingsApiMock.s3SyncSaveSettings.mockResolvedValue({ success: true });
    settingsApiMock.webdavTestConnection.mockResolvedValue({
      success: true,
      message: "ok",
    });
    settingsApiMock.webdavSyncFetchRemoteInfo.mockResolvedValue({
      deviceName: "My MacBook",
      createdAt: "2026-02-01T10:00:00Z",
      snapshotId: "snapshot-1",
      version: 2,
      compatible: true,
      artifacts: ["db.sql", "skills.zip"],
    });
    settingsApiMock.webdavSyncUpload.mockResolvedValue({ status: "uploaded" });
    settingsApiMock.webdavSyncDownload.mockResolvedValue({
      status: "downloaded",
    });
  });

  it("synchronizes both directions and refreshes the visible data", async () => {
    const { client } = renderSection(baseConfig);
    const invalidate = vi.spyOn(client, "invalidateQueries");
    fireEvent.click(
      screen.getByRole("button", { name: "settings.webdavSync.synchronize" }),
    );
    await waitFor(() =>
      expect(settingsApiMock.webdavSynchronize).toHaveBeenCalledWith(undefined),
    );
    await waitFor(() => expect(invalidate).toHaveBeenCalled());
    expect(settingsApiMock.webdavSyncUpload).not.toHaveBeenCalled();
  });

  it.each(["synchronize", "upload", "download"] as const)(
    "refreshes data after %s fails following local recovery",
    async (action) => {
      const request = {
        synchronize: settingsApiMock.webdavSynchronize,
        upload: settingsApiMock.webdavSyncUpload,
        download: settingsApiMock.webdavSyncDownload,
      }[action];
      request.mockRejectedValueOnce(new Error("network failed after recovery"));
      const { client } = renderSection(baseConfig);
      const invalidate = vi.spyOn(client, "invalidateQueries");

      fireEvent.click(
        screen.getByRole("button", { name: `settings.webdavSync.${action}` }),
      );
      if (action !== "synchronize") {
        const confirm =
          action === "upload" ? "confirmUpload" : "confirmDownload";
        fireEvent.click(
          await screen.findByRole("button", {
            name: `settings.webdavSync.${confirm}.confirm`,
          }),
        );
      }

      await waitFor(() => expect(request).toHaveBeenCalled());
      await waitFor(() =>
        expect(toastErrorMock).toHaveBeenCalledWith(
          `settings.webdavSync.${action}Failed`,
        ),
      );
      expect(toastSuccessMock).not.toHaveBeenCalled();
      await waitFor(() => expect(invalidate).toHaveBeenCalled());
    },
  );

  it("resolves individual conflicts using the comparison token", async () => {
    settingsApiMock.webdavSynchronize.mockResolvedValueOnce({
      status: "conflicts",
      token: "comparison-1",
      conflicts: [
        {
          id: "provider-name",
          entity: "providers",
          field: "name",
          kind: "edit_edit",
        },
      ],
    });
    renderSection(baseConfig);
    fireEvent.click(
      screen.getByRole("button", { name: "settings.webdavSync.synchronize" }),
    );
    await screen.findByText("settings.webdavSync.conflicts.title");
    const confirm = screen.getByRole("button", {
      name: "settings.webdavSync.conflicts.apply",
    });
    expect(confirm).toBeDisabled();
    fireEvent.click(
      screen.getByRole("button", {
        name: "settings.webdavSync.conflicts.local",
      }),
    );
    fireEvent.click(confirm);
    await waitFor(() =>
      expect(settingsApiMock.webdavSynchronize).toHaveBeenLastCalledWith({
        token: "comparison-1",
        choices: { "provider-name": "local" },
      }),
    );
  });

  it.each(["upload", "download"] as const)(
    "opens pending transaction conflicts during overwrite %s",
    async (action) => {
      const request =
        action === "upload"
          ? settingsApiMock.webdavSyncUpload
          : settingsApiMock.webdavSyncDownload;
      request.mockResolvedValueOnce({
        status: "conflicts",
        token: "pending-comparison",
        conflicts: [
          { id: "pending-edit", entity: "prompts", kind: "edit_edit" },
        ],
        warning: "projection incomplete",
      });
      renderSection(baseConfig);
      fireEvent.click(
        screen.getByRole("button", { name: `settings.webdavSync.${action}` }),
      );
      const confirmation =
        action === "upload" ? "confirmUpload" : "confirmDownload";
      fireEvent.click(
        await screen.findByRole("button", {
          name: `settings.webdavSync.${confirmation}.confirm`,
        }),
      );

      await screen.findByText("settings.webdavSync.conflicts.title");
      expect(toastSuccessMock).not.toHaveBeenCalled();
      expect(toastWarningMock).toHaveBeenCalledWith("projection incomplete");
      fireEvent.click(
        screen.getByRole("button", {
          name: "settings.webdavSync.conflicts.local",
        }),
      );
      fireEvent.click(
        screen.getByRole("button", {
          name: "settings.webdavSync.conflicts.apply",
        }),
      );
      await waitFor(() =>
        expect(settingsApiMock.webdavSynchronize).toHaveBeenLastCalledWith({
          token: "pending-comparison",
          choices: { "pending-edit": "local" },
        }),
      );
    },
  );

  it.each(["upload", "download"] as const)(
    "reports projection warnings after overwrite %s",
    async (action) => {
      const request =
        action === "upload"
          ? settingsApiMock.webdavSyncUpload
          : settingsApiMock.webdavSyncDownload;
      request.mockResolvedValueOnce({
        status: "synced",
        applied: true,
        warning: "projection incomplete",
      });
      renderSection(baseConfig);
      fireEvent.click(
        screen.getByRole("button", { name: `settings.webdavSync.${action}` }),
      );
      const confirmation =
        action === "upload" ? "confirmUpload" : "confirmDownload";
      fireEvent.click(
        await screen.findByRole("button", {
          name: `settings.webdavSync.${confirmation}.confirm`,
        }),
      );

      await waitFor(() =>
        expect(toastWarningMock).toHaveBeenCalledWith("projection incomplete"),
      );
      expect(toastSuccessMock).not.toHaveBeenCalled();
    },
  );

  it("shows auto sync error callout when last auto sync failed", () => {
    renderSection({
      ...baseConfig,
      status: {
        lastError: "network timeout",
        lastErrorSource: "auto",
      },
    });

    expect(
      screen.getByText("settings.webdavSync.autoSyncLastErrorTitle"),
    ).toBeInTheDocument();
    expect(screen.getByText("network timeout")).toBeInTheDocument();
  });

  it("does not show auto sync error callout for manual sync errors", () => {
    renderSection({
      ...baseConfig,
      status: {
        lastError: "manual upload failed",
        lastErrorSource: "manual",
      },
    });

    expect(
      screen.queryByText("settings.webdavSync.autoSyncLastErrorTitle"),
    ).not.toBeInTheDocument();
  });

  it("does not show auto sync error callout when source is missing", () => {
    renderSection({
      ...baseConfig,
      autoSync: true,
      status: {
        lastError: "legacy error without source",
      },
    });

    expect(
      screen.queryByText("settings.webdavSync.autoSyncLastErrorTitle"),
    ).not.toBeInTheDocument();
  });

  it("hides the clear button when nothing is saved", () => {
    renderSection(undefined);

    expect(
      screen.queryByRole("button", { name: "settings.webdavSync.clear" }),
    ).not.toBeInTheDocument();
  });

  it("clears the saved config after confirmation and empties the form", async () => {
    renderSection(baseConfig);

    fireEvent.click(
      screen.getByRole("button", { name: "settings.webdavSync.clear" }),
    );
    expect(settingsApiMock.webdavSyncClearSettings).not.toHaveBeenCalled();

    fireEvent.click(
      screen.getByRole("button", {
        name: "settings.webdavSync.clearConfirm.confirm",
      }),
    );

    await waitFor(() => {
      expect(settingsApiMock.webdavSyncClearSettings).toHaveBeenCalledTimes(1);
    });
    await waitFor(() => {
      expect(toastSuccessMock).toHaveBeenCalledWith(
        "settings.webdavSync.clearSuccess",
      );
    });
    expect(
      screen.queryByDisplayValue("https://dav.example.com/dav/"),
    ).not.toBeInTheDocument();
    expect(screen.queryByDisplayValue("alice")).not.toBeInTheDocument();
    expect(settingsApiMock.webdavSyncSaveSettings).not.toHaveBeenCalled();
  });

  it("does not refill the form from the stale config after clearing unsaved edits", async () => {
    const view = renderSection(baseConfig);
    // The refetch resolves before the parent settings form passes the
    // cleared config down; the prop only changes afterwards.
    vi.spyOn(view.client, "invalidateQueries").mockResolvedValue(undefined);

    fireEvent.change(screen.getByDisplayValue("alice"), {
      target: { value: "bob" },
    });
    fireEvent.click(
      screen.getByRole("button", { name: "settings.webdavSync.clear" }),
    );
    fireEvent.click(
      screen.getByRole("button", {
        name: "settings.webdavSync.clearConfirm.confirm",
      }),
    );

    await waitFor(() => {
      expect(toastSuccessMock).toHaveBeenCalledWith(
        "settings.webdavSync.clearSuccess",
      );
    });
    view.rerender(
      <QueryClientProvider client={view.client}>
        <WebdavSyncSection config={undefined} />
      </QueryClientProvider>,
    );
    expect(
      screen.queryByDisplayValue("https://dav.example.com/dav/"),
    ).not.toBeInTheDocument();
    expect(screen.queryByDisplayValue("alice")).not.toBeInTheDocument();
    expect(screen.queryByDisplayValue("bob")).not.toBeInTheDocument();
  });

  it("hides the S3 clear button when no bucket is saved", () => {
    renderSection(undefined, { enabled: true });

    expect(
      screen.queryByRole("button", { name: "settings.s3Sync.clear" }),
    ).not.toBeInTheDocument();
  });

  it("clears the saved S3 config after confirmation and empties the form", async () => {
    renderSection(undefined, baseS3Config);

    fireEvent.click(
      screen.getByRole("button", { name: "settings.s3Sync.clear" }),
    );
    expect(settingsApiMock.s3SyncClearSettings).not.toHaveBeenCalled();

    fireEvent.click(
      screen.getByRole("button", {
        name: "settings.s3Sync.clearConfirm.confirm",
      }),
    );

    await waitFor(() => {
      expect(settingsApiMock.s3SyncClearSettings).toHaveBeenCalledTimes(1);
    });
    await waitFor(() => {
      expect(toastSuccessMock).toHaveBeenCalledWith(
        "settings.s3Sync.clearSuccess",
      );
    });
    expect(screen.queryByDisplayValue("my-bucket")).not.toBeInTheDocument();
    expect(screen.queryByDisplayValue("AKIDEXAMPLE")).not.toBeInTheDocument();
    expect(settingsApiMock.s3SyncSaveSettings).not.toHaveBeenCalled();
    expect(settingsApiMock.webdavSyncClearSettings).not.toHaveBeenCalled();
  });

  it("does not refill the S3 form from the stale config after clearing unsaved edits", async () => {
    const view = renderSection(undefined, baseS3Config);
    // The refetch resolves before the parent settings form passes the
    // cleared config down; the prop only changes afterwards.
    vi.spyOn(view.client, "invalidateQueries").mockResolvedValue(undefined);

    fireEvent.change(screen.getByDisplayValue("my-bucket"), {
      target: { value: "other-bucket" },
    });
    fireEvent.click(
      screen.getByRole("button", { name: "settings.s3Sync.clear" }),
    );
    fireEvent.click(
      screen.getByRole("button", {
        name: "settings.s3Sync.clearConfirm.confirm",
      }),
    );

    await waitFor(() => {
      expect(toastSuccessMock).toHaveBeenCalledWith(
        "settings.s3Sync.clearSuccess",
      );
    });
    expect(screen.queryByDisplayValue("my-bucket")).not.toBeInTheDocument();
    view.rerender(
      <QueryClientProvider client={view.client}>
        <WebdavSyncSection s3Config={undefined} />
      </QueryClientProvider>,
    );
    expect(screen.queryByDisplayValue("my-bucket")).not.toBeInTheDocument();
    expect(screen.queryByDisplayValue("other-bucket")).not.toBeInTheDocument();
    expect(screen.queryByDisplayValue("AKIDEXAMPLE")).not.toBeInTheDocument();
  });

  it("shows validation error when saving without base url", async () => {
    renderSection({ ...baseConfig, baseUrl: "" });

    fireEvent.click(
      screen.getByRole("button", { name: "settings.webdavSync.save" }),
    );

    expect(toastErrorMock).toHaveBeenCalledWith(
      "settings.webdavSync.missingUrl",
    );
    expect(settingsApiMock.webdavSyncSaveSettings).not.toHaveBeenCalled();
  });

  it("saves settings and auto tests connection", async () => {
    renderSection(baseConfig);

    fireEvent.click(
      screen.getByRole("button", { name: "settings.webdavSync.save" }),
    );

    await waitFor(() => {
      expect(settingsApiMock.webdavSyncSaveSettings).toHaveBeenCalledTimes(1);
    });
    expect(settingsApiMock.webdavSyncSaveSettings).toHaveBeenCalledWith(
      expect.objectContaining({
        baseUrl: "https://dav.example.com/dav/",
        username: "alice",
        password: "",
        autoSync: false,
      }),
      false,
    );
    await waitFor(() => {
      expect(settingsApiMock.webdavTestConnection).toHaveBeenCalledWith(
        expect.objectContaining({
          baseUrl: "https://dav.example.com/dav/",
        }),
        true,
      );
    });
    expect(toastSuccessMock).toHaveBeenCalledWith(
      "settings.webdavSync.saveAndTestSuccess",
    );
  });

  it("preserves password only for the single post-save refresh", async () => {
    const view = renderSection(baseConfig);

    fireEvent.click(
      screen.getByRole("button", { name: "settings.webdavSync.save" }),
    );

    await waitFor(() => {
      expect(settingsApiMock.webdavSyncSaveSettings).toHaveBeenCalledTimes(1);
    });

    view.rerender(
      <QueryClientProvider client={view.client}>
        <WebdavSyncSection config={{ ...baseConfig, password: "" }} />
      </QueryClientProvider>,
    );

    expect(
      (
        screen.getByPlaceholderText(
          "settings.webdavSync.passwordPlaceholder",
        ) as HTMLInputElement
      ).value,
    ).toBe("secret");

    view.rerender(
      <QueryClientProvider client={view.client}>
        <WebdavSyncSection config={{ ...baseConfig, password: "" }} />
      </QueryClientProvider>,
    );

    expect(
      (
        screen.getByPlaceholderText(
          "settings.webdavSync.passwordPlaceholder",
        ) as HTMLInputElement
      ).value,
    ).toBe("");
  });

  it("does not preserve password after a later external config refresh", async () => {
    const view = renderSection(baseConfig);

    fireEvent.click(
      screen.getByRole("button", { name: "settings.webdavSync.save" }),
    );

    await waitFor(() => {
      expect(settingsApiMock.webdavSyncSaveSettings).toHaveBeenCalledTimes(1);
    });

    view.rerender(
      <QueryClientProvider client={view.client}>
        <WebdavSyncSection config={{ ...baseConfig, password: "" }} />
      </QueryClientProvider>,
    );

    expect(
      (
        screen.getByPlaceholderText(
          "settings.webdavSync.passwordPlaceholder",
        ) as HTMLInputElement
      ).value,
    ).toBe("secret");

    view.rerender(
      <QueryClientProvider client={view.client}>
        <WebdavSyncSection
          config={{ ...baseConfig, username: "bob", password: "" }}
        />
      </QueryClientProvider>,
    );

    expect(
      (
        screen.getByPlaceholderText(
          "settings.webdavSync.passwordPlaceholder",
        ) as HTMLInputElement
      ).value,
    ).toBe("");
  });

  it("does not submit a preserved password again when testing without touching it", async () => {
    const view = renderSection(baseConfig);

    fireEvent.click(
      screen.getByRole("button", { name: "settings.webdavSync.save" }),
    );

    await waitFor(() => {
      expect(settingsApiMock.webdavSyncSaveSettings).toHaveBeenCalledTimes(1);
    });

    view.rerender(
      <QueryClientProvider client={view.client}>
        <WebdavSyncSection config={{ ...baseConfig, password: "" }} />
      </QueryClientProvider>,
    );

    fireEvent.click(
      screen.getByRole("button", { name: "settings.webdavSync.test" }),
    );

    await waitFor(() => {
      expect(settingsApiMock.webdavTestConnection).toHaveBeenLastCalledWith(
        expect.objectContaining({
          password: "",
        }),
        true,
      );
    });
  });

  it("saves auto sync as true after toggle", async () => {
    renderSection(baseConfig);

    fireEvent.click(
      screen.getByRole("switch", { name: "settings.webdavSync.autoSync" }),
    );
    fireEvent.click(
      screen.getByRole("button", { name: "confirm.autoSync.confirm" }),
    );
    await waitFor(() => {
      expect(
        screen.getByRole("switch", { name: "settings.webdavSync.autoSync" }),
      ).toHaveAttribute("aria-checked", "true");
    });
    fireEvent.click(
      screen.getByRole("button", { name: "settings.webdavSync.save" }),
    );

    await waitFor(() => {
      expect(settingsApiMock.webdavSyncSaveSettings).toHaveBeenCalledWith(
        expect.objectContaining({
          autoSync: true,
        }),
        false,
      );
    });
  });

  it("blocks upload when there are unsaved changes", async () => {
    renderSection(baseConfig);

    fireEvent.change(
      screen.getByPlaceholderText("settings.webdavSync.usernamePlaceholder"),
      { target: { value: "bob" } },
    );
    fireEvent.click(
      screen.getByRole("button", { name: "settings.webdavSync.upload" }),
    );

    expect(toastErrorMock).toHaveBeenCalledWith(
      "settings.webdavSync.unsavedChanges",
    );
    expect(settingsApiMock.webdavSyncFetchRemoteInfo).not.toHaveBeenCalled();
  });

  it("disables sync buttons until config is saved", () => {
    renderSection(undefined);

    const uploadButton = screen.getByRole("button", {
      name: "settings.webdavSync.upload",
    });
    const downloadButton = screen.getByRole("button", {
      name: "settings.webdavSync.download",
    });

    expect(uploadButton).toBeDisabled();
    expect(downloadButton).toBeDisabled();
    expect(settingsApiMock.webdavSyncFetchRemoteInfo).not.toHaveBeenCalled();
  });

  it("fetches remote info and uploads after confirmation", async () => {
    renderSection(baseConfig);

    fireEvent.click(
      screen.getByRole("button", { name: "settings.webdavSync.upload" }),
    );

    await waitFor(() => {
      expect(settingsApiMock.webdavSyncFetchRemoteInfo).toHaveBeenCalledTimes(
        1,
      );
    });

    fireEvent.click(
      screen.getByRole("button", {
        name: "settings.webdavSync.confirmUpload.confirm",
      }),
    );

    await waitFor(() => {
      expect(settingsApiMock.webdavSyncUpload).toHaveBeenCalledTimes(1);
    });
    expect(toastSuccessMock).toHaveBeenCalledWith(
      "settings.webdavSync.uploadSuccess",
    );
  });

  it("blocks upload confirmation if form changes after dialog opens", async () => {
    renderSection(baseConfig);

    fireEvent.click(
      screen.getByRole("button", { name: "settings.webdavSync.upload" }),
    );
    await waitFor(() => {
      expect(settingsApiMock.webdavSyncFetchRemoteInfo).toHaveBeenCalledTimes(
        1,
      );
    });

    fireEvent.change(screen.getByPlaceholderText("cc-switch-sync"), {
      target: { value: "new-root" },
    });
    fireEvent.click(
      screen.getByRole("button", {
        name: "settings.webdavSync.confirmUpload.confirm",
      }),
    );

    await waitFor(() => {
      expect(toastErrorMock).toHaveBeenCalledWith(
        "settings.webdavSync.unsavedChanges",
      );
    });
    expect(settingsApiMock.webdavSyncUpload).not.toHaveBeenCalled();
  });

  it("fetches remote info and downloads after confirmation", async () => {
    renderSection(baseConfig);

    fireEvent.click(
      screen.getByRole("button", { name: "settings.webdavSync.download" }),
    );

    await waitFor(() => {
      expect(settingsApiMock.webdavSyncFetchRemoteInfo).toHaveBeenCalledTimes(
        1,
      );
    });

    fireEvent.click(
      screen.getByRole("button", {
        name: "settings.webdavSync.confirmDownload.confirm",
      }),
    );

    await waitFor(() => {
      expect(settingsApiMock.webdavSyncDownload).toHaveBeenCalledTimes(1);
    });
    expect(toastSuccessMock).toHaveBeenCalledWith(
      "settings.webdavSync.downloadSuccess",
    );
  });

  it("blocks download confirmation if form changes after dialog opens", async () => {
    renderSection(baseConfig);

    fireEvent.click(
      screen.getByRole("button", { name: "settings.webdavSync.download" }),
    );
    await waitFor(() => {
      expect(settingsApiMock.webdavSyncFetchRemoteInfo).toHaveBeenCalledTimes(
        1,
      );
    });

    fireEvent.change(screen.getByPlaceholderText("default"), {
      target: { value: "new-profile" },
    });
    fireEvent.click(
      screen.getByRole("button", {
        name: "settings.webdavSync.confirmDownload.confirm",
      }),
    );

    await waitFor(() => {
      expect(toastErrorMock).toHaveBeenCalledWith(
        "settings.webdavSync.unsavedChanges",
      );
    });
    expect(settingsApiMock.webdavSyncDownload).not.toHaveBeenCalled();
  });

  it("shows info when no remote snapshot is found for download", async () => {
    settingsApiMock.webdavSyncFetchRemoteInfo.mockResolvedValueOnce({
      empty: true,
    });
    renderSection(baseConfig);

    fireEvent.click(
      screen.getByRole("button", { name: "settings.webdavSync.download" }),
    );

    await waitFor(() => {
      expect(toastInfoMock).toHaveBeenCalledWith(
        "settings.webdavSync.noRemoteData",
      );
    });
    expect(settingsApiMock.webdavSyncDownload).not.toHaveBeenCalled();
  });

  it("blocks download when remote snapshot is incompatible", async () => {
    settingsApiMock.webdavSyncFetchRemoteInfo.mockResolvedValueOnce({
      deviceName: "Legacy Machine",
      createdAt: "2025-01-01T00:00:00Z",
      snapshotId: "legacy-snapshot",
      version: 1,
      compatible: false,
      artifacts: ["db.sql"],
    });
    renderSection(baseConfig);

    fireEvent.click(
      screen.getByRole("button", { name: "settings.webdavSync.download" }),
    );

    await waitFor(() => {
      expect(toastErrorMock).toHaveBeenCalledWith(
        "settings.webdavSync.incompatibleVersion",
      );
    });
    expect(settingsApiMock.webdavSyncDownload).not.toHaveBeenCalled();
    expect(
      screen.queryByRole("button", {
        name: "settings.webdavSync.confirmDownload.confirm",
      }),
    ).not.toBeInTheDocument();
  });

  it("shows error when download fails after confirmation", async () => {
    settingsApiMock.webdavSyncDownload.mockRejectedValueOnce(new Error("boom"));
    renderSection(baseConfig);

    fireEvent.click(
      screen.getByRole("button", { name: "settings.webdavSync.download" }),
    );
    await waitFor(() => {
      expect(settingsApiMock.webdavSyncFetchRemoteInfo).toHaveBeenCalledTimes(
        1,
      );
    });

    fireEvent.click(
      screen.getByRole("button", {
        name: "settings.webdavSync.confirmDownload.confirm",
      }),
    );

    await waitFor(() => {
      expect(toastErrorMock).toHaveBeenCalledWith(
        "settings.webdavSync.downloadFailed",
      );
    });
  });

  describe("S3 provider preset", () => {
    const baseS3Config: S3SyncSettings = {
      enabled: true,
      autoSync: false,
      region: "auto",
      bucket: "cc-switch",
      accessKeyId: "key",
      secretAccessKey: "secret",
      remoteRoot: "cc-switch-sync",
      profile: "default",
      status: {},
    };

    // Sync-type selector comes first, S3 preset selector second.
    const s3PresetSelect = () =>
      screen.getAllByTestId("webdav-preset-select")[1] as HTMLSelectElement;

    it("shows the saved R2 preset instead of falling back to AWS S3", () => {
      renderSection(undefined, {
        ...baseS3Config,
        endpoint: "https://0123456789abcdef.r2.cloudflarestorage.com",
      });

      expect(s3PresetSelect().value).toBe("s3-r2");
    });

    it.each([
      ["https://oss-cn-hangzhou.aliyuncs.com", "s3-oss"],
      ["https://cos.ap-guangzhou.myqcloud.com", "s3-cos"],
      ["https://obs.cn-north-4.myhuaweicloud.com", "s3-obs"],
      ["https://minio.internal:9000", "s3-custom"],
    ])("restores the preset for %s", (endpoint, expected) => {
      renderSection(undefined, { ...baseS3Config, endpoint });

      expect(s3PresetSelect().value).toBe(expected);
    });

    it("uses AWS S3 when the endpoint is empty", () => {
      renderSection(undefined, { ...baseS3Config, endpoint: "" });

      expect(s3PresetSelect().value).toBe("aws-s3");
    });

    it("keeps an explicit preset that the endpoint cannot be inferred from", () => {
      renderSection(undefined, {
        ...baseS3Config,
        endpoint: "https://minio.internal:9000",
        preset: "s3-minio",
      });

      expect(s3PresetSelect().value).toBe("s3-minio");
    });

    it("falls back to the endpoint when the saved preset is unknown", () => {
      renderSection(undefined, {
        ...baseS3Config,
        endpoint: "https://oss-cn-hangzhou.aliyuncs.com",
        preset: "s3-from-a-newer-version",
      });

      expect(s3PresetSelect().value).toBe("s3-oss");
    });

    it("saves the selected preset so it survives reopening", async () => {
      renderSection(undefined, baseS3Config);

      fireEvent.change(s3PresetSelect(), { target: { value: "s3-minio" } });
      fireEvent.click(
        screen.getByRole("button", { name: "settings.s3Sync.save" }),
      );

      await waitFor(() => {
        expect(settingsApiMock.s3SyncSaveSettings).toHaveBeenCalledWith(
          expect.objectContaining({ preset: "s3-minio" }),
          false,
        );
      });
    });

    it("repopulates the preset when the saved config arrives later", () => {
      const view = renderSection(undefined, undefined);

      view.rerender(
        <QueryClientProvider client={view.client}>
          <WebdavSyncSection
            s3Config={{
              ...baseS3Config,
              endpoint: "https://oss-cn-hangzhou.aliyuncs.com",
              preset: "s3-oss",
            }}
          />
        </QueryClientProvider>,
      );

      expect(s3PresetSelect().value).toBe("s3-oss");
    });
  });

  describe("Cloud Data Encryption Key", () => {
    it("saves and clears the WebDAV encryption key", async () => {
      renderSection(baseConfig);

      const input = screen.getByPlaceholderText(
        "settings.webdavSync.encryptionKeyPlaceholder",
      ) as HTMLInputElement;
      expect(input.value).toBe("");

      fireEvent.change(input, { target: { value: "my-cloud-passphrase" } });
      fireEvent.click(
        screen.getByRole("button", { name: "settings.webdavSync.save" }),
      );

      await waitFor(() => {
        expect(settingsApiMock.webdavSyncSaveSettings).toHaveBeenCalledWith(
          expect.objectContaining({ encryptionKey: "my-cloud-passphrase" }),
          false,
        );
      });
    });

    it("saves the S3 encryption key", async () => {
      renderSection(undefined, baseS3Config);

      const input = screen.getByPlaceholderText(
        "settings.webdavSync.encryptionKeyPlaceholder",
      ) as HTMLInputElement;
      expect(input.value).toBe("");

      fireEvent.change(input, { target: { value: "s3-passphrase" } });
      fireEvent.click(
        screen.getByRole("button", { name: "settings.s3Sync.save" }),
      );

      await waitFor(() => {
        expect(settingsApiMock.s3SyncSaveSettings).toHaveBeenCalledWith(
          expect.objectContaining({ encryptionKey: "s3-passphrase" }),
          false,
        );
      });
    });

    it("refuses WebDAV upload when local encryption key mismatches remote", async () => {
      settingsApiMock.webdavSyncFetchRemoteInfo.mockResolvedValueOnce({
        deviceName: "Device A",
        createdAt: "2026-11-30T00:00:00Z",
        snapshotId: "snap-enc",
        version: 2,
        protocolVersion: 2,
        dbCompatVersion: 6,
        compatible: true,
        artifacts: ["db.sql", "skills.zip"],
        layout: "current",
        remotePath: "/cc-switch-sync/v2/db-v6/default",
        encrypted: true,
        encryptionStatus: "key_mismatch",
      });
      renderSection({ ...baseConfig, encryptionKey: "wrong-key" });

      fireEvent.click(
        screen.getByRole("button", { name: "settings.webdavSync.upload" }),
      );

      await waitFor(() => {
        expect(toastErrorMock).toHaveBeenCalledWith(
          "settings.webdavSync.encryptionKeyMismatch",
        );
      });
      expect(
        screen.queryByRole("button", {
          name: "settings.webdavSync.confirmUpload.confirm",
        }),
      ).not.toBeInTheDocument();
      expect(settingsApiMock.webdavSyncUpload).not.toHaveBeenCalled();
    });

    it("requires explicit confirmation before overwriting encrypted WebDAV remote with plaintext", async () => {
      settingsApiMock.webdavSyncFetchRemoteInfo.mockResolvedValueOnce({
        deviceName: "Device A",
        createdAt: "2026-11-30T00:00:00Z",
        snapshotId: "snap-enc",
        version: 2,
        protocolVersion: 2,
        dbCompatVersion: 6,
        compatible: true,
        artifacts: ["db.sql", "skills.zip"],
        layout: "current",
        remotePath: "/cc-switch-sync/v2/db-v6/default",
        encrypted: true,
        encryptionStatus: "missing_key",
      });
      settingsApiMock.webdavSyncUpload.mockResolvedValueOnce({
        status: "uploaded",
      });
      renderSection(baseConfig);

      fireEvent.click(
        screen.getByRole("button", { name: "settings.webdavSync.upload" }),
      );

      const confirmBtn = await screen.findByRole("button", {
        name: "settings.webdavSync.confirmUpload.confirm",
      });
      expect(confirmBtn).toBeDisabled();

      const checkbox = screen.getByRole("checkbox");
      fireEvent.click(checkbox);
      expect(confirmBtn).not.toBeDisabled();

      fireEvent.click(confirmBtn);
      await waitFor(() => {
        expect(settingsApiMock.webdavSyncUpload).toHaveBeenCalledWith(true);
      });
    });

    it("refuses S3 upload when local encryption key mismatches remote", async () => {
      settingsApiMock.s3SyncFetchRemoteInfo.mockResolvedValueOnce({
        deviceName: "Device A",
        createdAt: "2026-11-30T00:00:00Z",
        snapshotId: "snap-enc",
        version: 2,
        protocolVersion: 2,
        dbCompatVersion: 6,
        compatible: true,
        artifacts: ["db.sql", "skills.zip"],
        layout: "current",
        remotePath: "my-bucket/cc-switch-sync/v2/db-v6/default",
        encrypted: true,
        encryptionStatus: "key_mismatch",
      });
      renderSection(undefined, {
        ...baseS3Config,
        encryptionKey: "wrong-key",
      });

      fireEvent.click(
        screen.getByRole("button", { name: "settings.s3Sync.upload" }),
      );

      await waitFor(() => {
        expect(toastErrorMock).toHaveBeenCalledWith(
          "settings.webdavSync.encryptionKeyMismatch",
        );
      });
      expect(settingsApiMock.s3SyncUpload).not.toHaveBeenCalled();
    });

    it("blocks WebDAV download early when remote is encrypted and key is missing", async () => {
      settingsApiMock.webdavSyncFetchRemoteInfo.mockResolvedValueOnce({
        deviceName: "Device A",
        createdAt: "2026-11-30T00:00:00Z",
        snapshotId: "snap-enc",
        version: 2,
        protocolVersion: 2,
        dbCompatVersion: 6,
        compatible: true,
        artifacts: ["db.sql", "skills.zip"],
        layout: "current",
        remotePath: "/cc-switch-sync/v2/db-v6/default",
        encrypted: true,
        encryptionStatus: "missing_key",
      });
      renderSection(baseConfig);

      fireEvent.click(
        screen.getByRole("button", { name: "settings.webdavSync.download" }),
      );

      await waitFor(() => {
        expect(toastErrorMock).toHaveBeenCalledWith(
          "settings.webdavSync.encryptionMissingKey",
        );
      });
      expect(settingsApiMock.webdavSyncDownload).not.toHaveBeenCalled();
    });
  });
});
