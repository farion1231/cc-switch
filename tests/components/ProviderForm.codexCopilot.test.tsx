import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { http, HttpResponse } from "msw";
import {
  afterAll,
  beforeAll,
  beforeEach,
  describe,
  expect,
  it,
  vi,
} from "vitest";
import {
  ProviderForm,
  type ProviderFormProps,
  type ProviderFormValues,
} from "@/components/providers/forms/ProviderForm";
import { codexProviderPresets } from "@/config/codexProviderPresets";
import type { CodexCopilotApiFormat, ProviderMeta } from "@/types";
import { server } from "../msw/server";
import { createTestQueryClient } from "../utils/testQueryClient";

const copilotAuthState = vi.hoisted(() => ({
  isAuthenticated: true,
  isStatusSuccess: true,
  isStatusError: false,
}));
const toastError = vi.hoisted(() => vi.fn());
const copilotModelsState = vi.hoisted(() => ({
  models: [] as Array<Record<string, unknown>>,
  autoRoutingSupported: false,
}));

vi.mock("@/lib/api/copilot", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/api/copilot")>();
  return {
    ...actual,
    copilotGetModels: vi.fn(async () => ({
      models: copilotModelsState.models,
      autoRoutingSupported: copilotModelsState.autoRoutingSupported,
    })),
    copilotGetModelsForAccount: vi.fn(async () => ({
      models: copilotModelsState.models,
      autoRoutingSupported: copilotModelsState.autoRoutingSupported,
    })),
  };
});

vi.mock("sonner", () => ({
  toast: { error: toastError, success: vi.fn() },
}));

vi.mock("@/components/providers/forms/CopilotAuthSection", () => ({
  CopilotAuthSection: ({
    selectedAccountId,
    onAccountSelect,
  }: {
    selectedAccountId?: string | null;
    onAccountSelect?: (accountId: string | null) => void;
  }) => (
    <>
      <output data-testid="selected-copilot-account">
        {selectedAccountId ?? "default"}
      </output>
      <button
        type="button"
        onClick={() => onAccountSelect?.("copilot-account")}
      >
        select-copilot-account
      </button>
    </>
  ),
}));
vi.mock("@/components/JsonEditor", () => ({
  default: ({
    value,
    onChange,
  }: {
    value: string;
    onChange: (value: string) => void;
  }) => (
    <textarea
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
      ...copilotAuthState,
      defaultAccountId: "copilot-account",
      accounts: [
        {
          id: "copilot-account",
          login: "copilot-user",
          is_default: true,
        },
        {
          id: "copilot-secondary",
          login: "copilot-secondary-user",
          is_default: false,
        },
      ],
    }),
    useCodexOauth: () => ({ isAuthenticated: false, accounts: [] }),
    useXaiOauth: () => ({ isAuthenticated: false, accounts: [] }),
  };
});

function getCopilotPreset() {
  const preset = codexProviderPresets.find(
    (item) => item.providerType === "github_copilot",
  );
  if (!preset) throw new Error("Missing Codex Copilot preset");
  return preset;
}

interface DraftProjectionRequest {
  app: string;
  settingsConfig: { auth: Record<string, unknown>; config: string };
  category?: string;
  providerId?: string;
  meta?: ProviderMeta;
}

function captureDraftProjections(liveToml = "") {
  const requests: DraftProjectionRequest[] = [];
  server.use(
    http.post(
      "http://tauri.local/get_provider_editor_view",
      async ({ request }) => {
        const body = (await request.json()) as DraftProjectionRequest;
        requests.push(body);
        return HttpResponse.json({
          settings: {
            ...body.settingsConfig,
            config: `${body.settingsConfig.config}${liveToml}`,
          },
          inactive: [],
        });
      },
    ),
  );
  return requests;
}

