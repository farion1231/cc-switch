import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { QueryClientProvider } from "@tanstack/react-query";
import { describe, expect, it, vi } from "vitest";
import {
  fetchModelsForConfig,
  showFetchModelsError,
} from "@/lib/api/model-fetch";
import { ProviderForm } from "@/components/providers/forms/ProviderForm";
import type { ProviderMeta } from "@/types";
import { createTestQueryClient } from "../utils/testQueryClient";

vi.mock("@/lib/api/model-fetch", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/api/model-fetch")>()),
  fetchModelsForConfig: vi.fn().mockResolvedValue([]),
  showFetchModelsError: vi.fn(),
}));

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
  category: "official" | "custom" | "cloud_provider" = "custom",
  gateway?: Record<string, unknown>,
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
            gateway,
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
      undefined,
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

  it("requires an endpoint for OpenAI discovery and save, then accepts a relay", async () => {
    const onSubmit = renderLogin(
      { GEMINI_API_KEY: "fixture", GOOGLE_GEMINI_BASE_URL: "   " },
      "agy",
      "custom",
      { wireProtocol: "openai" },
    );
    const fetchButton = screen.getByRole("button", {
      name: "providerForm.fetchModels",
    });
    fireEvent.click(fetchButton);
    expect(fetchModelsForConfig).not.toHaveBeenCalled();
    expect(showFetchModelsError).toHaveBeenCalledWith(null, expect.anything(), {
      hasApiKey: true,
      hasBaseUrl: false,
    });

    const endpoint = document.getElementById("baseUrl")!;
    expect(endpoint).toBeRequired();
    const save = screen.getByRole("button", { name: "save-provider" });
    fireEvent.click(save);
    await waitFor(() => expect(endpoint).toHaveFocus());
    expect(endpoint).toHaveAccessibleDescription(
      "providerForm.validation.urlRequired",
    );
    expect(onSubmit).not.toHaveBeenCalled();

    fireEvent.change(endpoint, { target: { value: "https://relay.example" } });
    expect(endpoint).not.toHaveAttribute("aria-invalid");
    fireEvent.click(fetchButton);
    expect(fetchModelsForConfig).toHaveBeenCalledWith(
      "https://relay.example",
      "fixture",
      false,
      undefined,
      undefined,
      { apiFormat: undefined, requestHeaders: {} },
    );
    fireEvent.click(save);
    await waitFor(() => expect(onSubmit).toHaveBeenCalledOnce());
  });

  it("shows the required field even on an imported cloud gateway", () => {
    renderLogin({ GEMINI_API_KEY: "fixture" }, "agy", "cloud_provider", {
      wireProtocol: "openai",
    });
    expect(document.getElementById("baseUrl")).toBeRequired();
  });

  it("keeps Google's default endpoint for Gemini native discovery", async () => {
    renderLogin({ GEMINI_API_KEY: "fixture" });
    expect(document.getElementById("baseUrl")).not.toBeRequired();
    await userEvent
      .setup()
      .click(screen.getByRole("button", { name: "providerForm.fetchModels" }));
    expect(fetchModelsForConfig).toHaveBeenCalledWith(
      "https://generativelanguage.googleapis.com",
      "fixture",
      false,
      undefined,
      undefined,
      { apiFormat: "google-generative-ai", requestHeaders: {} },
    );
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
