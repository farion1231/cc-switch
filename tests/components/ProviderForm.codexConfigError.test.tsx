import { fireEvent, render, screen } from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { describe, expect, it, vi } from "vitest";
import { ProviderForm } from "@/components/providers/forms/ProviderForm";
import { expectSaveBlocked } from "../utils/saveBlocked";
import { createTestQueryClient } from "../utils/testQueryClient";

const toastMocks = vi.hoisted(() => ({ error: vi.fn() }));

vi.mock("sonner", () => ({
  toast: { error: toastMocks.error, success: vi.fn(), info: vi.fn() },
}));

vi.mock("@/components/JsonEditor", () => ({
  default: ({
    id,
    value,
    onChange,
  }: {
    id?: string;
    value: string;
    onChange: (value: string) => void;
  }) => (
    <textarea
      id={id}
      data-testid="json-editor"
      value={value}
      onChange={(event) => onChange(event.target.value)}
    />
  ),
}));

const CONFIG = `model_provider = "relay"
model = "gpt-5"

[model_providers.relay]
name = "relay"
base_url = "https://example.com/v1"
wire_api = "responses"
`;

describe("Codex config.toml editor", () => {
  it("blocks saving right away when the TOML is broken", async () => {
    const submit = vi.fn();
    render(
      <QueryClientProvider client={createTestQueryClient()}>
        <ProviderForm
          appId="codex"
          providerId="relay"
          initialData={{
            name: "Relay",
            settingsConfig: {
              auth: { OPENAI_API_KEY: "test" },
              config: CONFIG,
            },
          }}
          submitLabel="save-provider"
          onSubmit={submit}
          onCancel={vi.fn()}
        />
      </QueryClientProvider>,
    );

    const editors = await screen.findAllByTestId("json-editor");
    const configEditor = editors.find((editor) =>
      (editor as HTMLTextAreaElement).value.includes("model_provider"),
    );
    if (!configEditor) throw new Error("config.toml editor not found");
    // 改完立刻保存：防抖的校验还没跑，保存时也要拦下
    fireEvent.change(configEditor, {
      target: { value: `${CONFIG}\n[broken` },
    });
    await expectSaveBlocked(
      screen.getByRole("button", { name: "save-provider" }),
      submit,
      "codexConfig",
    );
    expect(toastMocks.error).not.toHaveBeenCalled();
  });
});
