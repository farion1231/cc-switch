import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { UniversalProviderPanel } from "@/components/universal/UniversalProviderPanel";
import type { UniversalProvider } from "@/types";

const api = vi.hoisted(() => ({
  getAll: vi.fn(),
  upsert: vi.fn(),
  sync: vi.fn(),
  delete: vi.fn(),
}));
const toast = vi.hoisted(() => ({
  success: vi.fn(),
  error: vi.fn(),
  warning: vi.fn(),
  info: vi.fn(),
}));

vi.mock("@/lib/api", () => ({ universalProvidersApi: api }));
vi.mock("@/lib/toast", () => ({ toast }));
// t must be a stable reference: loadProviders depends on [t] and reloads when it changes.
const i18n = vi.hoisted(() => ({ t: (key: string) => key }));
vi.mock("react-i18next", () => ({ useTranslation: () => i18n }));
// Like the real modal, submit and then close at once without waiting for the save.
vi.mock("@/components/universal/UniversalProviderFormModal", () => ({
  UniversalProviderFormModal: ({
    isOpen,
    editingProvider,
    onSaveAndSync,
    onClose,
  }: {
    isOpen: boolean;
    editingProvider?: UniversalProvider | null;
    onSaveAndSync: (provider: UniversalProvider) => void;
    onClose: () => void;
  }) =>
    isOpen && editingProvider ? (
      <button
        onClick={() => {
          onSaveAndSync({ ...editingProvider, name: "Relay renamed" });
          onClose();
        }}
      >
        save and sync {editingProvider.name}
      </button>
    ) : null,
}));

const provider = {
  id: "u1",
  name: "Relay",
  providerType: "newapi",
  apps: { claude: true, codex: true, gemini: true },
  baseUrl: "https://relay.example.com",
  apiKey: "sk-test",
  models: {},
} as unknown as UniversalProvider;

describe("UniversalProviderPanel duplicate", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    api.getAll.mockResolvedValue({ u1: provider });
  });

  it("keeps a saved copy visible and warns when only the sync fails", async () => {
    const user = userEvent.setup();
    api.upsert.mockResolvedValue(undefined);
    api.sync.mockRejectedValue(new Error("config.toml is not writable"));
    render(<UniversalProviderPanel />);

    const duplicate = await screen.findByRole("button", {
      name: "universalProvider.duplicate",
    });
    const loadsBefore = api.getAll.mock.calls.length;
    await user.click(duplicate);

    await waitFor(() =>
      expect(toast.warning).toHaveBeenCalledWith(
        "universalProvider.duplicatedButSyncFailed",
      ),
    );
    expect(toast.error).not.toHaveBeenCalled();
    // The list reloads so the copy that was saved shows up and is not created again.
    await waitFor(() =>
      expect(api.getAll.mock.calls.length).toBeGreaterThan(loadsBefore),
    );
  });

  it("reports a failed save as an error", async () => {
    const user = userEvent.setup();
    api.upsert.mockRejectedValue(new Error("db locked"));
    render(<UniversalProviderPanel />);

    await user.click(
      await screen.findByRole("button", {
        name: "universalProvider.duplicate",
      }),
    );

    await waitFor(() =>
      expect(toast.error).toHaveBeenCalledWith(
        "universalProvider.duplicateError",
      ),
    );
    expect(api.sync).not.toHaveBeenCalled();
  });
});

describe("UniversalProviderPanel save and sync", () => {
  let stored: UniversalProvider;

  beforeEach(() => {
    vi.clearAllMocks();
    stored = provider;
    api.getAll.mockImplementation(async () => ({ u1: stored }));
    api.upsert.mockImplementation(async (next: UniversalProvider) => {
      stored = next;
      return true;
    });
  });

  const editAndSave = async (user: ReturnType<typeof userEvent.setup>) => {
    render(<UniversalProviderPanel />);
    await user.click(
      await screen.findByRole("button", { name: "common.edit" }),
    );
    await user.click(
      screen.getByRole("button", { name: "save and sync Relay" }),
    );
  };

  it("warns and shows the saved values when only the sync fails", async () => {
    const user = userEvent.setup();
    api.sync.mockRejectedValue(new Error("settings.json is not valid JSON"));
    await editAndSave(user);

    await waitFor(() =>
      expect(toast.warning).toHaveBeenCalledWith(
        "universalProvider.savedButSyncFailed",
      ),
    );
    expect(toast.error).not.toHaveBeenCalled();
    // Editing again must start from what was saved, or the next save reverts it.
    await screen.findByText("Relay renamed");
    await user.click(screen.getByRole("button", { name: "common.edit" }));
    expect(
      screen.getByRole("button", { name: "save and sync Relay renamed" }),
    ).toBeInTheDocument();
  });

  it("reports a failed save as an error and does not sync", async () => {
    const user = userEvent.setup();
    api.upsert.mockRejectedValue(new Error("db locked"));
    await editAndSave(user);

    await waitFor(() =>
      expect(toast.error).toHaveBeenCalledWith("universalProvider.saveError"),
    );
    expect(api.sync).not.toHaveBeenCalled();
    expect(toast.warning).not.toHaveBeenCalled();
  });

  it("reports success when both steps succeed", async () => {
    const user = userEvent.setup();
    api.sync.mockResolvedValue(true);
    await editAndSave(user);

    await waitFor(() =>
      expect(toast.success).toHaveBeenCalledWith(
        "universalProvider.savedAndSynced",
      ),
    );
    await screen.findByText("Relay renamed");
  });
});