function renderForm(
  meta?: ProviderMeta,
  onEditorBaseChange?: ProviderFormProps["onEditorBaseChange"],
) {
  const onSubmit = vi.fn<(values: ProviderFormValues) => void>();
  const preset = getCopilotPreset();
  render(
    <QueryClientProvider client={createTestQueryClient()}>
      <ProviderForm
        appId="codex"
        submitLabel="save"
        onSubmit={onSubmit}
        onCancel={vi.fn()}
        onEditorBaseChange={onEditorBaseChange}
        initialData={
          meta
            ? {
                name: "GitHub Copilot",
                category: "third_party",
                settingsConfig: { auth: {}, config: preset.config },
                meta,
              }
            : undefined
        }
      />
    </QueryClientProvider>,
  );
  if (!meta) {
    fireEvent.click(screen.getByRole("button", { name: /GitHub Copilot/ }));
  }
  return onSubmit;
}

function formatControl() {
  return screen.getByRole("combobox", { name: "上游格式" });
}

const formatLabels = {
  auto: "codexConfig.upstreamFormatAuto",
  openai_chat: "Chat Completions（需转换）",
  openai_responses: "codexConfig.upstreamFormatCopilotResponses",
};

async function selectFormat(format: CodexCopilotApiFormat) {
  fireEvent.keyDown(formatControl(), { key: "ArrowDown" });
  fireEvent.click(
    await screen.findByRole("option", { name: formatLabels[format] }),
  );
}

