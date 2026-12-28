import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { expect, it, vi } from "vitest";
import { ProviderForm } from "@/components/providers/forms/ProviderForm";
import { createTestQueryClient } from "../utils/testQueryClient";

vi.mock("@/components/JsonEditor", () => ({
  default: () => null,
}));

it.each(["custom", "direct", "global"])(
  "saves %s outbound policy",
  async (mode) => {
    const submit = vi.fn();
    const url = "http://127.0.0.1:7890";
    const { container } = render(
      <QueryClientProvider client={createTestQueryClient()}>
        <ProviderForm
          appId="claude"
          providerId="relay"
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
              outboundProxy: mode === "global" ? { mode: "direct" } : undefined,
            },
          }}
          submitLabel="save-provider"
          onSubmit={submit}
          onCancel={vi.fn()}
        />
      </QueryClientProvider>,
    );
    const select =
      container.querySelector<HTMLSelectElement>("#outbound-mode")!;
    expect(select.value).toBe(mode === "global" ? "direct" : "global");
    fireEvent.change(select, { target: { value: mode } });
    if (mode === "custom") {
      fireEvent.change(screen.getByPlaceholderText(url), {
        target: { value: url },
      });
    }
    fireEvent.click(
      await screen.findByRole("button", { name: "save-provider" }),
    );
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    const { meta } = submit.mock.calls[0][0];
    expect(meta.isPartner).toBe(true);
    expect(meta.outboundProxy).toEqual(
      mode === "global"
        ? undefined
        : mode === "direct"
          ? { mode }
          : { mode, url },
    );
  },
);
