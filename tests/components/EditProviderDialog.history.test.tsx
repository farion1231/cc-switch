import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { http, HttpResponse } from "msw";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { EditProviderDialog } from "@/components/providers/EditProviderDialog";
import { ProviderConfigHistoryPanel } from "@/components/providers/ProviderConfigHistoryPanel";
import { ProviderEmptyState } from "@/components/providers/ProviderEmptyState";
import { BackupStorageSection } from "@/components/settings/BackupStorageSection";
import type { Provider } from "@/types";
import { server } from "../msw/server";

const apiMocks = vi.hoisted(() => ({
  getAll: vi.fn(),
  getCurrent: vi.fn(),
  getEditorView: vi.fn(),
  getLiveProviderSettings: vi.fn(),
  getOpenClawLiveProvider: vi.fn(),
}));

const toastMocks = vi.hoisted(() => ({
  success: vi.fn(),
  error: vi.fn(),
}));

vi.mock("@/lib/api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/api")>();
  return {
    ...actual,
    providersApi: {
      getAll: apiMocks.getAll,
      getCurrent: apiMocks.getCurrent,
      getEditorView: apiMocks.getEditorView,
    },
    vscodeApi: {
      getLiveProviderSettings: apiMocks.getLiveProviderSettings,
    },
    openclawApi: {
      getLiveProvider: apiMocks.getOpenClawLiveProvider,
    },
  };
});

vi.mock("@/lib/toast", () => ({
  toast: {
    success: (...args: unknown[]) => toastMocks.success(...args),
    error: (...args: unknown[]) => toastMocks.error(...args),
  },
}));

vi.mock("@/components/common/FullScreenPanel", () => ({
  FullScreenPanel: ({
    isOpen,
    actions,
    sidePanel,
    children,
    footer,
  }: {
    isOpen: boolean;
    actions?: React.ReactNode;
    sidePanel?: React.ReactNode;
    children: React.ReactNode;
    footer?: React.ReactNode;
  }) =>
    isOpen ? (
      <div>
        <div data-testid="panel-actions">{actions}</div>
        <div data-testid="panel-split">
          <div data-testid="panel-editor-pane">{children}</div>
          {sidePanel}
        </div>
        <div>{footer}</div>
      </div>
    ) : null,
}));

vi.mock("@/components/providers/forms/ProviderForm", () => ({
  ProviderForm: ({
    initialData,
    onSubmit,
  }: {
    initialData: {
      name?: string;
      settingsConfig?: Record<string, unknown>;
      presetCategory?: string;
    };
    onSubmit?: (values: {
      name: string;
      settingsConfig: string;
    }) => Promise<void> | void;
  }) => (
    <div data-testid="provider-form-preview">
      <span data-testid="form-provider-name">{initialData.name}</span>
      <span data-testid="form-provider-config">
        {JSON.stringify(initialData.settingsConfig ?? {})}
      </span>
      <button
        type="button"
        data-testid="mock-form-submit"
        onClick={() =>
          void onSubmit?.({
            name: initialData.name ?? "Updated",
            settingsConfig: JSON.stringify(initialData.settingsConfig ?? {}),
          })
        }
      >
        Mock Submit
      </button>
    </div>
  ),
}));

const TAURI_ENDPOINT = "http://tauri.local";

function makeProvider(
  name = "Codex Main",
  configText = 'model = "gpt-5.4"',
): Provider {
  return {
    id: "codex-1",
    name,
    settingsConfig: {
      auth: { OPENAI_API_KEY: "sk-test" },
      config: configText,
    },
    createdAt: 1700000000000,
  };
}

