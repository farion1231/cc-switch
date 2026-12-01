import i18n from "i18next";
import zh from "@/i18n/locales/zh.json";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { ProviderForm } from "@/components/providers/forms/ProviderForm";
import { localRelayDefaults } from "@/lib/api/localRelay";
import { createTestQueryClient } from "../utils/testQueryClient";

vi.mock("@/components/JsonEditor", () => ({
  default: ({ value }: { value: string }) => (
    <textarea readOnly value={value} />
  ),
}));

vi.mock("@/lib/api/providers", async (original) => {
  const actual = await original<typeof import("@/lib/api/providers")>();
  return {
    ...actual,
    providersApi: {
      ...actual.providersApi,
      getClaudeDesktopDefaultRoutes: () => Promise.resolve([]),
    },
  };
});

describe("provider local relay persistence", () => {
  it("preserves Claude relay metadata without showing relay controls in API editing", async () => {
    const submit = vi.fn();
    render(
      <QueryClientProvider client={createTestQueryClient()}>
        <ProviderForm
          appId="claude"
          providerId="relay-a"
          submitLabel="save-provider"
          onCancel={vi.fn()}
          onSubmit={submit}
          initialData={{
            name: "Relay",
            settingsConfig: {
              env: {
                ANTHROPIC_AUTH_TOKEN: "test",
                ANTHROPIC_BASE_URL: "https://example.com",
              },
            },
            meta: {
              isPartner: true,
              localRelay: localRelayDefaults({
                enabled: true,
                localKey: "local-key-123456789",
                models: ["one"],
                systemPromptAppend: "saved prompt",
              }),
            },
          }}
        />
      </QueryClientProvider>,
    );
    expect(screen.queryByLabelText("系统提示词注入")).not.toBeInTheDocument();
    expect(screen.queryByLabelText("模拟客户端")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    expect(submit.mock.calls[0][0].meta).toMatchObject({
      isPartner: true,
      localRelay: {
        enabled: true,
        clientProfile: "standard",
        models: ["one"],
        systemPromptAppend: "saved prompt",
      },
    });
  });
  it("roundtrips local relay settings in the Claude Desktop form", async () => {
    const submit = vi.fn();
    render(
      <QueryClientProvider client={createTestQueryClient()}>
        <ProviderForm
          appId="claude-desktop"
          providerId="desktop-relay"
          submitLabel="save-desktop"
          onCancel={vi.fn()}
          onSubmit={submit}
          initialData={{
            name: "Desktop Official",
            category: "official",
            settingsConfig: { env: {} },
            meta: {
              localRelay: localRelayDefaults({
                enabled: true,
                localKey: "local-key-123456789",
                models: ["desktop-model"],
                systemPromptAppend: "desktop original",
              }),
            },
          }}
        />
      </QueryClientProvider>,
    );
    expect(screen.queryByLabelText("系统提示词注入")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "save-desktop" }));
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    expect(submit.mock.calls[0][0].meta.localRelay).toMatchObject({
      models: ["desktop-model"],
      systemPromptAppend: "desktop original",
    });
  });
  it("saves Codex provider relay settings", async () => {
    const submit = vi.fn();
    render(
      <QueryClientProvider client={createTestQueryClient()}>
        <ProviderForm
          appId="codex"
          providerId="codex-relay"
          submitLabel="save-codex"
          onCancel={vi.fn()}
          onSubmit={submit}
          initialData={{
            name: "Codex Relay",
            settingsConfig: {
              auth: { OPENAI_API_KEY: "sk-local-test" },
              config:
                'model_provider = "relay"\nmodel = "fixture"\n[model_providers.relay]\nname = "Relay"\nbase_url = "https://example.com/v1"\nwire_api = "responses"\n',
            },
            meta: {
              localRelay: localRelayDefaults({
                enabled: true,
                localKey: "local-key-123456789",
                models: ["fixture"],
                systemPromptAppend: "codex original",
              }),
            },
          }}
        />
      </QueryClientProvider>,
    );
    expect(screen.queryByLabelText("系统提示词注入")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "save-codex" }));
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    expect(submit.mock.calls[0][0].meta.localRelay.systemPromptAppend).toBe(
      "codex original",
    );
  });
});

// Register real relay translations; the global test setup intentionally starts with empty resources.
beforeEach(() => {
  i18n.addResourceBundle(
    "zh",
    "translation",
    { localRelay: zh.localRelay, nav: { localRelay: zh.nav.localRelay } },
    true,
    true,
  );
});
