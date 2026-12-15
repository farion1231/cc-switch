import { QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { beforeAll, describe, expect, it, vi } from "vitest";
import { QoderProviderForm } from "@/components/providers/forms/QoderProviderForm";
import type { ProviderFormProps } from "@/components/providers/forms/ProviderForm";
import { qoderProviderPresets } from "@/config/qoderProviderPresets";
import type { QoderProvider } from "@/lib/api/qoder";
import { getSettings } from "../msw/state";
import { server } from "../msw/server";
import { createTestQueryClient } from "../utils/testQueryClient";

beforeAll(() => {
  Element.prototype.scrollIntoView ??= vi.fn();
});

vi.mock("@/components/JsonEditor", () => ({
  default: ({
    id,
    value,
    onChange,
  }: {
    id: string;
    value: string;
    onChange: (text: string) => void;
  }) => (
    <textarea
      id={id}
      value={value}
      onChange={(event) => onChange(event.target.value)}
    />
  ),
}));

const nativeProvider: QoderProvider = {
  displayName: "Native provider",
  type: "openai-compatible",
  baseUrl: "https://example.test/v1",
  apiKey: "${NATIVE_API_KEY}",
  protocol: "anthropic",
  authType: "api-key",
  model: "model-one",
  routing: { summary: "model-one" },
  anthropic: { cache: { mode: "off", ttl: "1h" } },
  models: [
    {
      model: "model-one",
      displayName: "Model One",
      contextWindow: 200000,
      maxOutputTokens: 8192,
      capabilities: {
        tools: true,
        vision: true,
        thinking: { modes: ["adaptive"], supportedEffortLevels: ["high"] },
      },
      customNativeOption: "keep",
    },
  ],
};

function setup(props: Partial<ProviderFormProps> = {}) {
  const onSubmit = vi.fn();
  const onAccountLoginChange = vi.fn();
  const onManageAuthAccounts = vi.fn();
  render(
    <QueryClientProvider client={createTestQueryClient()}>
      <QoderProviderForm
        appId="qoder"
        submitLabel="Save"
        onSubmit={onSubmit}
        onCancel={() => {}}
        onAccountLoginChange={onAccountLoginChange}
        onManageAuthAccounts={onManageAuthAccounts}
        {...props}
      />
    </QueryClientProvider>,
  );
  return { onSubmit, onAccountLoginChange, onManageAuthAccounts };
}

const saveButton = () => screen.getByRole("button", { name: "Save" });
const nativeEditor = () =>
  screen.getByLabelText(
    "providerForm.nativeConfig.title",
  ) as HTMLTextAreaElement;
const modelIds = () =>
  screen
    .getAllByLabelText("opencode.modelId")
    .map((input) => (input as HTMLInputElement).value);

/** A complete custom provider, so only the field under test decides validity. */
async function fillCustomProvider(key: string) {
  const user = userEvent.setup();
  fireEvent.change(screen.getByLabelText("opencode.providerKey"), {
    target: { value: key },
  });
  fireEvent.change(screen.getByLabelText("provider.name"), {
    target: { value: "My API" },
  });
  fireEvent.change(screen.getByLabelText("opencode.baseUrl"), {
    target: { value: "https://example.test/v1" },
  });
  fireEvent.change(screen.getByLabelText("API Key"), {
    target: { value: "example-key" },
  });
  await user.click(screen.getByRole("button", { name: "opencode.addModel" }));
  fireEvent.change(screen.getByLabelText("opencode.modelId"), {
    target: { value: "vendor/model-a" },
  });
  return user;
}

describe("QoderProviderForm", () => {
  it.each([
    ["global", "qoder.officialAccount"],
    ["cn", "qoder.officialAccountCn"],
  ] as const)(
    "sends the %s account preset to the Authorization Center",
    async (edition, presetName) => {
      server.use(
        http.post("http://tauri.local/get_settings", () =>
          HttpResponse.json({ ...getSettings(), qoderEdition: edition }),
        ),
      );
      const user = userEvent.setup();
      const { onAccountLoginChange, onManageAuthAccounts, onSubmit } = setup();
      await user.click(
        screen.getByRole("button", { name: /^providerPreset\.group\.login / }),
      );
      await user.click(await screen.findByRole("button", { name: presetName }));
      expect(screen.getByText("qoder.loginDescription")).toBeInTheDocument();
      // No API-key form for the official account: login lives in the Authorization Center.
      expect(
        screen.queryByLabelText("opencode.baseUrl"),
      ).not.toBeInTheDocument();
      expect(screen.queryByLabelText("API Key")).not.toBeInTheDocument();
      expect(
        screen.queryByRole("button", { name: "Save" }),
      ).not.toBeInTheDocument();
      expect(onAccountLoginChange).toHaveBeenLastCalledWith(true);
      await user.click(
        screen.getByRole("button", { name: "qoder.manageAccounts" }),
      );
      expect(onManageAuthAccounts).toHaveBeenCalledWith("qoder_oauth");
      expect(onSubmit).not.toHaveBeenCalled();

      // Leaving the account preset hands the dialog its own buttons back.
      await user.click(
        screen.getByRole("button", { name: "providerPreset.custom" }),
      );
      expect(onAccountLoginChange).toHaveBeenLastCalledWith(false);
      expect(saveButton()).toBeDisabled();
    },
  );

  it("creates a custom provider whose default model falls back to the first model", async () => {
    const { onSubmit, onAccountLoginChange } = setup();
    expect(onAccountLoginChange).toHaveBeenLastCalledWith(false);
    expect(saveButton()).toBeDisabled();
    const user = await fillCustomProvider("my-api");
    await user.click(screen.getByRole("button", { name: "opencode.addModel" }));
    fireEvent.change(screen.getAllByLabelText("opencode.modelId")[1], {
      target: { value: " vendor/model-b " },
    });
    expect(screen.getByText("qoder.providerDefaultModel")).toBeInTheDocument();
    expect(saveButton()).toBeEnabled();
    await user.click(saveButton());
    await waitFor(() => expect(onSubmit).toHaveBeenCalledOnce());
    const saved = onSubmit.mock.calls[0][0];
    expect(saved).toMatchObject({
      name: "My API",
      providerKey: "my-api",
      presetCategory: "custom",
    });
    expect(JSON.parse(saved.settingsConfig)).toEqual({
      type: "openai-compatible",
      displayName: "My API",
      baseUrl: "https://example.test/v1",
      apiKey: "example-key",
      protocol: "openai",
      authType: "bearer",
      model: "vendor/model-a",
      models: [
        {
          model: "vendor/model-a",
          capabilities: { tools: true, vision: false },
        },
        {
          model: "vendor/model-b",
          capabilities: { tools: true, vision: false },
        },
      ],
    });
  });

  it.each([
    ["the official card prefix", "qoder-official-mine"],
    ["the reserved app name", "qoder"],
    ["a leading dot", ".hidden"],
  ])("keeps save disabled for an id with %s", async (_, key) => {
    const { onSubmit } = setup();
    await fillCustomProvider(key);
    expect(screen.getByLabelText("opencode.providerKey")).toHaveValue(key);
    // 规则说明一直在，ID 不合规时标红
    expect(screen.getByText("qoder.invalidProviderId")).toHaveClass(
      "text-destructive",
    );
    expect(saveButton()).toBeDisabled();
    fireEvent.change(screen.getByLabelText("opencode.providerKey"), {
      target: { value: "my-api" },
    });
    expect(screen.getByText("qoder.invalidProviderId")).not.toHaveClass(
      "text-destructive",
    );
    expect(saveButton()).toBeEnabled();
    expect(onSubmit).not.toHaveBeenCalled();
  });

  it("drops characters Qoder does not accept in provider ids", async () => {
    setup();
    await fillCustomProvider("my api/v2");
    expect(screen.getByLabelText("opencode.providerKey")).toHaveValue(
      "myapiv2",
    );
    expect(saveButton()).toBeEnabled();
  });

  it("flags an id that another Qoder card already uses", async () => {
    server.use(
      http.post("http://tauri.local/get_providers", () =>
        HttpResponse.json({
          "my-api": { id: "my-api", name: "Mine", settingsConfig: {} },
        }),
      ),
    );
    const { onSubmit } = setup();
    await fillCustomProvider("my-api");
    expect(
      await screen.findByText("opencode.providerKeyDuplicate"),
    ).toBeInTheDocument();
    expect(saveButton()).toBeDisabled();
    fireEvent.change(screen.getByLabelText("opencode.providerKey"), {
      target: { value: "my-api-2" },
    });
    expect(saveButton()).toBeEnabled();
    expect(onSubmit).not.toHaveBeenCalled();
  });

  it("rejects duplicate model ids and non-positive token limits", async () => {
    setup();
    const user = await fillCustomProvider("my-api");
    expect(saveButton()).toBeEnabled();
    await user.click(screen.getByRole("button", { name: "opencode.addModel" }));
    fireEvent.change(screen.getAllByLabelText("opencode.modelId")[1], {
      target: { value: "vendor/model-a" },
    });
    expect(saveButton()).toBeDisabled();
    await user.click(
      screen.getAllByRole("button", { name: "common.delete" })[1],
    );
    expect(saveButton()).toBeEnabled();
    await user.click(
      screen.getByRole("button", { name: "opencode.toggleModelDetails" }),
    );
    // 0 进不了输入框：框里留空（＝不填），保存不受影响
    fireEvent.change(
      screen.getByLabelText("providerForm.tokenLimits.contextWindow"),
      {
        target: { value: "0" },
      },
    );
    expect(
      screen.getByLabelText("providerForm.tokenLimits.contextWindow"),
    ).toHaveValue("");
    expect(saveButton()).toBeEnabled();
    fireEvent.change(
      screen.getByLabelText("providerForm.tokenLimits.contextWindow"),
      {
        target: { value: "128000" },
      },
    );
    expect(saveButton()).toBeEnabled();
  });

  it("edits an official account card through its basic fields only", async () => {
    const { onSubmit, onAccountLoginChange, onManageAuthAccounts } = setup({
      providerId: "qoder-official-abc",
      initialData: {
        name: "Qoder · Pro",
        settingsConfig: {},
        category: "official",
        meta: {
          authBinding: {
            source: "managed_account",
            authProvider: "qoder_oauth",
            accountId: "abc",
          },
        },
      },
    });
    expect(screen.getByText("qoder.officialCardManaged")).toBeInTheDocument();
    expect(
      screen.queryByLabelText("opencode.providerKey"),
    ).not.toBeInTheDocument();
    expect(screen.queryByLabelText("opencode.baseUrl")).not.toBeInTheDocument();
    expect(screen.queryByLabelText("API Key")).not.toBeInTheDocument();
    expect(
      screen.queryByLabelText("providerForm.nativeConfig.title"),
    ).not.toBeInTheDocument();
    expect(onAccountLoginChange).not.toHaveBeenCalledWith(true);
    const user = userEvent.setup();
    await user.click(
      screen.getByRole("button", { name: "qoder.manageAccounts" }),
    );
    expect(onManageAuthAccounts).toHaveBeenCalledWith("qoder_oauth");
    fireEvent.change(screen.getByLabelText("provider.name"), {
      target: { value: "Work account" },
    });
    await user.click(saveButton());
    await waitFor(() => expect(onSubmit).toHaveBeenCalledOnce());
    expect(onSubmit.mock.calls[0][0]).toMatchObject({
      name: "Work account",
      providerKey: "qoder-official-abc",
      presetCategory: "official",
      settingsConfig: "{}",
      meta: {
        authBinding: { accountId: "abc", authProvider: "qoder_oauth" },
      },
    });
  });

  it("edits a native provider while keeping its unknown settings", async () => {
    const { onSubmit } = setup({
      providerId: "native",
      initialData: {
        name: "Native provider",
        settingsConfig: structuredClone(nativeProvider),
        category: "custom",
      },
    });
    const key = screen.getByLabelText("opencode.providerKey");
    expect(key).toHaveValue("native");
    expect(key).toBeDisabled();
    expect(
      screen.getByText("opencode.providerKeyLockedHint"),
    ).toBeInTheDocument();
    expect(screen.getByLabelText("opencode.baseUrl")).toHaveValue(
      nativeProvider.baseUrl,
    );
    fireEvent.change(screen.getByLabelText("provider.name"), {
      target: { value: "Updated provider" },
    });
    const user = userEvent.setup();
    await user.click(saveButton());
    await waitFor(() => expect(onSubmit).toHaveBeenCalledOnce());
    expect(onSubmit.mock.calls[0][0].providerKey).toBe("native");
    expect(JSON.parse(onSubmit.mock.calls[0][0].settingsConfig)).toEqual({
      ...nativeProvider,
      displayName: "Updated provider",
    });
  });

  it("turns a provider that only names its model into a model row", () => {
    setup({
      providerId: "legacy",
      initialData: {
        name: "Legacy",
        settingsConfig: {
          baseUrl: "https://example.test/v1",
          apiKey: "",
          model: "solo-model",
        },
      },
    });
    expect(modelIds()).toEqual(["solo-model"]);
    expect(saveButton()).toBeEnabled();
  });

  it("updates the form fields from the settings.json editor", () => {
    setup();
    const config: QoderProvider = {
      type: "openai-compatible",
      protocol: "anthropic",
      authType: "api-key",
      baseUrl: "https://edited.test/anthropic",
      apiKey: "edited-key",
      model: "model-y",
      models: [{ model: "model-x" }, { model: "model-y" }],
    };
    fireEvent.change(nativeEditor(), {
      target: { value: JSON.stringify(config, null, 2) },
    });
    expect(screen.getByLabelText("opencode.baseUrl")).toHaveValue(
      config.baseUrl,
    );
    expect(screen.getByLabelText("API Key")).toHaveValue("edited-key");
    expect(modelIds()).toEqual(["model-x", "model-y"]);
    expect(document.getElementById("qoder-protocol")).toHaveTextContent(
      "Anthropic Messages",
    );
    expect(document.getElementById("qoder-auth-type")).toHaveTextContent(
      "API Key (x-api-key)",
    );
    // Editing a field writes back to the editor.
    fireEvent.change(screen.getByLabelText("opencode.baseUrl"), {
      target: { value: "https://other.test/v1" },
    });
    expect(JSON.parse(nativeEditor().value)).toMatchObject({
      ...config,
      baseUrl: "https://other.test/v1",
    });
  });

  it.each([
    ["broken JSON", "{", "providerForm.nativeConfig.invalid"],
    ["a JSON array", "[]", "qoder.configJsonSchema"],
  ])(
    "blocks saving %s until the settings.json is corrected",
    async (_, value, message) => {
      const { onSubmit } = setup();
      await fillCustomProvider("my-api");
      expect(saveButton()).toBeEnabled();
      const valid = nativeEditor().value;
      fireEvent.change(nativeEditor(), { target: { value } });
      expect(screen.getByRole("alert")).toHaveTextContent(message);
      expect(saveButton()).toBeDisabled();
      fireEvent.change(nativeEditor(), { target: { value: valid } });
      expect(screen.queryByRole("alert")).not.toBeInTheDocument();
      expect(saveButton()).toBeEnabled();
      expect(onSubmit).not.toHaveBeenCalled();
    },
  );

  it.each([
    { group: "vendor", name: "DeepSeek" },
    { group: "local", name: "Ollama" },
  ])(
    "fills $name from the Pi-derived $group preset",
    async ({ group, name }) => {
      const preset = qoderProviderPresets.find((entry) => entry.name === name)!;
      expect(preset).toBeDefined();
      const user = userEvent.setup();
      const { onSubmit } = setup();
      await user.click(
        screen.getByRole("button", {
          name: new RegExp(`^providerPreset\\.group\\.${group} `),
        }),
      );
      await user.click(screen.getByRole("button", { name }));
      expect(screen.getByLabelText("opencode.providerKey")).toHaveValue(
        preset.providerKey,
      );
      expect(screen.getByLabelText("provider.name")).toHaveValue(name);
      expect(screen.getByLabelText("opencode.baseUrl")).toHaveValue(
        preset.settingsConfig.baseUrl,
      );
      expect(modelIds()).toEqual(
        preset.settingsConfig.models!.map((model) => model.model),
      );
      fireEvent.change(screen.getByLabelText("API Key"), {
        target: { value: "example-key" },
      });
      await user.click(saveButton());
      await waitFor(() => expect(onSubmit).toHaveBeenCalledOnce());
      const saved = onSubmit.mock.calls[0][0];
      expect(saved).toMatchObject({
        providerKey: preset.providerKey,
        presetCategory: preset.category,
      });
      expect(JSON.parse(saved.settingsConfig)).toEqual({
        ...preset.settingsConfig,
        apiKey: "example-key",
      });
    },
  );
});