describe("EditProviderDialog right-side config history and rollback", () => {
  beforeEach(() => {
    toastMocks.success.mockReset();
    toastMocks.error.mockReset();
    apiMocks.getAll.mockReset();
    apiMocks.getCurrent.mockReset();
    apiMocks.getEditorView.mockReset();
    apiMocks.getLiveProviderSettings.mockReset();
    apiMocks.getOpenClawLiveProvider.mockReset();

    apiMocks.getCurrent.mockResolvedValue("codex-1");
    apiMocks.getLiveProviderSettings.mockResolvedValue({});
  });

  it("opens configuration history when the provider list is empty", async () => {
    server.use(
      http.post(`${TAURI_ENDPOINT}/list_app_config_backups`, () =>
        HttpResponse.json([]),
      ),
    );
    render(<ProviderEmptyState appId="codex" />);
    fireEvent.click(
      screen.getByRole("button", { name: "provider.configHistory.button" }),
    );
    expect(
      await screen.findByText("provider.configHistory.empty"),
    ).toBeVisible();
  });

  it("previews cached history and closes the provider editor after a direct rollback", async () => {
    const onOpenChange = vi.fn();
    const initialProvider = makeProvider("Codex Main", 'model = "gpt-5.4"');
    const rolledBackProvider = makeProvider("Codex Main", 'model = "gpt-5"');
    let restored = false;
    let previewCalls = 0;
    const restoreCalls: Array<{ app: string; backupId: string }> = [];

    apiMocks.getAll.mockImplementation(async () => ({
      "codex-1": restored ? rolledBackProvider : initialProvider,
    }));
    apiMocks.getEditorView.mockImplementation(async () => ({
      settings: (restored ? rolledBackProvider : initialProvider)
        .settingsConfig,
      isCurrent: true,
    }));

    const snapshotEntry = {
      id: "20261117_060000_0_import",
      app: "codex",
      reason: "import",
      createdAt: "2026-11-17T06:00:00Z",
      pinned: true,
      label: "import_default_config",
      totalSizeBytes: 512,
      files: [
        {
          key: "config.toml",
          originalPath: "/home/mock/.codex/config.toml",
          existed: true,
          sizeBytes: 512,
        },
      ],
    };

    server.use(
      http.post(`${TAURI_ENDPOINT}/list_app_config_backups`, () =>
        HttpResponse.json([snapshotEntry]),
      ),
      http.post(`${TAURI_ENDPOINT}/preview_app_config_backup`, () => {
        previewCalls += 1;
        return HttpResponse.json({
          entry: snapshotEntry,
          files: [
            {
              key: "config.toml",
              originalPath: "/home/mock/.codex/config.toml",
              existed: true,
              sizeBytes: 512,
              content: 'model = "gpt-5"\n',
              truncated: false,
              binary: false,
            },
            {
              key: "cc-switch-model-catalog.json",
              originalPath: "/home/mock/.codex/cc-switch-model-catalog.json",
              existed: true,
              sizeBytes: 32768,
              content: '{"models":[]}',
              truncated: false,
              binary: false,
            },
          ],
        });
      }),
      http.post(
        `${TAURI_ENDPOINT}/restore_app_config_backup`,
        async ({ request }) => {
          const body = (await request.json()) as {
            app: string;
            backupId: string;
          };
          restoreCalls.push(body);
          restored = true;
          return HttpResponse.json({
            restoredBackupId: body.backupId,
            safetyBackupId: null,
            restoredFiles: ["/home/mock/.codex/config.toml"],
          });
        },
      ),
    );

    render(
      <EditProviderDialog
        open
        onOpenChange={onOpenChange}
        onSubmit={vi.fn()}
        provider={initialProvider}
        appId="codex"
      />,
    );

    await waitFor(() => {
      expect(screen.getByTestId("form-provider-config").textContent).toContain(
        "gpt-5.4",
      );
    });

    // Header button has no count badge, and no redundant banner exists above the form
    const historyBtn = screen.getByRole("button", {
      name: "provider.configHistory.button",
    });
    expect(historyBtn.textContent).toBe("provider.configHistory.button");
    expect(
      screen.queryByRole("button", {
        name: "provider.configHistory.openAction",
      }),
    ).not.toBeInTheDocument();

    // Open right-side history panel from header button
    fireEvent.click(historyBtn);

    await waitFor(() => {
      expect(
        screen.getByRole("complementary", {
          name: "provider.configHistory.panelTitle",
        }),
      ).toBeInTheDocument();
      expect(screen.getByText(/config\.toml/)).toBeInTheDocument();
    });
    expect(screen.getByTestId("panel-editor-pane")).toBeVisible();

    // Preview inline: primary config.toml expanded immediately, large catalog collapsed by default
    fireEvent.click(
      screen.getByRole("button", { name: "provider.configHistory.preview" }),
    );
    await waitFor(() => {
      expect(screen.getByText(/model = "gpt-5"/)).toBeInTheDocument();
    });
    expect(screen.queryByText('{"models":[]}')).not.toBeInTheDocument();

    // Going back and previewing again hits client cache instead of extra IPC call
    fireEvent.click(
      screen.getByRole("button", { name: "provider.configHistory.backToList" }),
    );
    fireEvent.click(
      screen.getByRole("button", { name: "provider.configHistory.preview" }),
    );
    await waitFor(() => {
      expect(screen.getByText(/model = "gpt-5"/)).toBeInTheDocument();
    });
    expect(previewCalls).toBe(1);

    // Inline rollback confirmation inside right preview view
    fireEvent.click(
      screen.getByRole("button", { name: "provider.configHistory.restore" }),
    );
    await waitFor(() => {
      expect(
        screen.getByText("provider.configHistory.confirmRestoreDirect"),
      ).toBeInTheDocument();
    });

    fireEvent.click(
      screen.getByRole("button", {
        name: "provider.configHistory.confirmRestoreAction",
      }),
    );

    await waitFor(() => {
      expect(restoreCalls).toEqual([
        { app: "codex", backupId: "20261117_060000_0_import" },
      ]);
      expect(onOpenChange).toHaveBeenCalledWith(false);
    });
    expect(toastMocks.success).toHaveBeenCalled();
  });

  it("ignores stale slow preview responses when switching to a cached preview", async () => {
    const entrySlow = {
      id: "20261117_060001_0_edit",
      app: "codex",
      reason: "edit",
      createdAt: "2026-11-17T06:00:01Z",
      pinned: false,
      label: "slow",
      totalSizeBytes: 256,
      files: [
        {
          key: "config.toml",
          originalPath: "/home/mock/.codex/config.toml",
          existed: true,
          sizeBytes: 256,
        },
      ],
    };
    const entryFast = {
      id: "20261117_060000_0_import",
      app: "codex",
      reason: "import",
      createdAt: "2026-11-17T06:00:00Z",
      pinned: true,
      label: "fast",
      totalSizeBytes: 128,
      files: [
        {
          key: "config.toml",
          originalPath: "/home/mock/.codex/config.toml",
          existed: true,
          sizeBytes: 128,
        },
      ],
    };

    let resolveSlow!: () => void;
    const slowGate = new Promise<void>((resolve) => {
      resolveSlow = resolve;
    });

    server.use(
      http.post(`${TAURI_ENDPOINT}/list_app_config_backups`, () =>
        HttpResponse.json([entrySlow, entryFast]),
      ),
      http.post(
        `${TAURI_ENDPOINT}/preview_app_config_backup`,
        async ({ request }) => {
          const body = (await request.json()) as { backupId: string };
          if (body.backupId === entrySlow.id) {
            await slowGate;
            return HttpResponse.json({
              entry: entrySlow,
              files: [
                {
                  key: "config.toml",
                  originalPath: "/home/mock/.codex/config.toml",
                  existed: true,
                  sizeBytes: 256,
                  content: 'model = "stale-slow"',
                  truncated: false,
                  binary: false,
                },
              ],
            });
          }
          return HttpResponse.json({
            entry: entryFast,
            files: [
              {
                key: "config.toml",
                originalPath: "/home/mock/.codex/config.toml",
                existed: true,
                sizeBytes: 128,
                content: 'model = "fresh-fast"',
                truncated: false,
                binary: false,
              },
            ],
          });
        },
      ),
    );

    render(<ProviderConfigHistoryPanel appId="codex" onClose={vi.fn()} />);

    const previewButtons = await screen.findAllByRole("button", {
      name: "provider.configHistory.preview",
    });
    expect(previewButtons).toHaveLength(2);

    // Populate cache with the fast entry first, then return to list.
    fireEvent.click(previewButtons[1]);
    await waitFor(() => {
      expect(screen.getByText(/fresh-fast/)).toBeInTheDocument();
    });
    fireEvent.click(
      screen.getByRole("button", { name: "provider.configHistory.backToList" }),
    );

    const listPreviewButtons = await screen.findAllByRole("button", {
      name: "provider.configHistory.preview",
    });
    // Start slow preview, then immediately click the cached fast entry.
    fireEvent.click(listPreviewButtons[0]);
    fireEvent.click(listPreviewButtons[1]);

    await waitFor(() => {
      expect(screen.getByText(/fresh-fast/)).toBeInTheDocument();
    });

    // Resolving the stale slow request later must not overwrite the active preview.
    resolveSlow();
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(screen.getByText(/fresh-fast/)).toBeInTheDocument();
    expect(screen.queryByText(/stale-slow/)).not.toBeInTheDocument();
  });

  it("submits the reloaded activeProvider after rollback on non-routeMode apps", async () => {
    const initialProvider: Provider = {
      id: "oc-1",
      name: "OpenCode Before",
      category: "custom",
      sortIndex: 1,
      settingsConfig: { npm: "@ai-sdk/openai", models: { "gpt-4o": {} } },
      createdAt: 1700000000000,
    };
    const rolledBackProvider: Provider = {
      id: "oc-1",
      name: "OpenCode Restored",
      category: "third_party",
      sortIndex: 7,
      settingsConfig: { npm: "@ai-sdk/anthropic", models: { claude: {} } },
      createdAt: 1700000000000,
    };

    const onSubmit = vi.fn();
    let restored = false;
    apiMocks.getAll.mockImplementation(async () => ({
      "oc-1": restored ? rolledBackProvider : initialProvider,
    }));

    const snapshotEntry = {
      id: "20261117_060000_0_import",
      app: "opencode",
      reason: "import",
      createdAt: "2026-11-17T06:00:00Z",
      pinned: true,
      label: "import_opencode_live",
      totalSizeBytes: 128,
      files: [
        {
          key: "opencode.json",
          originalPath: "/home/mock/.config/opencode/opencode.json",
          existed: true,
          sizeBytes: 128,
        },
      ],
    };

    server.use(
      http.post(`${TAURI_ENDPOINT}/list_app_config_backups`, () =>
        HttpResponse.json([snapshotEntry]),
      ),
      http.post(`${TAURI_ENDPOINT}/restore_app_config_backup`, () => {
        restored = true;
        return HttpResponse.json({
          app: "opencode",
          restoredBackupId: snapshotEntry.id,
          safetyBackupId: null,
          restoredFiles: ["opencode.json"],
        });
      }),
    );

    render(
      <EditProviderDialog
        open
        onOpenChange={vi.fn()}
        onSubmit={onSubmit}
        provider={initialProvider}
        appId="opencode"
      />,
    );

    fireEvent.click(
      screen.getByRole("button", { name: "provider.configHistory.button" }),
    );
    fireEvent.click(
      await screen.findByRole("button", {
        name: "provider.configHistory.restore",
      }),
    );
    fireEvent.click(
      await screen.findByRole("button", {
        name: "provider.configHistory.confirmRestoreAction",
      }),
    );

    await waitFor(() => {
      expect(screen.getByTestId("form-provider-name").textContent).toBe(
        "OpenCode Restored",
      );
    });

    fireEvent.click(screen.getByTestId("mock-form-submit"));
    await waitFor(() => {
      expect(onSubmit).toHaveBeenCalledWith(
        expect.objectContaining({
          originalId: "oc-1",
          provider: expect.objectContaining({
            name: "OpenCode Restored",
            category: "third_party",
            sortIndex: 7,
          }),
        }),
      );
    });
  });

  it("shows managedAbove only for database backups and managedInProviderEditor for appConfigs", async () => {
    server.use(
      http.post(`${TAURI_ENDPOINT}/list_backup_locations`, () =>
        HttpResponse.json([
          {
            id: "database",
            path: "/home/mock/.cc-switch/backups",
            sizeBytes: 1024,
            itemCount: 2,
            lastModified: null,
            deletable: false,
          },
          {
            id: "appConfigs",
            path: "/home/mock/.cc-switch/backups/app-configs",
            sizeBytes: 2048,
            itemCount: 4,
            lastModified: null,
            deletable: false,
          },
        ]),
      ),
    );

    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    render(
      <QueryClientProvider client={queryClient}>
        <BackupStorageSection />
      </QueryClientProvider>,
    );

    fireEvent.click(
      screen.getByRole("button", { name: /settings\.backupStorage\.title/ }),
    );

    expect(
      await screen.findByText(/settings\.backupStorage\.managedAbove/),
    ).toBeInTheDocument();
    expect(
      screen.getByText(/settings\.backupStorage\.managedInProviderEditor/),
    ).toBeInTheDocument();
    expect(
      screen.getAllByText(/settings\.backupStorage\.managedAbove/),
    ).toHaveLength(1);
  });
});
