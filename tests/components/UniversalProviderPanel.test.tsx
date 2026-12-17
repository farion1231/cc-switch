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
vi.mock("@/components/universal/UniversalProviderFormModal", () => ({
  UniversalProviderFormModal: () => null,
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
