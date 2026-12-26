import { act, fireEvent, screen, waitFor } from "@testing-library/react";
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
  "provider-oauth": {
    id: "provider-oauth",
    name: "Codex OAuth",
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL: "https://chatgpt.com/backend-api/codex",
      },
    },
    meta: { providerType: "codex_oauth" },
  },
  "provider-official": {
    id: "provider-official",
    name: "Claude Official",
    category: "official",
    settingsConfig: { env: {} },
  },
  "provider-gemini": {
    id: "provider-gemini",
    name: "Gemini Native",
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL: "https://generativelanguage.googleapis.com",
        GEMINI_API_KEY: "sk-gemini",
      },
    },
    meta: { apiFormat: "gemini_native" },
  },
  "provider-copilot-legacy": {
    id: "provider-copilot-legacy",
    name: "Legacy Copilot",
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL: "https://api.githubcopilot.com",
      },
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

  it("disables providers the classifier cannot use", async () => {
    const user = userEvent.setup();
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

    const unusable = [
      ["Codex OAuth", "settings.advanced.safeguards.providerUnsupportedOAuth"],
      [
        "Legacy Copilot",
        "settings.advanced.safeguards.providerUnsupportedOAuth",
      ],
      [
        "Claude Official",
        "settings.advanced.safeguards.providerUnsupportedCredentials",
      ],
      [
        "Gemini Native",
        "settings.advanced.safeguards.providerUnsupportedApiFormat",
      ],
    ];
    for (const [name, reason] of unusable) {
      const option = await screen.findByRole("option", {
        name: `${name} · ${reason}`,
      });
      expect(option).toHaveAttribute("aria-disabled", "true");
    }

    expect(
      await screen.findByRole("option", { name: "OpenAI Gateway" }),
    ).not.toHaveAttribute("aria-disabled", "true");
  });

  it("serializes overlapping saves without losing earlier fields", async () => {
    renderPanel({
      safeguardsClassifier: {
        providerId: "provider-1",
        model: "claude-haiku-4-5",
        apiFormat: "anthropic",
      },
    });

    let serverSettings = structuredClone(mocks.settings);
    mocks.get.mockImplementation(async () => structuredClone(serverSettings));
    let saveCount = 0;
    let releaseFirstSave: (() => void) | undefined;
    mocks.save.mockImplementation(async (payload: Record<string, unknown>) => {
      saveCount += 1;
      if (saveCount === 1) {
        await new Promise<void>((resolve) => {
          releaseFirstSave = resolve;
        });
      }
      serverSettings = payload;
      return payload;
    });

    const timeout = document.querySelector(
      "#safeguards-classifier-timeout",
    ) as HTMLInputElement;
    const prompt = document.querySelector(
      "#safeguards-classifier-prompt",
    ) as HTMLTextAreaElement;

    await act(async () => {
      fireEvent.change(timeout, { target: { value: "10" } });
      fireEvent.blur(timeout);
      fireEvent.change(prompt, { target: { value: "custom policy" } });
      fireEvent.blur(prompt);
    });

    await waitFor(() => expect(mocks.save).toHaveBeenCalledTimes(1));
    expect(mocks.get).toHaveBeenCalledTimes(1);

    await act(async () => {
      releaseFirstSave?.();
    });

    await waitFor(() => expect(mocks.save).toHaveBeenCalledTimes(2));
    expect(mocks.get).toHaveBeenCalledTimes(2);
    expect(mocks.save.mock.calls[0][0].safeguardsClassifier).toMatchObject({
      timeoutSecs: 10,
    });
    expect(mocks.save.mock.calls[1][0].safeguardsClassifier).toMatchObject({
      timeoutSecs: 10,
      prompt: "custom policy",
    });
  });
});
