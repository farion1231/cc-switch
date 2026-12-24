import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { SafeguardsClassifierPanel } from "@/components/settings/SafeguardsClassifierPanel";
import { renderWithQueryClient as render } from "../utils/testQueryClient";

const mocks = vi.hoisted(() => ({
  settings: {} as Record<string, unknown>,
  providersData: { providers: {}, currentProviderId: "" },
  get: vi.fn(),
  save: vi.fn(),
  fetchModelsForConfig: vi.fn(),
  showFetchModelsError: vi.fn(),
  toastError: vi.fn(),
  toastInfo: vi.fn(),
}));

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

vi.mock("@/lib/query", () => ({
  useSettingsQuery: () => ({ data: mocks.settings }),
  useProvidersQuery: () => ({ data: mocks.providersData }),
}));

vi.mock("@/lib/api", () => ({
  settingsApi: { get: mocks.get, save: mocks.save },
}));

vi.mock("@/lib/api/model-fetch", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/api/model-fetch")>();
  return {
    ...actual,
    fetchModelsForConfig: mocks.fetchModelsForConfig,
    showFetchModelsError: mocks.showFetchModelsError,
  };
});

vi.mock("@/lib/toast", () => ({
  toast: { error: mocks.toastError, info: mocks.toastInfo },
}));

const providers = {
  "provider-1": {
    id: "provider-1",
    name: "Anthropic",
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL: "https://api.anthropic.com",
        ANTHROPIC_AUTH_TOKEN: "sk-ant",
      },
    },
    meta: { apiFormat: "anthropic" },
  },
  "provider-2": {
    id: "provider-2",
    name: "OpenAI Gateway",
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL: "https://gateway.example.com",
        ANTHROPIC_API_KEY: "sk-gateway",
      },
    },
    meta: {
      apiFormat: "openai_chat",
      apiKeyField: "ANTHROPIC_API_KEY",
    },
  },
};

function renderPanel(settings: Record<string, unknown>) {
  mocks.settings = settings;
  mocks.get.mockResolvedValue(settings);
  mocks.save.mockResolvedValue(settings);
  render(<SafeguardsClassifierPanel />);
}

describe("SafeguardsClassifierPanel", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    Element.prototype.scrollIntoView = vi.fn();
    mocks.providersData = { providers, currentProviderId: "provider-1" };
    mocks.fetchModelsForConfig.mockResolvedValue([]);
  });

  it("saves the selected classifier interface type", async () => {
    const user = userEvent.setup();
    renderPanel({
      safeguardsClassifier: {
        providerId: "provider-1",
        model: "claude-haiku-4-5",
        apiFormat: "anthropic",
      },
    });

    await user.click(
      document.querySelector("#safeguards-classifier-api-format")!,
    );
    await user.click(
      await screen.findByRole("option", {
        name: "providerForm.apiFormatOpenAIChat",
      }),
    );

    await waitFor(() => expect(mocks.save).toHaveBeenCalled());
    expect(mocks.save.mock.calls[0][0].safeguardsClassifier).toEqual({
      providerId: "provider-1",
      model: "claude-haiku-4-5",
      apiFormat: "openai_chat",
    });
  });

  it("auto-fetches models after selecting a provider and saves the picked model", async () => {
    const user = userEvent.setup();
    mocks.fetchModelsForConfig.mockResolvedValue([
      { id: "gpt-5", ownedBy: "openai" },
      { id: "claude-sonnet", ownedBy: "anthropic" },
    ]);
    renderPanel({
      safeguardsClassifier: {
        providerId: "provider-1",
        model: "claude-haiku-4-5",
        apiFormat: "anthropic",
      },
    });

    await user.click(
      document.querySelector("#safeguards-classifier-provider")!,
    );
    await user.click(
      await screen.findByRole("option", { name: "OpenAI Gateway" }),
    );

    await waitFor(() =>
      expect(mocks.fetchModelsForConfig).toHaveBeenCalledWith(
        "https://gateway.example.com",
        "sk-gateway",
        false,
        undefined,
        "",
        {
          apiFormat: undefined,
          requestHeaders: undefined,
        },
      ),
    );

    await user.click(
      await screen.findByRole("button", {
        name: "providerForm.searchModelAriaLabel",
      }),
    );
    await user.click(await screen.findByRole("option", { name: "gpt-5" }));

    await waitFor(() => expect(mocks.save).toHaveBeenCalled());
    expect(mocks.save.mock.calls[0][0].safeguardsClassifier).toEqual({
      providerId: "provider-2",
      model: "gpt-5",
      apiFormat: "openai_chat",
    });
  });
});
