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

const OFFICIAL = "https://api.deepseek.com/anthropic";
const OPENCODE_GO = "https://opencode.ai/zen/go";
const RELAY = "https://relay.example.com";

async function renderForm(baseUrl: string, peakPricing?: boolean) {
  const submit = vi.fn();
  const { container } = render(
    <QueryClientProvider client={createTestQueryClient()}>
      <ProviderForm
        appId="claude"
        providerId="deepseek"
        initialData={{
          name: "DeepSeek",
          settingsConfig: {
            env: { ANTHROPIC_AUTH_TOKEN: "test", ANTHROPIC_BASE_URL: baseUrl },
          },
          // 有倍率时高级选项默认展开
          meta: { billingMultiplier: "0.5", peakPricing },
        }}
        submitLabel="save-provider"
        onSubmit={submit}
        onCancel={vi.fn()}
      />
    </QueryClientProvider>,
  );
  await screen.findByDisplayValue("0.5");
  return {
    field: container.querySelector("#claude-peak-pricing")!,
    save: async () => {
      fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
      await waitFor(() => expect(submit).toHaveBeenCalledOnce());
      return submit.mock.calls[0][0].meta;
    },
  };
}

describe("DeepSeek peak pricing switch", () => {
  it.each([
    [OFFICIAL, undefined, "true"],
    [OPENCODE_GO, undefined, "true"],
    [RELAY, undefined, "false"],
    [OFFICIAL, false, "false"],
    [RELAY, true, "true"],
  ])("shows %s with %s as %s", async (baseUrl, stored, checked) => {
    const { field } = await renderForm(baseUrl, stored);
    expect(field).toHaveAttribute("aria-checked", checked);
  });

  it("stores a choice that differs from the default", async () => {
    const { field, save } = await renderForm(RELAY);
    fireEvent.click(field);
    expect((await save()).peakPricing).toBe(true);
  });

  it("drops the stored choice when set back to the default", async () => {
    const { field, save } = await renderForm(OFFICIAL, false);
    fireEvent.click(field);
    expect(await save()).not.toHaveProperty("peakPricing");
  });
});