describe("Codex Copilot provider form", () => {
  beforeEach(() => {
    copilotAuthState.isAuthenticated = true;
    copilotAuthState.isStatusSuccess = true;
    copilotAuthState.isStatusError = false;
    toastError.mockReset();
    copilotModelsState.models = [];
    copilotModelsState.autoRoutingSupported = false;
  });

  const scrollIntoViewDescriptor = Object.getOwnPropertyDescriptor(
    HTMLElement.prototype,
    "scrollIntoView",
  );
  beforeAll(() => {
    Object.defineProperty(HTMLElement.prototype, "scrollIntoView", {
      configurable: true,
      value: vi.fn(),
    });
  });
  afterAll(() => {
    if (scrollIntoViewDescriptor) {
      Object.defineProperty(
        HTMLElement.prototype,
        "scrollIntoView",
        scrollIntoViewDescriptor,
      );
    } else {
      Reflect.deleteProperty(HTMLElement.prototype, "scrollIntoView");
    }
  });

  it("defaults to GPT-6 Astra and shows all five preset model mappings", () => {
    renderForm();
    // 有模型列表时第一行就是默认模型，没有单独的默认模型框。
    expect(screen.getAllByDisplayValue("gpt-6-astra")).toHaveLength(1);
    expect(document.getElementById("codexDefaultModel")).toBeNull();
    for (const model of [
      "gpt-5.6-sol",
      "gpt-5.6-terra",
      "gpt-5.6-luna",
      "gpt-5.5",
    ]) {
      expect(screen.getByDisplayValue(model)).toBeVisible();
    }
    expect(screen.getAllByDisplayValue("272000")).toHaveLength(4);
    expect(screen.getByDisplayValue("200000")).toBeVisible();
    expect(formatControl()).toHaveTextContent(formatLabels.auto);
    expect(screen.getByText("模型列表")).toBeVisible();
  });

  it.each<CodexCopilotApiFormat>(["auto", "openai_chat", "openai_responses"])(
    "persists %s without changing the Codex client wire protocol",
    async (format) => {
      const onSubmit = renderForm();
      await selectFormat(format);
      expect(screen.getByText("模型列表")).toBeVisible();
      fireEvent.click(screen.getByRole("button", { name: "save" }));
      await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
      const saved = onSubmit.mock.calls[0][0];
      expect(saved.meta?.codexCopilotApiFormat).toBe(
        format === "auto" ? undefined : format,
      );
      expect(JSON.parse(saved.settingsConfig).config).toContain(
        'wire_api = "responses"',
      );
      expect(JSON.parse(saved.settingsConfig).modelCatalog.models).toEqual(
        getCopilotPreset().modelCatalog,
      );
    },
  );

  it("preserves account, protocol and model edits when saving a live-projected Copilot draft", async () => {
    const liveToml = '\n[ui]\ntheme = "dark"\n';
    const requests = captureDraftProjections(liveToml);
    const onEditorBaseChange = vi.fn();
    const onSubmit = renderForm(undefined, onEditorBaseChange);
    const preset = getCopilotPreset();
    const draft = { auth: preset.auth, config: preset.config };
    const base = { ...draft, config: `${preset.config}${liveToml}` };
    await waitFor(() =>
      expect(onEditorBaseChange).toHaveBeenLastCalledWith(base, draft),
    );
    expect(requests.at(-1)).toEqual({
      app: "codex",
      settingsConfig: draft,
      category: preset.category,
      meta: { providerType: "github_copilot" },
    });
    await waitFor(() =>
      expect(
        screen
          .getAllByTestId("json-editor")
          .map((node) => (node as HTMLTextAreaElement).value),
      ).toContain(base.config),
    );

    fireEvent.click(
      screen.getByRole("button", { name: "select-copilot-account" }),
    );
    await selectFormat("openai_responses");
    fireEvent.change(screen.getByDisplayValue("gpt-5.6-sol"), {
      target: { value: "custom-copilot-model" },
    });
    fireEvent.change(screen.getAllByDisplayValue("272000")[0], {
      target: { value: "524288" },
    });
    fireEvent.click(screen.getByRole("button", { name: "save" }));

    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    const saved = onSubmit.mock.calls[0][0];
    expect(saved.meta).toEqual(
      expect.objectContaining({
        providerType: "github_copilot",
        authBinding: {
          source: "managed_account",
          authProvider: "github_copilot",
          accountId: "copilot-account",
        },
        githubAccountId: "copilot-account",
        codexCopilotApiFormat: "openai_responses",
      }),
    );
    const settings = JSON.parse(saved.settingsConfig);
    expect(settings.auth).toEqual({});
    expect(settings.config).toContain(liveToml);
    expect(settings.config).toContain('model = "gpt-6-astra"');
    expect(settings.config).toContain('wire_api = "responses"');
    expect(settings.modelCatalog.models).toEqual(
      preset.modelCatalog?.map((model) =>
        model.model === "gpt-6-astra"
          ? { ...model, contextWindow: 524288 }
          : model.model === "gpt-5.6-sol"
            ? { ...model, model: "custom-copilot-model" }
            : model,
      ),
    );
    expect(onEditorBaseChange).toHaveBeenLastCalledWith(base, draft);
    expect(
      screen.queryByText("providerForm.softValidation.saveAnyway"),
    ).not.toBeInTheDocument();
  });

  it("projects each preset with its own identity instead of stale Copilot metadata", async () => {
    const requests = captureDraftProjections();
    const onEditorBaseChange = vi.fn();
    renderForm(undefined, onEditorBaseChange);
    const copilot = getCopilotPreset();
    const otherPreset = codexProviderPresets.find(
      (preset) => preset.name === "DeepSeek",
    );
    if (!otherPreset) throw new Error("Missing DeepSeek preset");

    const waitForPreset = async (preset: typeof copilot) => {
      const draft = { auth: preset.auth, config: preset.config };
      await waitFor(() =>
        expect(onEditorBaseChange).toHaveBeenLastCalledWith(draft, draft),
      );
    };
    await waitForPreset(copilot);
    expect(requests.at(-1)?.meta).toEqual({
      providerType: "github_copilot",
    });
    await selectFormat("openai_responses");

    fireEvent.click(screen.getByRole("button", { name: /DeepSeek/ }));
    await waitForPreset(otherPreset);
    expect(requests.at(-1)).not.toHaveProperty("meta");
    expect(requests.at(-1)).not.toHaveProperty("providerId");

    fireEvent.click(screen.getByRole("button", { name: /GitHub Copilot/ }));
    await waitForPreset(copilot);
    expect(formatControl()).toHaveTextContent(formatLabels.auto);
    expect(requests.at(-1)?.meta).toEqual({
      providerType: "github_copilot",
    });

    const previousRequests = requests.length;
    fireEvent.click(
      screen.getByRole("button", { name: "providerPreset.custom" }),
    );
    await waitFor(() => {
      expect(requests.length).toBeGreaterThan(previousRequests);
      expect(onEditorBaseChange.mock.lastCall?.[0]).not.toBeNull();
    });
    expect(requests.at(-1)).not.toHaveProperty("meta");
    expect(requests.at(-1)).not.toHaveProperty("providerId");
  });

  it.each<{ name: string; meta: ProviderMeta; accountId: string | null }>([
    {
      name: "a non-default managed account",
      meta: {
        authBinding: {
          source: "managed_account",
          authProvider: "github_copilot",
          accountId: "copilot-secondary",
        },
      },
      accountId: "copilot-secondary",
    },
    {
      name: "a legacy GitHub account binding",
      meta: { githubAccountId: "copilot-secondary" },
      accountId: "copilot-secondary",
    },
    {
      name: "a managed binding ahead of a conflicting legacy account",
      meta: {
        authBinding: {
          source: "managed_account",
          authProvider: "github_copilot",
          accountId: "copilot-secondary",
        },
        githubAccountId: "copilot-account",
      },
      accountId: "copilot-secondary",
    },
    {
      name: "an explicit default binding ahead of a stale legacy account",
      meta: {
        authBinding: {
          source: "managed_account",
          authProvider: "github_copilot",
        },
        githubAccountId: "copilot-secondary",
      },
      accountId: null,
    },
  ])("preserves $name when editing and saving", async ({ meta, accountId }) => {
    const onSubmit = renderForm({
      ...meta,
      providerType: "github_copilot",
      apiFormat: "openai_responses",
      codexCopilotApiFormat: "openai_responses",
    });
    expect(screen.getByTestId("selected-copilot-account")).toHaveTextContent(
      accountId ?? "default",
    );
    // 没有模型列表的卡才有默认模型框（「?」按钮也叫默认模型）。
    fireEvent.change(screen.getByRole("textbox", { name: "默认模型" }), {
      target: { value: "gpt-5.6-luna" },
    });
    fireEvent.click(screen.getByRole("button", { name: "save" }));

    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    const saved = onSubmit.mock.calls[0][0];
    expect(saved.meta?.authBinding).toEqual({
      source: "managed_account",
      authProvider: "github_copilot",
      ...(accountId ? { accountId } : {}),
    });
    expect(saved.meta?.githubAccountId).toBe(accountId ?? undefined);
    expect(saved.meta?.providerType).toBe("github_copilot");
    expect(saved.meta?.codexCopilotApiFormat).toBe("openai_responses");
    const settings = JSON.parse(saved.settingsConfig);
    expect(settings.auth).toEqual({});
    expect(settings.config).toContain('wire_api = "responses"');
    expect(settings.config).toContain('model = "gpt-5.6-luna"');
  });

  it.each([
    {
      name: "loading",
      isStatusError: false,
      message: "正在加载 GitHub Copilot 账号状态，请稍后再试。",
    },
    {
      name: "failed",
      isStatusError: true,
      message: "无法加载 GitHub Copilot 账号状态，请重试。",
    },
  ])("blocks saving while account status is $name", async (status) => {
    copilotAuthState.isStatusSuccess = false;
    copilotAuthState.isStatusError = status.isStatusError;
    const onSubmit = renderForm({
      providerType: "github_copilot",
      githubAccountId: "copilot-secondary",
    });
    fireEvent.click(screen.getByRole("button", { name: "save" }));

    await waitFor(() =>
      expect(toastError).toHaveBeenCalledWith(status.message),
    );
    expect(onSubmit).not.toHaveBeenCalled();
    expect(screen.getByTestId("selected-copilot-account")).toHaveTextContent(
      "copilot-secondary",
    );
  });

  // The mocked section retains the ID so this exercises only the form's guard,
  // not the real account selector's cleanup when an account disappears.
  it("blocks submission while the form still holds an unavailable account ID", async () => {
    const onSubmit = renderForm({
      providerType: "github_copilot",
      authBinding: {
        source: "managed_account",
        authProvider: "github_copilot",
        accountId: "copilot-deleted",
      },
    });
    fireEvent.click(screen.getByRole("button", { name: "save" }));

    await waitFor(() =>
      expect(toastError).toHaveBeenCalledWith(
        "已绑定账号不存在，请重新选择账号",
      ),
    );
    expect(onSubmit).not.toHaveBeenCalled();
  });

  it("keeps legacy cards automatic and shows mapping even with an empty catalog", () => {
    renderForm({ providerType: "github_copilot", apiFormat: "openai_chat" });
    expect(formatControl()).toHaveTextContent(formatLabels.auto);
    expect(screen.getByText("模型列表")).toBeVisible();
  });

  it("repairs an enabled reasoning effort configuration whose parameter is none", async () => {
    const onSubmit = renderForm({
      providerType: "github_copilot",
      apiFormat: "openai_chat",
      codexCopilotApiFormat: "openai_chat",
      codexChatReasoning: {
        supportsThinking: true,
        supportsEffort: true,
        thinkingParam: "none",
        effortParam: "none",
        effortValueMode: "passthrough",
        outputFormat: "auto",
      },
    });

    fireEvent.click(screen.getByRole("button", { name: "save" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));

    expect(onSubmit.mock.calls[0][0].meta?.codexChatReasoning).toEqual({
      supportsThinking: true,
      supportsEffort: true,
      thinkingParam: "none",
      effortParam: "reasoning_effort",
      effortValueMode: "passthrough",
      outputFormat: "auto",
    });
  });

  it("does not offer preset switching while editing an existing Copilot card", () => {
    renderForm({ providerType: "github_copilot", apiFormat: "openai_chat" });
    expect(
      screen.queryByRole("button", { name: /DeepSeek/ }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: /providerPreset.custom/ }),
    ).not.toBeInTheDocument();
    expect(screen.queryByText("providerPreset.label")).not.toBeInTheDocument();
  });

  it("keeps a self-hosted copilot-api URL as an ordinary Codex provider", async () => {
    copilotAuthState.isAuthenticated = false;
    const onSubmit = vi.fn<(values: ProviderFormValues) => void>();
    const config = `model_provider = "custom"
model = "self-hosted-model"

[model_providers.custom]
name = "Self-hosted"
base_url = "https://copilot-api.example.com"
wire_api = "responses"
requires_openai_auth = true`;
    render(
      <QueryClientProvider client={createTestQueryClient()}>
        <ProviderForm
          appId="codex"
          providerId="self-hosted"
          submitLabel="save"
          onSubmit={onSubmit}
          onCancel={vi.fn()}
          initialData={{
            name: "Self-hosted Codex",
            category: "third_party",
            settingsConfig: {
              auth: { OPENAI_API_KEY: "sk-self-hosted" },
              config,
            },
          }}
        />
      </QueryClientProvider>,
    );

    expect(screen.getByDisplayValue("sk-self-hosted")).toBeVisible();
    expect(
      screen.getByDisplayValue("https://copilot-api.example.com"),
    ).toBeVisible();
    expect(
      screen.queryByTestId("selected-copilot-account"),
    ).not.toBeInTheDocument();

    // 普通 Responses 卡的高级区默认折叠，上游格式在里面。
    fireEvent.click(screen.getByRole("button", { name: /高级选项/ }));
    await selectFormat("openai_chat");
    fireEvent.click(screen.getByRole("button", { name: "save" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));

    const saved = onSubmit.mock.calls[0][0];
    expect(saved.meta?.providerType).toBeUndefined();
    expect(saved.meta?.authBinding).toBeUndefined();
    expect(saved.meta?.githubAccountId).toBeUndefined();
    expect(saved.meta?.apiFormat).toBe("openai_chat");
    expect(JSON.parse(saved.settingsConfig).auth).toEqual({
      OPENAI_API_KEY: "sk-self-hosted",
    });
  });

  it("loads a saved explicit protocol and can return it to automatic", async () => {
    const onSubmit = renderForm({
      providerType: "github_copilot",
      apiFormat: "openai_responses",
      codexCopilotApiFormat: "openai_responses",
    });
    expect(formatControl()).toHaveTextContent(formatLabels.openai_responses);
    await selectFormat("auto");
    fireEvent.click(screen.getByRole("button", { name: "save" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    expect(
      onSubmit.mock.calls[0][0].meta?.codexCopilotApiFormat,
    ).toBeUndefined();
  });

  it("excludes Messages only for Copilot and resets the override on preset changes", async () => {
    renderForm();
    fireEvent.keyDown(formatControl(), { key: "ArrowDown" });
    expect(await screen.findAllByRole("option")).toHaveLength(3);
    expect(
      screen.queryByRole("option", { name: /Anthropic Messages/ }),
    ).not.toBeInTheDocument();
    fireEvent.click(
      screen.getByRole("option", { name: formatLabels.openai_chat }),
    );
    fireEvent.click(screen.getByRole("button", { name: /DeepSeek/ }));
    expect(formatControl()).toHaveTextContent("Responses（原生）");
    expect(screen.getByText("模型列表")).toBeVisible();
    fireEvent.keyDown(formatControl(), { key: "ArrowDown" });
    expect(
      await screen.findByRole("option", { name: /Anthropic Messages/ }),
    ).toBeInTheDocument();
    fireEvent.click(screen.getByRole("option", { name: "Responses（原生）" }));
    fireEvent.click(screen.getByRole("button", { name: /GitHub Copilot/ }));
    expect(formatControl()).toHaveTextContent(formatLabels.auto);
    expect(screen.getByText("模型列表")).toBeVisible();
  });

  it("setting the first catalog row to the virtual model makes it the default model and saves without strategy meta", async () => {
    const onSubmit = renderForm();
    fireEvent.change(screen.getByDisplayValue("gpt-6-astra"), {
      target: { value: "copilot-fusion-auto" },
    });

    // 虚拟模型不在列表里：默认模型输入框出现，用户随时能从这里改回具体模型。
    expect(screen.getByPlaceholderText("例如: gpt-6.2-sol")).toHaveDisplayValue(
      "copilot-fusion-auto",
    );
    // 「不在列表」提示不出现：能力标记会让发布目录带上虚拟项。
    expect(screen.queryByText(/不在列表里/)).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "save" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));

    const saved = onSubmit.mock.calls[0][0];
    expect(
      Object.keys((saved.meta ?? {}) as Record<string, unknown>),
    ).not.toContain("copilotModelSelection");
    const parsedConfig = JSON.parse(saved.settingsConfig);
    expect(parsedConfig.config).toContain('model = "copilot-fusion-auto"');
    expect(parsedConfig.modelCatalog.models[0].model).toBe(
      "copilot-fusion-auto",
    );
  });

  it("switching the default model from the virtual model to a concrete slug saves that slug", async () => {
    const onSubmit = renderForm();
    fireEvent.change(screen.getByDisplayValue("gpt-6-astra"), {
      target: { value: "copilot-fusion-auto" },
    });

    const defaultModelInput = screen.getByPlaceholderText("例如: gpt-6.2-sol");
    fireEvent.change(defaultModelInput, { target: { value: "gpt-5.5" } });

    fireEvent.click(screen.getByRole("button", { name: "save" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    const parsedConfig = JSON.parse(onSubmit.mock.calls[0][0].settingsConfig);
    expect(parsedConfig.config).toContain('model = "gpt-5.5"');
    expect(parsedConfig.config).not.toContain('model = "copilot-fusion-auto"');
  });

  it("fetch-models does not rewrite a virtual default model", async () => {
    copilotModelsState.models = [
      {
        id: "gpt-6-astra",
        supported_endpoints: ["/responses", "/chat/completions"],
      },
    ];
    renderForm();
    fireEvent.change(screen.getByDisplayValue("gpt-6-astra"), {
      target: { value: "copilot-fusion-auto" },
    });

    // FetchedModelPicker 的 t() 不带 defaultValue：按钮文本是原始 i18n key。
    const names = [...document.querySelectorAll("button")].map(
      (b) => b.textContent ?? "",
    );
    const target = names.find((n) => n.includes("providerForm.fetchModels"));
    if (!target) {
      throw new Error(`fetch button missing: ${JSON.stringify(names)}`);
    }
    fireEvent.click(screen.getByRole("button", { name: target }));
    await waitFor(() =>
      expect(
        screen.getByRole("button", {
          name: /providerForm.fetchModels|providerForm.modelPicker.title/,
        }),
      ).toBeEnabled(),
    );

    // 刷新列表不能把默认模型自动改写成具体 slug——那会静默换掉用户的选择。
    expect(screen.getByPlaceholderText("例如: gpt-6.2-sol")).toHaveDisplayValue(
      "copilot-fusion-auto",
    );
  });

  it("fetch-models does not rewrite a [1M]-marked virtual default model", async () => {
    copilotModelsState.models = [
      {
        id: "gpt-6-astra",
        supported_endpoints: ["/responses", "/chat/completions"],
      },
    ];
    renderForm();
    fireEvent.change(screen.getByDisplayValue("gpt-6-astra"), {
      target: { value: "copilot-fusion-auto[1M]" },
    });

    // FetchedModelPicker 的 t() 不带 defaultValue：按钮文本是原始 i18n key。
    const names = [...document.querySelectorAll("button")].map(
      (b) => b.textContent ?? "",
    );
    const target = names.find((n) => n.includes("providerForm.fetchModels"));
    if (!target) {
      throw new Error(`fetch button missing: ${JSON.stringify(names)}`);
    }
    fireEvent.click(screen.getByRole("button", { name: target }));
    await waitFor(() =>
      expect(
        screen.getByRole("button", {
          name: /providerForm.fetchModels|providerForm.modelPicker.title/,
        }),
      ).toBeEnabled(),
    );

    // 带标记的写法与干净 id 算同一个虚拟模型，同样不能被改写。
    expect(screen.getByPlaceholderText("例如: gpt-6.2-sol")).toHaveDisplayValue(
      "copilot-fusion-auto[1M]",
    );
  });

  it("legacy fusion strategy meta is inert: the card opens with the saved virtual default model", async () => {
    const config = [
      'model = "copilot-fusion-auto"',
      'model_provider = "copilot"',
    ].join("\n");

    const onSubmit = vi.fn();
    render(
      <QueryClientProvider client={createTestQueryClient()}>
        <ProviderForm
          appId="codex"
          providerId="copilot-test"
          submitLabel="save"
          onSubmit={onSubmit}
          onCancel={vi.fn()}
          initialData={{
            name: "GitHub Copilot",
            category: "third_party",
            settingsConfig: {
              auth: { GITHUB_TOKEN: "gh-token" },
              config,
            },
            meta: {
              providerType: "github_copilot",
              copilotModelSelection: "fusion",
              copilotSavedFixedModel: "claude-sonnet-4",
            } as unknown as ProviderMeta,
          }}
        />
      </QueryClientProvider>,
    );

    // 旧版策略选择器已不存在；虚拟默认模型还原样显示，改回具体模型的入口保留。
    expect(screen.queryByRole("combobox", { name: "模型选择策略" })).toBeNull();
    expect(screen.getByPlaceholderText("例如: gpt-6.2-sol")).toHaveDisplayValue(
      "copilot-fusion-auto",
    );

    fireEvent.click(screen.getByRole("button", { name: "save" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    const parsedConfig = JSON.parse(onSubmit.mock.calls[0][0].settingsConfig);
    expect(parsedConfig.config).toContain('model = "copilot-fusion-auto"');
  });
});
