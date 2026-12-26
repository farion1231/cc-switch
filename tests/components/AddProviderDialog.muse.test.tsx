import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { beforeAll, describe, expect, it, vi } from "vitest";
import { AddProviderDialog } from "@/components/providers/AddProviderDialog";
import { createTestQueryClient } from "../utils/testQueryClient";

vi.mock("@/components/JsonEditor", () => ({
  default: ({ value }: { value: string }) => (
    <pre data-testid="config-json">{value}</pre>
  ),
}));

// 后端投影：live 里的全局设置加上这张草稿自己的成员
vi.mock("@/lib/api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/api")>();
  return {
    ...actual,
    providersApi: {
      ...actual.providersApi,
      getEditorView: vi.fn(async (_app: string, draft: object) => ({
        settings: { tui: { theme: "dark" }, ...draft },
        inactive: [],
      })),
    },
  };
});

beforeAll(() => {
  Element.prototype.scrollIntoView = vi.fn();
});

const renderDialog = (onSubmit = vi.fn()) =>
  render(
    <QueryClientProvider client={createTestQueryClient()}>
      <AddProviderDialog
        open
        onOpenChange={vi.fn()}
        appId="muse"
        onSubmit={onSubmit}
      />
    </QueryClientProvider>,
  );

describe("adding a Muse Code provider", () => {
  it("starts on the preset picker and fills the form from the preset", async () => {
    const onSubmit = vi.fn();
    renderDialog(onSubmit);

    // Step 1: the picker is shown before anything is filled in.
    const preset = await screen.findByRole("button", {
      name: /Meta Model API/,
    });
    fireEvent.click(preset);

    expect(await screen.findByDisplayValue("https://api.meta.ai/v1")).toBe(
      document.getElementById("baseUrl"),
    );
    fireEvent.change(document.getElementById("apiKey")!, {
      target: { value: "sk-test" },
    });
    fireEvent.submit(document.getElementById("provider-form")!);

    await waitFor(() => expect(onSubmit).toHaveBeenCalled());
    const provider = onSubmit.mock.calls[0][0];
    expect(provider.name).toBe("Meta Model API");
    expect(provider.settingsConfig.endpoint_transport).toEqual({
      base_url: "https://api.meta.ai/v1",
      auth: "command",
      bearer_command: ["printf", "%s", "sk-test"],
    });
    expect(provider.settingsConfig.model).toBe("muse-wonder-1.0");
    // 全局设置随整份配置交给后端，和打开时的投影一起做三方比较
    expect(provider.settingsConfig.tui).toEqual({ theme: "dark" });
    expect(provider.editorSave.base.tui).toEqual({ theme: "dark" });
  });

  it("lets a custom provider take a key before the address is filled", async () => {
    const onSubmit = vi.fn();
    renderDialog(onSubmit);

    fireEvent.click(
      await screen.findByRole("button", { name: /providerPreset\.custom/ }),
    );
    await waitFor(() =>
      expect(document.getElementById("apiKey")).not.toBeNull(),
    );
    const key = document.getElementById("apiKey") as HTMLInputElement;
    expect(key).toBeEnabled();
    fireEvent.change(key, { target: { value: "sk-custom" } });
    fireEvent.change(document.getElementById("baseUrl")!, {
      target: { value: "https://relay.example.com/v1" },
    });
    expect(key).toHaveValue("sk-custom");
    fireEvent.change(document.querySelector('[name="name"]')!, {
      target: { value: "Relay" },
    });
    fireEvent.submit(document.getElementById("provider-form")!);

    await waitFor(() => expect(onSubmit).toHaveBeenCalled());
    const provider = onSubmit.mock.calls[0][0];
    expect(provider.category).toBe("custom");
    expect(provider.settingsConfig.endpoint_transport).toEqual({
      base_url: "https://relay.example.com/v1",
      auth: "command",
      bearer_command: ["printf", "%s", "sk-custom"],
    });
  });

  it("asks before saving without a key, like the other apps", async () => {
    const onSubmit = vi.fn();
    renderDialog(onSubmit);

    fireEvent.click(
      await screen.findByRole("button", { name: /Meta Model API/ }),
    );
    await screen.findByDisplayValue("https://api.meta.ai/v1");
    fireEvent.submit(document.getElementById("provider-form")!);

    fireEvent.click(
      await screen.findByRole("button", {
        name: "providerForm.softValidation.saveAnyway",
      }),
    );
    await waitFor(() => expect(onSubmit).toHaveBeenCalled());
  });

  it("saves Meta's own sign-in without asking for an endpoint or key", async () => {
    const onSubmit = vi.fn();
    renderDialog(onSubmit);

    fireEvent.click(
      await screen.findByRole("button", { name: /Meta Official/ }),
    );
    await waitFor(() =>
      expect(document.getElementById("provider-form")).not.toBeNull(),
    );
    expect(document.getElementById("baseUrl")).toBeNull();
    expect(document.getElementById("apiKey")).toBeNull();
    fireEvent.submit(document.getElementById("provider-form")!);

    await waitFor(() => expect(onSubmit).toHaveBeenCalled());
    const provider = onSubmit.mock.calls[0][0];
    expect(provider.category).toBe("official");
    expect(provider.settingsConfig).toEqual({
      tui: { theme: "dark" },
      provider: "meta",
    });
  });
});
