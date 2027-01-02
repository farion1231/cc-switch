import { QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeAll, describe, expect, it, vi } from "vitest";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { KimiProviderForm } from "@/components/providers/forms/KimiProviderForm";
import { parse as parseToml } from "smol-toml";
import {
  kimiProviderPresets,
  type KimiProviderConfig,
} from "@/config/kimiProviderPresets";
import { kimiConfigToToml } from "@/components/providers/forms/helpers/kimiToml";
import type { ProviderCategory } from "@/types";
import { createTestQueryClient } from "../utils/testQueryClient";
import { server } from "../msw/server";
import { expectSaveBlocked } from "../utils/saveBlocked";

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

const config = {
  provider: {
    type: "kimi",
    base_url: "https://api.kimi.com/coding/v1",
    api_key: "",
    oauth: { storage: "file", key: "kimi-code" },
    custom_headers: { "X-Custom": "keep" },
  },
  models: {
    "kimi-code/k3": {
      provider: "managed:kimi-code",
      model: "k3",
      max_context_size: 1048576,
      capabilities: ["thinking", "tool_use"],
      overrides: { default_effort: "max" },
    },
  },
};

// 模型参数收在每行的展开区里，和 Pi、OpenCode 一样。
function expandModels() {
  for (const toggle of screen.getAllByRole("button", {
    name: "opencode.toggleModelDetails",
  }))
    fireEvent.click(toggle);
}

function setup(
  onSubmit = vi.fn(),
  category?: ProviderCategory,
  settingsConfig: Record<string, unknown> = config,
) {
  render(
    <QueryClientProvider client={createTestQueryClient()}>
      <KimiProviderForm
        appId="kimi"
        providerId="managed:kimi-code"
        initialData={{ name: "Kimi Code", settingsConfig, category }}
        submitLabel="Save"
        onSubmit={onSubmit}
        onCancel={() => {}}
      />
    </QueryClientProvider>,
  );
  return onSubmit;
}

