import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { QueryClientProvider } from "@tanstack/react-query";
import { describe, expect, it, vi } from "vitest";
import { ProviderForm } from "@/components/providers/forms/ProviderForm";
import type { ProviderMeta } from "@/types";
import { createTestQueryClient } from "../utils/testQueryClient";

vi.mock("@/components/JsonEditor", () => ({
  default: ({ value }: { value: string }) => (
    <textarea readOnly value={value} />
  ),
}));

vi.mock("@/components/providers/forms/hooks", async (importOriginal) => {
  const actual =
    await importOriginal<typeof import("@/components/providers/forms/hooks")>();
  const signedOut = {
    isAuthenticated: false,
    isStatusSuccess: true,
    accounts: [],
  };
  return {
    ...actual,
    useCopilotAuth: () => signedOut,
    useCodexOauth: () => signedOut,
    useXaiOauth: () => signedOut,
  };
});

function renderLogin(
  env: Record<string, string> = {},
  appId: "agy" | "gemini" = "agy",
  category: "official" | "custom" = "custom",
  meta?: ProviderMeta,
) {
  const onSubmit = vi.fn();
  render(
    <QueryClientProvider client={createTestQueryClient()}>
      <ProviderForm
        appId={appId}
        providerId="default"
        submitLabel="save-provider"
        onSubmit={onSubmit}
        onCancel={vi.fn()}
        initialData={{
          name: "Imported login",
          category,
          meta,
          settingsConfig: {
            env,
            config: { model: { name: "Gemini 3.8 Flash (High)" } },
          },
        }}
      />
    </QueryClientProvider>,
  );
  return onSubmit;
}

describe("Antigravity login and API authentication", () => {
  it("saves upstream streaming on the provider, keeping the gateway configuration untouched", async () => {
    Element.prototype.scrollIntoView ??= vi.fn();
    const onSubmit = renderLogin({ GEMINI_API_KEY: "fixture-key" });
    fireEvent.click(
      screen.getByRole("button", { name: /advancedOptionsToggle/ }),
    );
    fireEvent.keyDown(screen.getByRole("combobox", { name: "上游流式" }), {
      key: "ArrowDown",
    });
    fireEvent.click(await screen.findByRole("option", { name: /改成非流式/ }));
    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledOnce());
    const saved = onSubmit.mock.calls[0][0];
    expect(saved.meta.upstreamStreamMode).toBe("nonStream");
    expect(saved.meta.localProxyRequestOverrides).toBeUndefined();
    expect(JSON.parse(saved.settingsConfig).gateway).toBeUndefined();
  });

  it("shows an existing upstream override and clears it when reset to auto", async () => {
    Element.prototype.scrollIntoView ??= vi.fn();
    const onSubmit = renderLogin(
      { GEMINI_API_KEY: "fixture-key" },
      "agy",
      "custom",
      { upstreamStreamMode: "stream" },
    );
    const select = screen.getByRole("combobox", { name: "上游流式" });
    expect(select).toHaveTextContent("改成流式");
    fireEvent.keyDown(select, { key: "ArrowDown" });
    fireEvent.click(await screen.findByRole("option", { name: /不改/ }));
    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledOnce());
    expect(onSubmit.mock.calls[0][0].meta.upstreamStreamMode).toBeUndefined();
  });

  it("saves an imported login after changing its model without a missing-key warning", async () => {
    // 导入的登录卡一律是 official（agy_config 导入时设定）
    const onSubmit = renderLogin({}, "agy", "official");
    fireEvent.change(screen.getByDisplayValue("Gemini 3.8 Flash (High)"), {
      target: { value: "Gemini 3.8 Flash (Low)" },
    });
    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledOnce());
    expect(
      screen.queryByRole("button", {
        name: "providerForm.softValidation.saveAnyway",
      }),
    ).not.toBeInTheDocument();
    const settings = JSON.parse(onSubmit.mock.calls[0][0].settingsConfig);
    expect(settings.config.model.name).toBe("Gemini 3.8 Flash (Low)");
    expect(settings.env.GEMINI_API_KEY).toBeUndefined();
    expect(settings.env.GOOGLE_GEMINI_BASE_URL).toBeUndefined();
  });

  it("saves a Google API key without requiring a custom endpoint", async () => {
    const onSubmit = renderLogin({ GEMINI_API_KEY: "fixture-key" });
    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledOnce());
    expect(
      screen.queryByRole("button", {
        name: "providerForm.softValidation.saveAnyway",
      }),
    ).not.toBeInTheDocument();
  });

  it("warns when a non-official card has no API key", async () => {
    // 不填 Key 的登录模式就是官方卡，非官方卡必须带 Key
    const onSubmit = renderLogin();
    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
    expect(
      await screen.findByRole("button", {
        name: "providerForm.softValidation.saveAnyway",
      }),
    ).toBeInTheDocument();
    expect(onSubmit).not.toHaveBeenCalled();
  });

  it("still warns when a custom endpoint has no API key", async () => {
    const onSubmit = renderLogin({
      GOOGLE_GEMINI_BASE_URL: "https://relay.example",
    });
    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
    expect(
      await screen.findByRole("button", {
        name: "providerForm.softValidation.saveAnyway",
      }),
    ).toBeInTheDocument();
    expect(onSubmit).not.toHaveBeenCalled();
  });

  it("preserves Gemini CLI custom-provider validation", async () => {
    const onSubmit = renderLogin({}, "gemini");
    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
    expect(
      await screen.findByRole("button", {
        name: "providerForm.softValidation.saveAnyway",
      }),
    ).toBeInTheDocument();
    expect(onSubmit).not.toHaveBeenCalled();
  });

  it.each(["agy", "gemini"] as const)(
    "preserves typed slashes in the %s custom endpoint input and saves them",
    async (appId) => {
      const user = userEvent.setup();
      const onSubmit = renderLogin({ GEMINI_API_KEY: "fixture-key" }, appId);
      const input = document.getElementById("baseUrl") as HTMLInputElement;
      expect(input).toBeTruthy();

      await user.type(input, "https://api.example.com/v1");
      expect(input.value).toBe("https://api.example.com/v1");

      await user.type(input, "/");
      expect(input.value).toBe("https://api.example.com/v1/");

      fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
      await waitFor(() => expect(onSubmit).toHaveBeenCalledOnce());
      const settings = JSON.parse(onSubmit.mock.calls[0][0].settingsConfig);
      expect(settings.env.GOOGLE_GEMINI_BASE_URL).toBe(
        "https://api.example.com/v1/",
      );
    },
  );
});
