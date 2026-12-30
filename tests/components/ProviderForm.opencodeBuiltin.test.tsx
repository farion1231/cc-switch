import {
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { http, HttpResponse } from "msw";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { ProviderForm } from "@/components/providers/forms/ProviderForm";
import { server } from "../msw/server";
import { expectSaveBlocked } from "../utils/saveBlocked";
import { createTestQueryClient } from "../utils/testQueryClient";

const toastError = vi.hoisted(() => vi.fn());
vi.mock("sonner", () => ({ toast: { error: toastError, success: vi.fn() } }));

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

vi.mock("@/components/providers/forms/hooks", async (importOriginal) => {
  const actual =
    await importOriginal<typeof import("@/components/providers/forms/hooks")>();
  return {
    ...actual,
    useCopilotAuth: () => ({
      isAuthenticated: false,
      isStatusSuccess: true,
      accounts: [],
    }),
    useCodexOauth: () => ({
      isAuthenticated: false,
      isStatusSuccess: true,
      accounts: [],
    }),
    useXaiOauth: () => ({ isAuthenticated: false, accounts: [] }),
  };
});

describe("OpenCode built-in provider editing", () => {
  beforeEach(() => {
    toastError.mockClear();
  });

  const renderOverride = (
    settingsConfig: Record<string, unknown>,
    providerId = "opencode-go",
  ) => {
    const onSubmit = vi.fn();
    render(
      <QueryClientProvider client={createTestQueryClient()}>
        <ProviderForm
          appId="opencode"
          providerId={providerId}
          initialData={{ name: "OpenCode Go", settingsConfig }}
          submitLabel="save-provider"
          onSubmit={onSubmit}
          onCancel={vi.fn()}
        />
      </QueryClientProvider>,
    );
    return onSubmit;
  };

  it.each([undefined, "@ai-sdk/openai-compatible"])(
    "edits an existing key-only override with npm %s without requiring models",
    async (npm) => {
      server.use(
        http.post("http://tauri.local/get_opencode_live_provider_ids", () =>
          HttpResponse.json(["opencode-go"]),
        ),
      );
      const settingsConfig = {
        ...(npm ? { npm } : {}),
        options: { apiKey: "test-key" },
      };
      const onSubmit = renderOverride(settingsConfig);
      await screen.findByText("opencode.providerKeyLockedHint");
      fireEvent.change(screen.getByDisplayValue("test-key"), {
        target: { value: "edited-test-key" },
      });
      fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
      await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
      expect(JSON.parse(onSubmit.mock.calls[0][0].settingsConfig)).toEqual({
        ...settingsConfig,
        options: { apiKey: "edited-test-key" },
      });
      expect(toastError).not.toHaveBeenCalled();
    },
  );

  it.each([
    [{ options: { apiKey: "test-key" } }, "opencode-npm"],
    [{ npm: "@ai-sdk/openai-compatible", models: {} }, "opencode-add-model"],
    [{ models: { "glm-5": { name: "GLM 5" } } }, "opencode-npm"],
  ])(
    "rejects incomplete copies outside the live config: %j",
    async (config, expected) => {
      const message =
        expected === "opencode-npm"
          ? "opencode.customProviderRequired"
          : "opencode.modelsRequired";
      const onSubmit = renderOverride(config, "opencode-go-copy");
      await waitFor(() =>
        expect(screen.getByDisplayValue("opencode-go-copy")).toBeEnabled(),
      );
      expect(
        screen.queryByText("opencode.builtinDefaults"),
      ).not.toBeInTheDocument();
      await expectSaveBlocked(
        screen.getByRole("button", { name: "save-provider" }),
        onSubmit,
        expected,
        message,
      );
      expect(
        screen.queryByText("providerForm.softValidation.saveAnyway"),
      ).not.toBeInTheDocument();
    },
  );

  it("does not grant the exception when an existing ID changes", async () => {
    server.use(
      http.post("http://tauri.local/get_opencode_live_provider_ids", () =>
        HttpResponse.json(["opencode-go"]),
      ),
    );
    const onSubmit = renderOverride({ options: { apiKey: "test-key" } });
    await screen.findByText("opencode.providerKeyLockedHint");
    // Simulate a stale/programmatic ID change despite the normal input lock.
    fireEvent.change(screen.getByDisplayValue("opencode-go"), {
      target: { value: "opencode-go-copy" },
    });
    await expectSaveBlocked(
      screen.getByRole("button", { name: "save-provider" }),
      onSubmit,
      "opencode-npm",
      "opencode.customProviderRequired",
    );
  });

  it("does not grant the exception when live membership cannot be read", async () => {
    server.use(
      http.post("http://tauri.local/get_opencode_live_provider_ids", () =>
        HttpResponse.json({ message: "read failed" }, { status: 500 }),
      ),
    );
    const onSubmit = renderOverride({ options: { apiKey: "test-key" } });
    await waitFor(() =>
      expect(screen.getByDisplayValue("opencode-go")).toBeEnabled(),
    );
    await expectSaveBlocked(
      screen.getByRole("button", { name: "save-provider" }),
      onSubmit,
      "opencode-npm",
      "opencode.customProviderRequired",
    );
  });

  it("requires models when creating a new provider", async () => {
    const onSubmit = vi.fn();
    render(
      <QueryClientProvider client={createTestQueryClient()}>
        <ProviderForm
          appId="opencode"
          submitLabel="save-provider"
          onSubmit={onSubmit}
          onCancel={vi.fn()}
        />
      </QueryClientProvider>,
    );
    fireEvent.change(screen.getByLabelText(/opencode.providerKey/), {
      target: { value: "new-provider" },
    });
    fireEvent.change(screen.getByLabelText("provider.name"), {
      target: { value: "New" },
    });
    await expectSaveBlocked(
      screen.getByRole("button", { name: "save-provider" }),
      onSubmit,
      "opencode-add-model",
      "opencode.modelsRequired",
    );
  });

  const renderNewProvider = () => {
    const onSubmit = vi.fn();
    render(
      <QueryClientProvider client={createTestQueryClient()}>
        <ProviderForm
          appId="opencode"
          submitLabel="save-provider"
          onSubmit={onSubmit}
          onCancel={vi.fn()}
        />
      </QueryClientProvider>,
    );
    fireEvent.change(screen.getByLabelText(/opencode.providerKey/), {
      target: { value: "demo-provider" },
    });
    fireEvent.change(screen.getByLabelText("provider.name"), {
      target: { value: "Demo" },
    });
    return onSubmit;
  };

  const pasteJson = (config: Record<string, unknown>) => {
    fireEvent.change(screen.getByTestId("json-editor"), {
      target: { value: JSON.stringify(config, null, 2) },
    });
  };

  it("saves a pasted V1 declaration while the model list was empty", async () => {
    const onSubmit = renderNewProvider();
    const pasted = {
      npm: "@ai-sdk/openai",
      name: "Demo",
      options: { baseURL: "https://example.invalid/v1", apiKey: "dummy" },
      models: { "demo-model": { name: "Demo Model" } },
    };
    pasteJson(pasted);
    // The structured fields follow the pasted JSON.
    expect(
      screen.getByDisplayValue("https://example.invalid/v1"),
    ).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    expect(toastError).not.toHaveBeenCalled();
    expect(JSON.parse(onSubmit.mock.calls[0][0].settingsConfig)).toEqual(
      pasted,
    );
  });

  it("keeps a pasted custom npm package that the selector does not list", async () => {
    const onSubmit = renderNewProvider();
    const pasted = {
      npm: "@ai-sdk/mistral",
      options: { baseURL: "https://example.invalid/v1", apiKey: "dummy" },
      models: { "demo-model": { name: "Demo Model" }, broken: null },
    };
    pasteJson(pasted);
    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    expect(JSON.parse(onSubmit.mock.calls[0][0].settingsConfig)).toEqual(
      pasted,
    );
  });

  it("accepts a pasted full config holding the declaration under provider.<id>", async () => {
    const onSubmit = renderNewProvider();
    pasteJson({
      $schema: "https://opencode.ai/config.json",
      provider: {
        "demo-provider": {
          npm: "@ai-sdk/openai",
          models: { "demo-model": { name: "Demo Model" } },
        },
      },
    });
    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    expect(toastError).not.toHaveBeenCalled();
  });

  it("rejects a pasted V1 declaration whose models were emptied", async () => {
    const onSubmit = renderNewProvider();
    pasteJson({
      npm: "@ai-sdk/openai",
      models: { "demo-model": { name: "Demo Model" } },
    });
    pasteJson({ npm: "@ai-sdk/openai", models: {} });
    await expectSaveBlocked(
      screen.getByRole("button", { name: "save-provider" }),
      onSubmit,
      "opencode-add-model",
      "opencode.modelsRequired",
    );
  });

  it.each(["https://opencode.ai/zen/go/v1", "https://custom.example/v1"])(
    "fetches models using the imported Base URL %s and saves the override",
    async (baseURL) => {
      const requests: unknown[] = [];
      server.use(
        http.post("http://tauri.local/get_opencode_live_provider_ids", () =>
          HttpResponse.json(["opencode-go"]),
        ),
        http.post(
          "http://tauri.local/fetch_models_for_config",
          async ({ request }) => {
            requests.push(await request.json());
            return HttpResponse.json([{ id: "glm-5.2", ownedBy: null }]);
          },
        ),
      );
      const settingsConfig = {
        name: "OpenCode Go",
        options: { apiKey: "test-key", baseURL },
      };
      const onSubmit = vi.fn();
      render(
        <QueryClientProvider client={createTestQueryClient()}>
          <ProviderForm
            appId="opencode"
            providerId="opencode-go"
            initialData={{ name: "OpenCode Go", settingsConfig }}
            submitLabel="save-provider"
            onSubmit={onSubmit}
            onCancel={vi.fn()}
          />
        </QueryClientProvider>,
      );

      // The input is also disabled while loading; wait for the loaded lock hint.
      await screen.findByText("opencode.providerKeyLockedHint");
      expect(screen.getByDisplayValue("opencode-go")).toBeDisabled();
      expect(screen.getByText("opencode.builtinDefaults")).toBeInTheDocument();
      expect(screen.getByDisplayValue(baseURL)).toBeInTheDocument();
      fireEvent.click(
        screen.getByRole("button", { name: "providerForm.fetchModels" }),
      );
      const picker = await screen.findByRole("dialog");
      expect(
        within(picker).getByRole("checkbox", { name: "glm-5.2" }),
      ).toBeInTheDocument();
      fireEvent.click(
        within(picker).getByRole("button", { name: "common.cancel" }),
      );
      expect(requests).toEqual([
        expect.objectContaining({ baseUrl: baseURL, apiKey: "test-key" }),
      ]);
      const saveButton = screen.getByRole("button", { name: "save-provider" });
      expect(saveButton).toBeEnabled();
      fireEvent.click(saveButton);
      await waitFor(() => {
        expect(toastError).not.toHaveBeenCalled();
        expect(onSubmit).toHaveBeenCalledTimes(1);
      });
      expect(JSON.parse(onSubmit.mock.calls[0][0].settingsConfig)).toEqual(
        settingsConfig,
      );
    },
  );

  it("edits a credential-managed opencode-go card even when removed from live IDs", async () => {
    server.use(
      http.post("http://tauri.local/get_opencode_live_provider_ids", () =>
        HttpResponse.json([]),
      ),
    );
    const onSubmit = vi.fn();
    render(
      <QueryClientProvider client={createTestQueryClient()}>
        <ProviderForm
          appId="opencode"
          providerId="opencode-go"
          initialData={{
            name: "OpenCode Go",
            settingsConfig: { options: { apiKey: "cred-key" } },
            meta: { opencodeCredentialIntegration: "opencode-go" },
          }}
          submitLabel="save-provider"
          onSubmit={onSubmit}
          onCancel={vi.fn()}
        />
      </QueryClientProvider>,
    );
    await waitFor(() =>
      expect(screen.getByDisplayValue("opencode-go")).toBeEnabled(),
    );
    fireEvent.change(screen.getByDisplayValue("cred-key"), {
      target: { value: "cred-key-edited" },
    });
    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    expect(JSON.parse(onSubmit.mock.calls[0][0].settingsConfig)).toEqual({
      options: { apiKey: "cred-key-edited" },
    });
    expect(onSubmit.mock.calls[0][0].meta?.opencodeCredentialIntegration).toBe(
      "opencode-go",
    );
  });

  it("clears opencodeCredentialIntegration when renaming a credential-managed card", async () => {
    server.use(
      http.post("http://tauri.local/get_opencode_live_provider_ids", () =>
        HttpResponse.json([]),
      ),
    );
    const onSubmit = vi.fn();
    render(
      <QueryClientProvider client={createTestQueryClient()}>
        <ProviderForm
          appId="opencode"
          providerId="opencode-go"
          initialData={{
            name: "OpenCode Go",
            settingsConfig: {
              npm: "@ai-sdk/openai-compatible",
              options: { apiKey: "cred-key" },
              models: { "glm-5.3": { name: "GLM 5.3" } },
            },
            meta: { opencodeCredentialIntegration: "opencode-go" },
          }}
          submitLabel="save-provider"
          onSubmit={onSubmit}
          onCancel={vi.fn()}
        />
      </QueryClientProvider>,
    );
    const keyInput = await screen.findByDisplayValue("opencode-go");
    await waitFor(() => expect(keyInput).toBeEnabled());
    fireEvent.change(keyInput, { target: { value: "opencode-go-copy" } });
    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    expect(
      onSubmit.mock.calls[0][0].meta?.opencodeCredentialIntegration,
    ).toBeUndefined();
  });
});
