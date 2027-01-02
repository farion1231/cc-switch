import { fireEvent, screen, waitFor } from "@testing-library/react";
import { http, HttpResponse } from "msw";
import { describe, expect, it, vi } from "vitest";
import { ProviderCard } from "@/components/providers/ProviderCard";
import type { AppId } from "@/lib/api";
import { replaceRetiredChatGptModels } from "@/lib/retiredChatGptModels";
import type { Provider } from "@/types";
import { server } from "../msw/server";
import { renderWithQueryClient } from "../utils/testQueryClient";

vi.mock("@/components/providers/ProviderCardActions", () => ({
  ProviderCardActions: () => null,
}));
vi.mock("@/components/CodexOauthQuotaFooter", () => ({ default: () => null }));

const card = (
  env: Record<string, unknown>,
  meta: Provider["meta"] = {},
): Provider => ({
  id: "chatgpt",
  name: "Codex",
  category: "third_party",
  settingsConfig: { env, permissions: { allow: ["gpt-5.6-sol"] } },
  meta: { providerType: "codex_oauth", ...meta },
});

const oldEnv = {
  ANTHROPIC_BASE_URL: "https://chatgpt.com/backend-api/codex",
  ANTHROPIC_MODEL: "gpt-5.6-sol",
  ANTHROPIC_DEFAULT_OPUS_MODEL: "gpt-5.6-sol[1M]",
  ANTHROPIC_DEFAULT_OPUS_MODEL_NAME: "GPT-5.6 Sol",
  ANTHROPIC_DEFAULT_SONNET_MODEL: "gpt-5.6-terra",
  ANTHROPIC_DEFAULT_HAIKU_MODEL: "gpt-5.6-luna",
  CLAUDE_CODE_MAX_CONTEXT_TOKENS: "272000",
};

const renderCard = (provider: Provider, appId: AppId = "claude") =>
  renderWithQueryClient(
    <ProviderCard
      provider={provider}
      appId={appId}
      isCurrent={false}
      presentation={{ chips: [], buttons: [] }}
      onEdit={vi.fn()}
      onDelete={vi.fn()}
      onConfigureUsage={vi.fn()}
      onOpenWebsite={vi.fn()}
      onDuplicate={vi.fn()}
    />,
  );

describe("retired ChatGPT models", () => {
  it("replaces only the models ChatGPT accounts lost", () => {
    const provider = card(oldEnv);
    const result = replaceRetiredChatGptModels(provider);
    expect(result?.retired).toEqual(["GPT-5.6 Sol", "GPT-5.6 Terra"]);
    expect(result?.provider).toEqual({
      ...provider,
      settingsConfig: {
        permissions: { allow: ["gpt-5.6-sol"] },
        env: {
          ...oldEnv,
          ANTHROPIC_MODEL: "gpt-6.2-sol",
          ANTHROPIC_DEFAULT_OPUS_MODEL: "gpt-6.2-sol[1M]",
          ANTHROPIC_DEFAULT_OPUS_MODEL_NAME: "GPT-6.2 Sol",
          ANTHROPIC_DEFAULT_SONNET_MODEL: "gpt-6.1-terra",
        },
      },
    });
    expect(
      replaceRetiredChatGptModels(
        card({
          ANTHROPIC_MODEL: "gpt-6.2-sol",
          ANTHROPIC_DEFAULT_OPUS_MODEL: "gpt-5.6-sol-custom",
        }),
      ),
    ).toBeNull();
  });

  it("replaces Claude Desktop routes and keeps their other settings", () => {
    const result = replaceRetiredChatGptModels(
      card(
        {},
        {
          claudeDesktopModelRoutes: {
            "claude-opus-5-5": {
              model: "gpt-5.6-sol",
              labelOverride: "gpt-5.6-sol",
              supports1m: false,
            },
            "claude-haiku-5-5": { model: "gpt-6-luna" },
          },
        },
      ),
    );
    expect(result?.provider.meta?.claudeDesktopModelRoutes).toEqual({
      "claude-opus-5-5": {
        model: "gpt-6.2-sol",
        labelOverride: "gpt-6.2-sol",
        supports1m: false,
      },
      "claude-haiku-5-5": { model: "gpt-6-luna" },
    });
  });

  it("saves the new models from the card", async () => {
    const saved = vi.fn();
    server.use(
      http.post("http://tauri.local/update_provider", async ({ request }) => {
        saved(await request.json());
        return HttpResponse.json(true);
      }),
    );
    renderCard(card(oldEnv));
    expect(screen.getByText("codexOauth.retiredModels")).toBeInTheDocument();
    fireEvent.click(
      screen.getByRole("button", { name: "codexOauth.replaceRetiredModels" }),
    );
    await waitFor(() => expect(saved).toHaveBeenCalledTimes(1));
    expect(saved.mock.calls[0][0]).toMatchObject({
      app: "claude",
      provider: {
        id: "chatgpt",
        settingsConfig: { env: { ANTHROPIC_MODEL: "gpt-6.2-sol" } },
      },
    });
  });

  it("leaves API-key cards and updated cards alone", () => {
    const { unmount } = renderCard({ ...card(oldEnv), meta: {} });
    expect(screen.queryByText("codexOauth.retiredModels")).toBeNull();
    unmount();
    renderCard(card({ ANTHROPIC_MODEL: "gpt-6.2-sol" }));
    expect(screen.queryByText("codexOauth.retiredModels")).toBeNull();
  });
});