describe("KimiProviderForm", () => {
  it("edits a Bedrock provider that signs in with AWS credentials", async () => {
    const user = userEvent.setup();
    const bedrock = {
      provider: { type: "bedrock", env: { AWS_REGION: "us-east-1" } },
      models: {
        sonnet: {
          model: "global.anthropic.claude-sonnet-5-5",
          max_context_size: 1000000,
        },
      },
    };
    const submit = setup(vi.fn(), undefined, bedrock);
    expect(screen.getByLabelText("opencode.npmPackage")).toHaveTextContent(
      "Amazon Bedrock",
    );

    // 填了又清空的地址等于没写，不能存成空字符串
    const url = screen.getByLabelText(/opencode\.baseUrl/);
    await user.type(url, "x");
    await user.clear(url);
    await user.click(screen.getByRole("button", { name: "Save" }));

    await waitFor(() => expect(submit).toHaveBeenCalledTimes(1));
    expect(JSON.parse(submit.mock.calls[0][0].settingsConfig)).toEqual({
      provider: bedrock.provider,
      models: {
        sonnet: { ...bedrock.models.sonnet, provider: "managed:kimi-code" },
      },
    });
  });

  it("opens a model without a context window and asks for it on save", async () => {
    const withoutContext = {
      ...config,
      models: { "kimi-code/k3": { model: "k3" } },
    };
    const submit = setup(vi.fn(), undefined, withoutContext);
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() =>
      expect(
        screen.getByText("providerForm.validation.contextWindowRequired"),
      ).toBeInTheDocument(),
    );
    expect(submit).not.toHaveBeenCalled();
  });

  it("shows a config it cannot read as text instead of crashing", async () => {
    const submit = setup(vi.fn(), undefined, {
      ...config,
      provider: { type: "future-protocol", api_key: "k" },
    });
    const editor = screen.getByLabelText<HTMLTextAreaElement>(
      "providerForm.nativeConfig.title",
    );
    expect(editor.value).toContain('type = "future-protocol"');
    expect(editor.value).toContain("kimi-code/k3");
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(submit).not.toHaveBeenCalled();

    // 在编辑框里改成认识的协议就能继续用
    fireEvent.change(editor, {
      target: {
        value: editor.value.replace(
          'type = "future-protocol"',
          'type = "openai"\nbase_url = "https://api.example.com/v1"',
        ),
      },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(submit).toHaveBeenCalledTimes(1));
  });

  it.each(["import", "toml"] as const)(
    "preserves native capabilities from %s without exposing audio or video controls",
    async (source) => {
      const nativeConfig = structuredClone(config);
      const model = nativeConfig.models["kimi-code/k3"];
      model.capabilities = [
        "image_in",
        "video_in",
        "audio_in",
        "image_out",
        "audio_out",
        "future_capability",
        "thinking",
        "tool_use",
      ];
      const native = {
        ...nativeConfig,
        models: {
          "kimi-code/k3": {
            ...model,
            overrides: {
              ...model.overrides,
              capabilities: [
                "video_in",
                "image_in",
                "audio_in",
                "future_override",
                "always_thinking",
              ],
            },
          },
        },
      };
      const submit = setup(
        vi.fn(),
        undefined,
        source === "import" ? native : config,
      );
      if (source === "toml") {
        fireEvent.change(
          screen.getByLabelText("providerForm.nativeConfig.title"),
          {
            target: {
              value: kimiConfigToToml(
                native as KimiProviderConfig,
                "managed:kimi-code",
              ),
            },
          },
        );
      }
      expandModels();
      expect(
        screen.getByRole("switch", { name: "kimi.capabilities.image_in" }),
      ).toBeChecked();
      expect(
        screen.queryByRole("switch", { name: "kimi.capabilities.audio_in" }),
      ).not.toBeInTheDocument();
      expect(
        screen.queryByRole("switch", { name: "kimi.capabilities.video_in" }),
      ).not.toBeInTheDocument();
      fireEvent.click(screen.getByRole("button", { name: "Save" }));
      await waitFor(() => expect(submit).toHaveBeenCalledOnce());
      const saved = JSON.parse(submit.mock.calls[0][0].settingsConfig);
      expect(saved.models["kimi-code/k3"]).toMatchObject({
        capabilities: native.models["kimi-code/k3"].capabilities,
        overrides: native.models["kimi-code/k3"].overrides,
      });
      expect(saved.provider).toEqual(config.provider);
    },
  );

  it("keeps image input configurable on models", async () => {
    const native = structuredClone(config);
    native.models["kimi-code/k3"].capabilities.push(
      "audio_in",
      "future_capability",
    );
    const submit = setup(vi.fn(), undefined, native);
    expandModels();
    fireEvent.click(
      screen.getByRole("switch", { name: "kimi.capabilities.image_in" }),
    );
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    expect(
      JSON.parse(submit.mock.calls[0][0].settingsConfig).models["kimi-code/k3"]
        .capabilities,
    ).toEqual([
      "thinking",
      "tool_use",
      "audio_in",
      "future_capability",
      "image_in",
    ]);
  });

  it.each([
    { group: "vendor", name: "Kimi" },
    { group: "thirdparty", name: "88API" },
    { group: "cloud", name: "Microsoft Foundry" },
    { group: "local", name: "Ollama" },
    { group: "local", name: "LM Studio" },
    { group: "local", name: "vLLM" },
  ])(
    "adds $name from the $group catalog using its native configuration",
    async ({ group, name }) => {
      const user = userEvent.setup();
      const submit = vi.fn();
      const selected = kimiProviderPresets.find(
        (preset) => preset.name === name,
      )!;
      render(
        <QueryClientProvider client={createTestQueryClient()}>
          <KimiProviderForm
            appId="kimi"
            submitLabel="Save"
            onSubmit={submit}
            onCancel={() => {}}
          />
        </QueryClientProvider>,
      );
      await user.click(
        screen.getByRole("button", {
          name: new RegExp(`^providerPreset\\.group\\.${group} `),
        }),
      );
      await user.click(screen.getByRole("button", { name }));
      expect(screen.getByLabelText("opencode.providerKey")).toHaveValue(
        selected.providerKey,
      );
      expect(screen.getByLabelText("opencode.baseUrl")).toHaveValue(
        selected.settingsConfig.provider.base_url,
      );
      expect(
        screen.queryByLabelText("kimi.providerCategory"),
      ).not.toBeInTheDocument();
      if (selected.category !== "local") {
        fireEvent.change(screen.getByLabelText("API Key"), {
          target: { value: "test-key" },
        });
      }
      await user.click(screen.getByRole("button", { name: "Save" }));
      await waitFor(() => expect(submit).toHaveBeenCalledOnce());
      const saved = submit.mock.calls[0][0];
      expect(saved).toMatchObject({
        presetCategory: selected.category,
        providerKey: selected.providerKey,
      });
      const settings = JSON.parse(saved.settingsConfig);
      expect(settings.provider).toMatchObject({
        ...selected.settingsConfig.provider,
        api_key: selected.category === "local" ? "local" : "test-key",
      });
      for (const [key, model] of Object.entries(
        selected.settingsConfig.models,
      )) {
        expect(settings.models[key]).toEqual({
          ...model,
          provider: selected.providerKey,
        });
      }
    },
  );

  it.each([
    "custom",
    "cn_official",
    "third_party",
    "aggregator",
    "cloud_provider",
    "local",
  ] as const)(
    "preserves the category when editing an existing %s provider",
    async (category) => {
      const user = userEvent.setup();
      const submit = setup(vi.fn(), category);
      await user.click(screen.getByRole("button", { name: "Save" }));
      await waitFor(() => expect(submit).toHaveBeenCalledOnce());
      expect(submit.mock.calls[0][0].presetCategory).toBe(category);
      expect(JSON.parse(submit.mock.calls[0][0].settingsConfig)).toEqual(
        config,
      );
    },
  );

  it("edits only the models of an official account, keeping its login", async () => {
    const submit = setup();
    expect(
      screen.getByText("kimi.oauth.connectionManaged"),
    ).toBeInTheDocument();
    expect(screen.queryByLabelText("opencode.baseUrl")).not.toBeInTheDocument();
    expect(screen.queryByLabelText("API Key")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    const saved = JSON.parse(submit.mock.calls[0][0].settingsConfig);
    expect(saved.provider).toEqual(config.provider);
    expect(saved.models).toEqual(config.models);
    expect(submit.mock.calls[0][0].providerKey).toBe("managed:kimi-code");
  });

  it("adds models from the official account's own catalog", async () => {
    const user = userEvent.setup();
    let requested: unknown;
    server.use(
      http.post("http://tauri.local/kimi_oauth_models", async ({ request }) => {
        requested = await request.json();
        return HttpResponse.json({
          "kimi-code/k3": {
            provider: "managed:kimi-code",
            model: "k3",
            max_context_size: 1048576,
          },
          "kimi-code/k3.1-pro": {
            provider: "managed:kimi-code",
            model: "k3.1-pro",
            display_name: "K3.1 Pro",
            max_context_size: 1048576,
            capabilities: ["tool_use", "thinking"],
            support_efforts: ["high", "max"],
            default_effort: "max",
          },
        });
      }),
    );
    const submit = setup();
    await user.click(
      screen.getByRole("button", { name: "providerForm.fetchModels" }),
    );
    await user.click(await screen.findByRole("checkbox", { name: "k3.1-pro" }));
    await user.click(
      screen.getByRole("button", { name: "providerForm.modelPicker.apply" }),
    );
    expect(requested).toEqual({ accountId: "managed:kimi-code" });
    await user.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    const saved = JSON.parse(submit.mock.calls[0][0].settingsConfig);
    expect(saved.models["kimi-code/k3.1-pro"]).toEqual({
      provider: "managed:kimi-code",
      model: "k3.1-pro",
      display_name: "K3.1 Pro",
      max_context_size: 1048576,
      capabilities: ["tool_use", "thinking"],
      support_efforts: ["high", "max"],
      default_effort: "max",
    });
    expect(saved.models["kimi-code/k3"]).toEqual(config.models["kimi-code/k3"]);
  });

  it("shows request headers inline like Pi", () => {
    const { oauth: _oauth, ...apiKeyProvider } = config.provider;
    setup(vi.fn(), undefined, {
      ...config,
      provider: { ...apiKeyProvider, type: "openai", api_key: "sk-test" },
    });
    expect(screen.getByDisplayValue("X-Custom")).toBeInTheDocument();
    expect(
      screen.queryByRole("button", {
        name: "providerForm.advancedOptionsToggle",
      }),
    ).not.toBeInTheDocument();
  });

  it("keeps provider key composition local until the IME commits", () => {
    render(
      <QueryClientProvider client={createTestQueryClient()}>
        <KimiProviderForm
          appId="kimi"
          submitLabel="Save"
          onSubmit={vi.fn()}
          onCancel={() => {}}
        />
      </QueryClientProvider>,
    );
    const key = screen.getByLabelText("opencode.providerKey");

    fireEvent.compositionStart(key);
    fireEvent.change(key, { target: { value: "Te好st" } });
    // The IME still owns the marked text; normalizing it here would replace the
    // composition range and duplicate the typed letters.
    expect(key).toHaveValue("Te好st");

    fireEvent.compositionEnd(key, { data: "Te好st" });
    expect(key).toHaveValue("test");
  });

  it("flags a preset whose provider key collides with an existing card", async () => {
    const user = userEvent.setup();
    const selected = kimiProviderPresets.find(
      (preset) => preset.name === "Kimi",
    )!;
    server.use(
      http.post("http://tauri.local/get_providers", () =>
        HttpResponse.json({
          [selected.providerKey]: {
            id: selected.providerKey,
            name: "Kimi",
            settingsConfig: {},
          },
        }),
      ),
    );
    render(
      <QueryClientProvider client={createTestQueryClient()}>
        <KimiProviderForm
          appId="kimi"
          submitLabel="Save"
          onSubmit={vi.fn()}
          onCancel={() => {}}
        />
      </QueryClientProvider>,
    );
    await user.click(
      screen.getByRole("button", { name: /^providerPreset\.group\.vendor / }),
    );
    await user.click(screen.getByRole("button", { name: "Kimi" }));
    expect(
      await screen.findByText("opencode.providerKeyDuplicate"),
    ).toBeInTheDocument();
    expect(screen.getByLabelText("opencode.providerKey")).toHaveValue(
      selected.providerKey,
    );
  });

  it("shows this provider's tables in config.toml layout", () => {
    setup();
    const text = (
      screen.getByLabelText(
        "providerForm.nativeConfig.title",
      ) as HTMLTextAreaElement
    ).value;
    expect(text).toContain('[providers."managed:kimi-code"]');
    expect(text).toContain('[models."kimi-code/k3"]');
    expect(parseToml(text)).toEqual({
      providers: { "managed:kimi-code": config.provider },
      models: config.models,
    });
  });

  it.each([
    ["broken syntax", "[providers", "providerForm.nativeConfig.invalid"],
    [
      "another provider's table",
      '[providers.other]\ntype = "openai"\n',
      "kimi.configTomlScope",
    ],
    [
      "a global setting",
      `default_model = "kimi-code/k3"\n${kimiConfigToToml(config as KimiProviderConfig, "managed:kimi-code")}`,
      "kimi.configTomlScope",
    ],
    [
      "a context size that is not a number",
      '[providers."managed:kimi-code"]\ntype = "kimi"\n\n[models.x]\nmodel = "k3"\nmax_context_size = "big"\n',
      "kimi.configTomlSchema",
    ],
  ])("blocks %s until the TOML is corrected", async (_, value, message) => {
    const submit = setup();
    const editor = screen.getByLabelText("providerForm.nativeConfig.title");
    fireEvent.change(editor, { target: { value } });
    expect(screen.getByText(message)).toBeInTheDocument();
    await expectSaveBlocked(
      screen.getByRole("button", { name: "Save" }),
      submit,
      "kimi-settings-config",
    );
    fireEvent.change(editor, {
      target: {
        value: kimiConfigToToml(
          config as KimiProviderConfig,
          "managed:kimi-code",
        ),
      },
    });
    expect(screen.queryByText(message)).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
  });

  it("requires at least one model with a positive context length", async () => {
    const submit = setup();
    const save = screen.getByRole("button", { name: "Save" });
    expandModels();
    fireEvent.change(
      screen.getByLabelText("providerForm.tokenLimits.contextWindow"),
      {
        target: { value: "0" },
      },
    );
    await expectSaveBlocked(
      save,
      submit,
      "kimi-context-kimi-code/k3",
      "providerForm.validation.contextWindowRequired",
    );
    // 收起来以后点保存，会重新展开再跳过去
    expandModels();
    await expectSaveBlocked(
      save,
      submit,
      "kimi-context-kimi-code/k3",
      "providerForm.validation.contextWindowRequired",
    );
    fireEvent.change(
      screen.getByLabelText("providerForm.tokenLimits.contextWindow"),
      {
        target: { value: "262144" },
      },
    );
    expect(
      screen.queryByText("providerForm.validation.contextWindowRequired"),
    ).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "common.delete" }));
    await expectSaveBlocked(
      save,
      submit,
      "kimi-add-model",
      "opencode.modelsRequired",
    );
  });

  it("shows missing fields only after a save click and focuses the first one", async () => {
    const submit = vi.fn();
    render(
      <QueryClientProvider client={createTestQueryClient()}>
        <KimiProviderForm
          appId="kimi"
          submitLabel="Save"
          onSubmit={submit}
          onCancel={() => {}}
        />
      </QueryClientProvider>,
    );
    const save = screen.getByRole("button", { name: "Save" });
    const missing = [
      "opencode.providerKeyRequired",
      "providerForm.fillSupplierName",
      "providerForm.validation.apiKeyRequired",
      "providerForm.validation.urlRequired",
      "opencode.modelsRequired",
    ];
    for (const message of missing)
      expect(screen.queryByText(message)).not.toBeInTheDocument();
    await expectSaveBlocked(
      save,
      submit,
      "kimi-provider-key",
      "opencode.providerKeyRequired",
    );
    // 一次把所有没填的都标出来
    for (const message of missing)
      expect(screen.getByText(message)).toBeInTheDocument();

    // 补好一处，红字就地消失，再点跳到下一处
    fireEvent.change(document.getElementById("kimi-provider-key")!, {
      target: { value: "mine" },
    });
    expect(
      screen.queryByText("opencode.providerKeyRequired"),
    ).not.toBeInTheDocument();
    await expectSaveBlocked(
      save,
      submit,
      "name",
      "providerForm.fillSupplierName",
    );

    // 换个预设等于重新填，之前的红字不带过去
    fireEvent.click(
      screen.getByRole("button", { name: kimiProviderPresets[0].name }),
    );
    expect(
      screen.queryByText("providerForm.validation.apiKeyRequired"),
    ).not.toBeInTheDocument();
  });

  it("adds fetched models and fills their window and capabilities from models.dev", async () => {
    const user = userEvent.setup();
    let fetchRequest: Record<string, unknown> | undefined;
    server.use(
      http.post(
        "http://tauri.local/fetch_models_for_config",
        async ({ request }) => {
          fetchRequest = (await request.json()) as Record<string, unknown>;
          return HttpResponse.json([
            { id: "model-x", ownedBy: "example" },
            { id: "model-y", ownedBy: "example" },
          ]);
        },
      ),
      http.post("http://tauri.local/fetch_models_dev", () =>
        HttpResponse.json(
          JSON.stringify({
            example: {
              api: "https://api.example.com/v1",
              models: {
                "model-x": {
                  limit: { context: 123456 },
                  reasoning: true,
                  modalities: { input: ["text", "image"], output: ["text"] },
                },
              },
            },
          }),
        ),
      ),
    );
    const submit = vi.fn();
    render(
      <QueryClientProvider client={createTestQueryClient()}>
        <KimiProviderForm
          appId="kimi"
          submitLabel="Save"
          onSubmit={submit}
          onCancel={() => {}}
        />
      </QueryClientProvider>,
    );
    fireEvent.change(screen.getByLabelText("opencode.providerKey"), {
      target: { value: "acme" },
    });
    fireEvent.change(screen.getByLabelText("opencode.baseUrl"), {
      target: { value: "https://api.example.com/v1" },
    });
    fireEvent.change(screen.getByLabelText("API Key"), {
      target: { value: "sk-test" },
    });
    fireEvent.change(screen.getByLabelText("provider.name"), {
      target: { value: "Acme" },
    });

    await user.click(
      screen.getByRole("button", { name: "providerForm.fetchModels" }),
    );
    await user.click(await screen.findByRole("checkbox", { name: "model-x" }));
    await user.click(await screen.findByRole("checkbox", { name: "model-y" }));
    await user.click(
      screen.getByRole("button", { name: "providerForm.modelPicker.apply" }),
    );

    expect(fetchRequest).toMatchObject({
      baseUrl: "https://api.example.com/v1",
      apiKey: "sk-test",
    });
    await waitFor(() =>
      expect(
        (
          parseToml(
            (
              screen.getByLabelText(
                "providerForm.nativeConfig.title",
              ) as HTMLTextAreaElement
            ).value,
          ) as { models: Record<string, { max_context_size: number }> }
        ).models["acme/model-x"].max_context_size,
      ).toBe(123456),
    );
    await user.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    const saved = JSON.parse(submit.mock.calls[0][0].settingsConfig);
    expect(saved.models).toEqual({
      "acme/model-x": {
        provider: "acme",
        model: "model-x",
        max_context_size: 123456,
        capabilities: ["tool_use", "image_in", "thinking"],
      },
      // models.dev 没有这款：保留占位窗口，用户自己核对。
      "acme/model-y": {
        provider: "acme",
        model: "model-y",
        max_context_size: 262144,
        capabilities: ["tool_use"],
      },
    });
  });

  it("uses the Anthropic auth header when fetching models for Anthropic providers", async () => {
    const user = userEvent.setup();
    let fetchRequest: Record<string, unknown> | undefined;
    server.use(
      http.post(
        "http://tauri.local/fetch_models_for_config",
        async ({ request }) => {
          fetchRequest = (await request.json()) as Record<string, unknown>;
          return HttpResponse.json([]);
        },
      ),
    );
    setup(vi.fn(), undefined, {
      ...config,
      provider: {
        type: "anthropic",
        base_url: "https://api.example.com",
        api_key: "sk-test",
      },
    });
    await user.click(
      screen.getByRole("button", { name: "providerForm.fetchModels" }),
    );
    await waitFor(() =>
      expect(fetchRequest).toMatchObject({ apiFormat: "anthropic-messages" }),
    );
  });

  it("leaves the key of a model registry provider to Kimi Code", async () => {
    const user = userEvent.setup();
    const fromRegistry = {
      provider: {
        type: "openai",
        base_url: "https://acme.example.com/v1",
        registry: "corp",
      },
      models: { "acme/m": { model: "m", max_context_size: 1000 } },
    };
    const submit = setup(vi.fn(), undefined, fromRegistry);
    expect(screen.getByText("kimi.registryManaged")).toBeInTheDocument();
    expect(document.getElementById("kimi-api-key")).toBeNull();
    // 刷新目录会删掉手加的模型
    expect(document.getElementById("kimi-add-model")).toBeNull();

    await user.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(submit).toHaveBeenCalledTimes(1));
    expect(JSON.parse(submit.mock.calls[0][0].settingsConfig).provider).toEqual(
      fromRegistry.provider,
    );
  });
});
