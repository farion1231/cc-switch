import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  ProviderForm,
  type ProviderFormValues,
} from "@/components/providers/forms/ProviderForm";
import { createTestQueryClient } from "../utils/testQueryClient";

const toastError = vi.hoisted(() => vi.fn());
vi.mock("sonner", () => ({ toast: { error: toastError, success: vi.fn() } }));

vi.mock("@/components/JsonEditor", () => ({
  default: ({ value }: { value: string }) => (
    <textarea readOnly value={value} />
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
      defaultAccountId: null,
      accounts: [],
    }),
    useXaiOauth: () => ({ isAuthenticated: false, accounts: [] }),
  };
});

function renderAddForm(
  appId: "omo-native" | "opencode",
  onSubmit: (values: ProviderFormValues) => void = vi.fn(),
) {
  render(
    <QueryClientProvider client={createTestQueryClient()}>
      <ProviderForm
        appId={appId}
        submitLabel="add-provider"
        onSubmit={onSubmit}
        onCancel={vi.fn()}
      />
    </QueryClientProvider>,
  );
  return onSubmit;
}

describe("add-provider presets", () => {
  beforeEach(() => {
    toastError.mockReset();
  });

  it("shows the full OpenCode catalog plus a single OMO plugin entry for OmO Native", async () => {
    const onSubmit = renderAddForm("omo-native");

    for (const group of ["vendor", "thirdparty", "cloud", "local"]) {
      expect(
        screen.getByRole("region", { name: `providerPreset.group.${group}` }),
      ).toBeInTheDocument();
    }

    const plugin = screen.getByRole("region", {
      name: "providerPreset.group.plugin",
    });
    const omo = within(plugin).getByRole("button", { name: "OMO" });
    expect(within(plugin).getAllByRole("button")).toHaveLength(1);
    expect(omo).toHaveAttribute(
      "aria-description",
      "https://github.com/code-yeongyu/oh-my-openagent",
    );
    expect(
      within(plugin).queryByRole("button", { name: "Oh My OpenCode" }),
    ).toBeNull();
    expect(
      within(plugin).queryByRole("button", { name: "Oh My OpenCode Slim" }),
    ).toBeNull();

    fireEvent.click(omo);
    expect(screen.getByDisplayValue("OMO")).toBeInTheDocument();
    expect(
      screen.getByDisplayValue(
        "https://github.com/code-yeongyu/oh-my-openagent",
      ),
    ).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "add-provider" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    const values = vi.mocked(onSubmit).mock.calls[0][0];
    expect(values.websiteUrl).toBe(
      "https://github.com/code-yeongyu/oh-my-openagent",
    );
    expect(values.presetCategory).toBe("omo");
    expect(JSON.parse(values.settingsConfig)).toEqual({});
  });

  it("shows the OpenCode-style custom fields for an OmO Native custom configuration", () => {
    renderAddForm("omo-native");

    expect(screen.getByLabelText("API Key")).toBeInTheDocument();
    expect(screen.getByLabelText("Base URL")).toBeInTheDocument();
    expect(document.getElementById("opencode-key")).toBeInTheDocument();
    expect(screen.getByRole("combobox")).toBeInTheDocument();
  });

  it("stores a native OmO provider node from the custom configuration form", async () => {
    const onSubmit = renderAddForm("omo-native");

    fireEvent.change(document.querySelector('input[name="name"]')!, {
      target: { value: "My Gateway" },
    });
    fireEvent.change(document.querySelector("input#opencode-key")!, {
      target: { value: "my-gateway" },
    });
    fireEvent.change(screen.getByLabelText("API Key"), {
      target: { value: "sk-test" },
    });
    fireEvent.change(screen.getByLabelText("Base URL"), {
      target: { value: "https://api.example.com/v1" },
    });

    fireEvent.click(screen.getByRole("button", { name: "add-provider" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    const values = vi.mocked(onSubmit).mock.calls[0][0];
    expect(values.providerKey).toBe("my-gateway");
    const config = JSON.parse(values.settingsConfig);
    expect(config).toMatchObject({
      baseUrl: "https://api.example.com/v1",
      apiKey: "sk-test",
      api: "openai-completions",
    });
    expect(config.models).toEqual([]);
    expect(config.npm).toBeUndefined();
    expect(config.options).toBeUndefined();
  });

  it("loads an existing custom OmO provider into the same fields", () => {
    render(
      <QueryClientProvider client={createTestQueryClient()}>
        <ProviderForm
          appId="omo-native"
          providerId="my-gateway"
          initialData={{
            name: "My Gateway",
            category: "custom",
            settingsConfig: {
              name: "My Gateway",
              baseUrl: "https://api.example.com/v1",
              apiKey: "sk-test",
              api: "anthropic-messages",
              models: [{ id: "model-a", name: "Model A" }],
            },
          }}
          submitLabel="save-provider"
          onSubmit={vi.fn()}
          onCancel={vi.fn()}
        />
      </QueryClientProvider>,
    );

    expect(screen.getByLabelText("Base URL")).toHaveValue(
      "https://api.example.com/v1",
    );
    expect(screen.getByLabelText("API Key")).toHaveValue("sk-test");
    expect(screen.getByDisplayValue("model-a")).toBeInTheDocument();
  });

  it("fills a native OmO provider config for a non-plugin preset", async () => {
    const onSubmit = renderAddForm("omo-native");

    const vendor = screen.getByRole("region", {
      name: "providerPreset.group.vendor",
    });
    fireEvent.click(within(vendor).getByRole("button", { name: "DeepSeek" }));

    expect(screen.getByDisplayValue("DeepSeek")).toBeInTheDocument();
    expect(screen.getByDisplayValue("deepseek")).toBeInTheDocument();
    expect(
      screen.getByDisplayValue("https://platform.deepseek.com"),
    ).toBeInTheDocument();
    expect(screen.getByLabelText("Base URL")).toHaveValue(
      "https://api.deepseek.com/v1",
    );

    fireEvent.click(screen.getByRole("button", { name: "add-provider" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    const values = vi.mocked(onSubmit).mock.calls[0][0];
    expect(values.providerKey).toBe("deepseek");
    expect(values.presetCategory).not.toBe("omo");
    const config = JSON.parse(values.settingsConfig);
    expect(config).toMatchObject({
      name: "DeepSeek",
      baseUrl: "https://api.deepseek.com/v1",
      api: "openai-completions",
    });
    expect(config.models).toEqual([
      expect.objectContaining({
        id: "deepseek-flash",
        name: "DeepSeek V4.1 Flash",
        reasoning: true,
        contextWindow: 1000000,
        maxTokens: 384000,
        input: ["text", "image"],
      }),
    ]);
  });

  it("round-trips a custom model and its attributes through save and reopen", async () => {
    const onSubmit = renderAddForm("omo-native");

    fireEvent.change(document.querySelector('input[name="name"]')!, {
      target: { value: "My Gateway" },
    });
    fireEvent.change(document.querySelector("input#opencode-key")!, {
      target: { value: "my-gateway" },
    });
    fireEvent.change(screen.getByLabelText("API Key"), {
      target: { value: "sk-test" },
    });
    fireEvent.change(screen.getByLabelText("Base URL"), {
      target: { value: "https://api.example.com/v1" },
    });

    fireEvent.click(screen.getByRole("button", { name: "Add manually" }));
    const idInput = screen.getByPlaceholderText("Model ID");
    fireEvent.change(idInput, { target: { value: "my-model" } });
    fireEvent.blur(idInput);
    fireEvent.change(screen.getByPlaceholderText("Display Name"), {
      target: { value: "My Model" },
    });

    fireEvent.click(
      screen.getByRole("button", { name: "Toggle model details" }),
    );
    fireEvent.click(screen.getByLabelText("pi.form.reasoning"));
    fireEvent.click(screen.getByLabelText("pi.form.imageInput"));
    fireEvent.change(screen.getByLabelText("pi.form.contextWindow"), {
      target: { value: "128000" },
    });
    fireEvent.change(screen.getByLabelText("pi.form.maxTokens"), {
      target: { value: "8192" },
    });

    fireEvent.click(screen.getByRole("button", { name: "add-provider" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    const values = vi.mocked(onSubmit).mock.calls[0][0];
    const config = JSON.parse(values.settingsConfig) as {
      models?: unknown;
    };
    expect(config.models).toEqual([
      {
        id: "my-model",
        name: "My Model",
        reasoning: true,
        input: ["text", "image"],
        contextWindow: 128000,
        maxTokens: 8192,
      },
    ]);

    cleanup();
    const onEditSubmit = vi.fn();
    render(
      <QueryClientProvider client={createTestQueryClient()}>
        <ProviderForm
          appId="omo-native"
          providerId="my-gateway"
          initialData={{
            name: "My Gateway",
            category: "custom",
            settingsConfig: config,
          }}
          submitLabel="save-provider"
          onSubmit={onEditSubmit}
          onCancel={vi.fn()}
        />
      </QueryClientProvider>,
    );

    expect(screen.getByDisplayValue("my-model")).toBeInTheDocument();
    expect(screen.getByDisplayValue("My Model")).toBeInTheDocument();
    fireEvent.click(
      screen.getByRole("button", { name: "Toggle model details" }),
    );
    expect(screen.getByLabelText("pi.form.reasoning")).toBeChecked();
    expect(screen.getByLabelText("pi.form.imageInput")).toBeChecked();
    expect(screen.getByLabelText("pi.form.contextWindow")).toHaveValue(128000);
    expect(screen.getByLabelText("pi.form.maxTokens")).toHaveValue(8192);

    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
    await waitFor(() => expect(onEditSubmit).toHaveBeenCalledTimes(1));
    const editedValues = vi.mocked(onEditSubmit).mock.calls[0][0];
    expect(JSON.parse(editedValues.settingsConfig).models).toEqual(
      config.models,
    );
  });

  it("preserves non-common model attributes when saving an OmO provider", async () => {
    const onEditSubmit = vi.fn();
    const settingsConfig = {
      name: "My Gateway",
      baseUrl: "https://api.example.com/v1",
      apiKey: "sk-test",
      api: "openai-completions",
      models: [
        {
          id: "model-a",
          name: "Model A",
          reasoning: true,
          input: ["text", "image"],
          contextWindow: 128000,
          maxTokens: 8192,
          cost: { input: 1, output: 2 },
          compat: { supportsDeveloperRole: false },
        },
      ],
    };
    render(
      <QueryClientProvider client={createTestQueryClient()}>
        <ProviderForm
          appId="omo-native"
          providerId="my-gateway"
          initialData={{
            name: "My Gateway",
            category: "custom",
            settingsConfig,
          }}
          submitLabel="save-provider"
          onSubmit={onEditSubmit}
          onCancel={vi.fn()}
        />
      </QueryClientProvider>,
    );

    fireEvent.click(
      screen.getByRole("button", { name: "Toggle model details" }),
    );
    expect(
      screen.getByDisplayValue('{"input":1,"output":2}'),
    ).toBeInTheDocument();
    expect(
      screen.getByDisplayValue('{"supportsDeveloperRole":false}'),
    ).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Add manually" }));
    const idInputs = screen.getAllByPlaceholderText("Model ID");
    const newIdInput = idInputs[idInputs.length - 1];
    fireEvent.change(newIdInput, { target: { value: "model-b" } });
    fireEvent.blur(newIdInput);

    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
    await waitFor(() => expect(onEditSubmit).toHaveBeenCalledTimes(1));
    const submitted = JSON.parse(
      vi.mocked(onEditSubmit).mock.calls[0][0].settingsConfig,
    );
    expect(submitted.models).toEqual([
      {
        id: "model-a",
        name: "Model A",
        reasoning: true,
        input: ["text", "image"],
        contextWindow: 128000,
        maxTokens: 8192,
        cost: { input: 1, output: 2 },
        compat: { supportsDeveloperRole: false },
      },
      { id: "model-b" },
    ]);
  });

  it("keeps both OpenCode plugin presets with their project URLs", () => {
    renderAddForm("opencode");

    const plugin = screen.getByRole("region", {
      name: "providerPreset.group.plugin",
    });
    const buttons = within(plugin).getAllByRole("button");
    expect(buttons.map((button) => button.getAttribute("aria-label"))).toEqual([
      "Oh My OpenCode",
      "Oh My OpenCode Slim",
    ]);
    expect(
      buttons.map((button) => button.getAttribute("aria-description")),
    ).toEqual([
      "https://github.com/code-yeongyu/oh-my-openagent",
      "https://github.com/alvinunreal/oh-my-opencode-slim",
    ]);
  });
});
