import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { describe, expect, it, vi } from "vitest";
import { ProviderForm } from "@/components/providers/forms/ProviderForm";
import { createTestQueryClient } from "../utils/testQueryClient";

const toastMocks = vi.hoisted(() => ({ error: vi.fn() }));

vi.mock("sonner", () => ({
  toast: { error: toastMocks.error, success: vi.fn(), info: vi.fn() },
}));

vi.mock("@/components/JsonEditor", () => ({
  default: ({
    value,
    onChange,
  }: {
    value: string;
    onChange: (value: string) => void;
  }) => (
    <textarea
      data-testid="json-editor"
      value={value}
      onChange={(event) => onChange(event.target.value)}
    />
  ),
}));

describe("Gemini settings.json editor", () => {
  it("blocks saving while the JSON is broken instead of dropping the edit", async () => {
    const submit = vi.fn();
    render(
      <QueryClientProvider client={createTestQueryClient()}>
        <ProviderForm
          appId="gemini"
          providerId="relay"
          initialData={{
            name: "Relay",
            settingsConfig: {
              env: {
                GEMINI_API_KEY: "test",
                GOOGLE_GEMINI_BASE_URL: "https://example.com",
              },
              config: {},
            },
          }}
          submitLabel="save-provider"
          onSubmit={submit}
          onCancel={vi.fn()}
        />
      </QueryClientProvider>,
    );

    const editors = await screen.findAllByTestId("json-editor");
    fireEvent.change(editors[editors.length - 1], {
      target: { value: '{"general": ' },
    });
    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));

    await waitFor(() =>
      expect(toastMocks.error).toHaveBeenCalledWith(
        "providerForm.configJsonError",
      ),
    );
    expect(submit).not.toHaveBeenCalled();
  });
});
