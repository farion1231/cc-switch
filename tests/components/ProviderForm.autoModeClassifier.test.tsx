import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { describe, expect, it, vi } from "vitest";
import { ProviderForm } from "@/components/providers/forms/ProviderForm";
import { createTestQueryClient } from "../utils/testQueryClient";

vi.mock("@/components/JsonEditor", () => ({
  default: ({ value }: { value: string }) => (
    <textarea readOnly value={value} />
  ),
}));

const SETTINGS = {
  env: {
    ANTHROPIC_AUTH_TOKEN: "test",
    ANTHROPIC_BASE_URL: "https://relay.example.com",
  },
};

async function renderForm(meta?: Record<string, unknown>) {
  const submit = vi.fn();
  const { container } = render(
    <QueryClientProvider client={createTestQueryClient()}>
      <ProviderForm
        appId="claude"
        providerId="relay"
        initialData={{
          name: "Relay",
          category: "third_party",
          settingsConfig: SETTINGS,
          meta,
        }}
        submitLabel="save-provider"
        onSubmit={submit}
        onCancel={vi.fn()}
      />
    </QueryClientProvider>,
  );
  await screen.findByRole("button", { name: "save-provider" });
  return {
    container,
    save: async () => {
      fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
      await waitFor(() => expect(submit).toHaveBeenCalledOnce());
      return submit.mock.calls[0][0].meta;
    },
  };
}

describe("Claude provider auto mode classifier model", () => {
  it("shows the model mapping row and saves the trimmed model", async () => {
    const { container, save } = await renderForm({ isPartner: true });
    const toggle = screen.getByRole("button", {
      name: "providerForm.advancedOptionsToggle",
    });
    if (toggle.getAttribute("aria-expanded") !== "true") {
      fireEvent.click(toggle);
    }

    const row = await screen.findByTestId("claude-auto-mode-classifier-row");
    const input = container.querySelector("#claudeAutoModeClassifierModel")!;
    expect(row.contains(input)).toBe(true);
    fireEvent.change(input, { target: { value: "  claude-haiku-4-5  " } });

    const meta = await save();
    expect(meta.autoModeClassifierModel).toBe("claude-haiku-4-5");
    expect(meta.isPartner).toBe(true);
  });

  it("clears the stored model when the field is emptied", async () => {
    const { container, save } = await renderForm({
      autoModeClassifierModel: "claude-haiku-4-5",
    });
    const input = await waitFor(() =>
      container.querySelector("#claudeAutoModeClassifierModel"),
    );
    expect(input).toHaveValue("claude-haiku-4-5");

    fireEvent.change(input!, { target: { value: "   " } });
    const meta = await save();
    expect(meta).not.toHaveProperty("autoModeClassifierModel");
  });
});
