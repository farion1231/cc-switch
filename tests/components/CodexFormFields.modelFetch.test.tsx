import type { ComponentProps } from "react";
import {
  act,
  fireEvent,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { FormProvider, useForm } from "react-hook-form";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { toast } from "sonner";
import { renderWithQueryClient as render } from "../utils/testQueryClient";
import { CodexFormFields } from "@/components/providers/forms/CodexFormFields";
import {
  copilotGetModels,
  copilotGetModelsForAccount,
  type CopilotModel,
  type CopilotModelOptions,
} from "@/lib/api/copilot";
import {
  fetchModelsForConfig,
  previewCodexCatalogSwitch,
  fetchXaiOauthModels,
  showFetchModelsError,
  type FetchedModel,
} from "@/lib/api/model-fetch";

vi.mock("@/lib/api/copilot", () => ({
  copilotGetModels: vi.fn(),
  copilotGetModelsForAccount: vi.fn(),
}));
vi.mock("@/lib/api/model-fetch", () => ({
  fetchModelsForConfig: vi.fn(),
  previewCodexCatalogSwitch: vi.fn(),
  fetchXaiOauthModels: vi.fn(),
  modelFetchRequestHeaders: vi.fn(),
  showFetchModelsError: vi.fn(),
}));
vi.mock("sonner", () => ({
  toast: { error: vi.fn(), success: vi.fn(), info: vi.fn() },
}));
vi.mock("@/components/providers/forms/CopilotAuthSection", () => ({
  CopilotAuthSection: () => null,
}));
vi.mock("@/components/providers/forms/XaiOAuthSection", () => ({
  XaiOAuthSection: () => null,
}));
vi.mock("@/components/providers/forms/shared", async (importOriginal) => {
  const actual =
    await importOriginal<
      typeof import("@/components/providers/forms/shared")
    >();
  return {
    ...actual,
    ModelDropdown: ({ models }: { models: FetchedModel[] }) => (
      <output data-testid="model-options">
        {models.map((model) => model.id).join(",")}
      </output>
    ),
  };
});

type Props = ComponentProps<typeof CodexFormFields>;
type ProviderKind = "copilot" | "xai" | "config";

function modelOptions(
  models: CopilotModel[],
  autoRoutingSupported = false,
): CopilotModelOptions {
  return { models, autoRoutingSupported };
}

function pendingModels() {
  let resolve!: (options: CopilotModelOptions) => void;
  let reject!: (reason: Error) => void;
  const promise = new Promise<CopilotModelOptions>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return {
    promise,
    resolve: (models: CopilotModel[]) => resolve(modelOptions(models)),
    reject,
  };
}

function advertisedModel(id = "model-1"): CopilotModel & FetchedModel {
  return {
    id,
    name: "Model One",
    vendor: "vendor",
    ownedBy: "vendor",
    model_picker_enabled: true,
    supported_endpoints: ["/responses"],
    context_window: 400_000,
  };
}

function makeProps(kind: ProviderKind): Props {
  return {
    isCopilotPreset: kind === "copilot",
    isCopilotAuthenticated: true,
    selectedGitHubAccountId: "github-account",
    isXaiOauthPreset: kind === "xai",
    isXaiOauthAuthenticated: true,
    selectedXaiAccountId: "xai-account",
    codexApiKey: "test-key",
    onApiKeyChange: vi.fn(),
    category: "third_party",
    shouldShowApiKeyLink: false,
    websiteUrl: "",
    shouldShowSpeedTest: false,
    codexBaseUrl: "https://example.com/v1",
    onBaseUrlChange: vi.fn(),
    isFullUrl: false,
    onFullUrlChange: vi.fn(),
    isEndpointModalOpen: false,
    onEndpointModalToggle: vi.fn(),
    autoSelect: false,
    onAutoSelectChange: vi.fn(),
    codexModel: "model-1",
    onModelChange: vi.fn(),
    apiFormat: "openai_chat",
    onApiFormatChange: vi.fn(),
    anthropicAuthField: "ANTHROPIC_AUTH_TOKEN",
    onAnthropicAuthFieldChange: vi.fn(),
    impersonateClaudeCode: false,
    onImpersonateClaudeCodeChange: vi.fn(),
    maxOutputTokens: "",
    onMaxOutputTokensChange: vi.fn(),
    promptCacheRouting: "auto",
    onPromptCacheRoutingChange: vi.fn(),
    catalogModels: [],
    onCatalogModelsChange: vi.fn(),
    speedTestEndpoints: [],
    customUserAgent: "",
    onCustomUserAgentChange: vi.fn(),
    localProxyHeadersOverride: "",
    onLocalProxyHeadersOverrideChange: vi.fn(),
    localProxyBodyOverride: "",
    onLocalProxyBodyOverrideChange: vi.fn(),
  };
}

function Harness(props: Props) {
  const form = useForm();
  return (
    <FormProvider {...form}>
      <CodexFormFields {...props} />
    </FormProvider>
  );
}

const fetchMockFor = (kind: ProviderKind) =>
  kind === "copilot"
    ? vi.mocked(copilotGetModelsForAccount)
    : kind === "xai"
      ? vi.mocked(fetchXaiOauthModels)
      : vi.mocked(fetchModelsForConfig);

// 拉到列表后按钮改叫「选择模型」并自动打开选择弹窗（弹窗外的元素被设为 aria-hidden）。
const fetchButton = () =>
  screen.getAllByRole("button", {
    name: /^providerForm\.(fetchModels|modelPicker\.title)$/,
    hidden: true,
  })[0];
const providerKinds: ProviderKind[] = ["copilot", "xai", "config"];

describe("Codex model-fetch lifecycle", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    vi.spyOn(console, "warn").mockImplementation(() => {});
  });
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("fetches only models supporting the selected Copilot protocol", async () => {
    const responsesModel = advertisedModel("responses-model");
    const chatModel = {
      ...advertisedModel("chat-model"),
      supported_endpoints: ["/chat/completions"],
    };
    vi.mocked(copilotGetModelsForAccount).mockResolvedValue(
      modelOptions([responsesModel, chatModel]),
    );
    const props = {
      ...makeProps("copilot"),
      copilotApiFormat: "openai_chat" as const,
    };
    render(<Harness {...props} />);
    fireEvent.click(fetchButton());
    await waitFor(() => expect(fetchButton()).toBeEnabled());
    expect(screen.getByTestId("model-options")).toHaveTextContent("chat-model");
    expect(screen.getByTestId("model-options")).not.toHaveTextContent(
      "responses-model",
    );
    expect(props.onModelChange).toHaveBeenCalledWith("chat-model");
    expect(props.onCatalogModelsChange).toHaveBeenCalledWith([
      expect.objectContaining({ model: "chat-model" }),
    ]);
  });

  it("discards a pending model list after the Copilot protocol changes", async () => {
    const pending = pendingModels();
    vi.mocked(copilotGetModelsForAccount).mockReturnValue(pending.promise);
    const props = makeProps("copilot");
    const { rerender } = render(<Harness {...props} />);
    fireEvent.click(fetchButton());
    rerender(<Harness {...props} copilotApiFormat="openai_chat" />);
    await act(async () => pending.resolve([advertisedModel()]));
    expect(props.onCatalogModelsChange).not.toHaveBeenCalled();
    expect(props.onModelChange).not.toHaveBeenCalled();
    expect(toast.success).not.toHaveBeenCalled();
  });

  it.each(["gpt-6-astra", "claude-model"])(
    "prefers an available GPT model without replacing a valid selection (%s)",
    async (currentModel) => {
      vi.mocked(copilotGetModelsForAccount).mockResolvedValue(
        modelOptions([
          advertisedModel("claude-model"),
          advertisedModel("gpt-available"),
        ]),
      );
      const props = { ...makeProps("copilot"), codexModel: currentModel };
      render(<Harness {...props} />);
      fireEvent.click(fetchButton());
      await waitFor(() => expect(fetchButton()).toBeEnabled());
      if (currentModel === "claude-model") {
        expect(props.onModelChange).not.toHaveBeenCalled();
      } else {
        expect(props.onModelChange).toHaveBeenCalledWith("gpt-available");
      }
    },
  );

  it.each(providerKinds)(
    "loads %s models through the existing provider route",
    async (kind) => {
      const copilotPending = pendingModels();
      let resolveOther!: (models: FetchedModel[]) => void;
      const otherPromise = new Promise<FetchedModel[]>((resolve) => {
        resolveOther = resolve;
      });
      if (kind === "copilot") {
        vi.mocked(copilotGetModelsForAccount).mockReturnValue(
          copilotPending.promise,
        );
      } else if (kind === "xai") {
        vi.mocked(fetchXaiOauthModels).mockReturnValue(otherPromise);
      } else {
        vi.mocked(fetchModelsForConfig).mockReturnValue(otherPromise);
      }
      const props = makeProps(kind);
      render(<Harness {...props} />);

      fireEvent.click(fetchButton());
      expect(fetchButton()).toBeDisabled();
      expect(fetchMockFor(kind)).toHaveBeenCalledTimes(1);
      if (kind === "copilot") {
        expect(copilotGetModelsForAccount).toHaveBeenCalledWith(
          "github-account",
        );
      } else if (kind === "xai") {
        expect(fetchXaiOauthModels).toHaveBeenCalledWith("xai-account");
      } else {
        expect(fetchModelsForConfig).toHaveBeenCalledWith(
          props.codexBaseUrl,
          "test-key",
          false,
          undefined,
          "",
          { requestHeaders: undefined },
        );
      }

      await act(async () => {
        if (kind === "copilot") copilotPending.resolve([advertisedModel()]);
        else resolveOther([advertisedModel()]);
      });
      await waitFor(() => expect(fetchButton()).toBeEnabled());
      expect(screen.getByTestId("model-options")).toHaveTextContent("model-1");
      // 列表上的按钮拉取成功后直接打开选择弹窗，不再弹成功提示
      expect(await screen.findByRole("dialog")).toBeInTheDocument();
      expect(toast.success).not.toHaveBeenCalled();
      expect(showFetchModelsError).not.toHaveBeenCalled();
      if (kind === "copilot") {
        expect(props.onCatalogModelsChange).toHaveBeenCalledWith([
          {
            model: "model-1",
            displayName: "Model One",
            contextWindow: 400_000,
            supportsParallelToolCalls: false,
          },
        ]);
      } else {
        expect(props.onCatalogModelsChange).not.toHaveBeenCalled();
      }
    },
  );

  it.each(providerKinds.filter((kind) => kind !== "copilot"))(
    "keeps the empty-list notification for %s",
    async (kind) => {
      if (kind === "xai") vi.mocked(fetchXaiOauthModels).mockResolvedValue([]);
      else vi.mocked(fetchModelsForConfig).mockResolvedValue([]);
      render(<Harness {...makeProps(kind)} />);
      fireEvent.click(fetchButton());

      await waitFor(() =>
        expect(toast.info).toHaveBeenCalledWith(
          "providerForm.fetchModelsEmpty",
        ),
      );
      expect(fetchButton()).toBeEnabled();
      expect(toast.success).not.toHaveBeenCalled();
    },
  );

  it("offers only Auto when hidden account models provide zero-discount capability", async () => {
    vi.mocked(copilotGetModelsForAccount).mockResolvedValue(
      modelOptions([], true),
    );
    const props = makeProps("copilot");
    render(<Harness {...props} />);
    fireEvent.click(fetchButton());

    await waitFor(() => expect(fetchButton()).toBeEnabled());
    expect(screen.getByTestId("model-options")).toHaveTextContent(
      "copilot-fusion-auto",
    );
    expect(screen.getByTestId("model-options")).not.toHaveTextContent(
      "kimi-k3",
    );
    expect(props.onCatalogModelsChange).toHaveBeenCalledWith([
      expect.objectContaining({ model: "copilot-fusion-auto" }),
    ]);
    expect(toast.success).not.toHaveBeenCalled();
  });

  it("keeps editable Auto catalog metadata when refreshing the model list", async () => {
    vi.mocked(copilotGetModelsForAccount).mockResolvedValue(
      modelOptions([], true),
    );
    const props = {
      ...makeProps("copilot"),
      catalogModels: [
        {
          model: "copilot-fusion-auto[1M]",
          displayName: "My Auto route",
          contextWindow: 1_000_000,
          baseInstructions: "Custom Auto instructions",
          reasoningLevels: ["low", "high"],
          inputModalities: ["text", "image"],
        },
      ],
    };
    render(<Harness {...props} />);
    fireEvent.click(fetchButton());

    await waitFor(() =>
      expect(props.onCatalogModelsChange).toHaveBeenCalledWith([
        expect.objectContaining({
          model: "copilot-fusion-auto",
          displayName: "My Auto route",
          contextWindow: 1_000_000,
          baseInstructions: "Custom Auto instructions",
          reasoningLevels: ["low", "high"],
          inputModalities: ["text", "image"],
        }),
      ]),
    );
  });

  it("explains Copilot models that do not support the selected format", async () => {
    vi.mocked(copilotGetModelsForAccount).mockResolvedValue(
      modelOptions([advertisedModel("responses-model")]),
    );
    render(
      <Harness
        {...makeProps("copilot")}
        copilotApiFormat={"openai_chat" as const}
      />,
    );
    fireEvent.click(fetchButton());

    await waitFor(() =>
      expect(toast.info).toHaveBeenCalledWith("copilot.noModelsForApiFormat"),
    );
    expect(toast.success).not.toHaveBeenCalled();
  });

  it.each(providerKinds)(
    "reports %s failures and releases loading state",
    async (kind) => {
      const error = new Error("model-list unavailable");
      fetchMockFor(kind).mockRejectedValue(error);
      render(<Harness {...makeProps(kind)} />);
      fireEvent.click(fetchButton());

      await waitFor(() =>
        expect(showFetchModelsError).toHaveBeenCalledWith(
          error,
          expect.any(Function),
        ),
      );
      expect(fetchButton()).toBeEnabled();
      expect(toast.success).not.toHaveBeenCalled();
      expect(console.warn).toHaveBeenCalledWith(
        kind === "copilot"
          ? "[Copilot] Failed to fetch models:"
          : kind === "xai"
            ? "[XaiOAuth] Failed to fetch models:"
            : "[ModelFetch] Failed:",
        error,
      );
    },
  );

  it.each(providerKinds)(
    "ignores stale %s results after the request identity changes",
    async (kind) => {
      const copilotPending = pendingModels();
      let resolveOther!: (models: FetchedModel[]) => void;
      const otherPromise = new Promise<FetchedModel[]>((resolve) => {
        resolveOther = resolve;
      });
      if (kind === "copilot") {
        vi.mocked(copilotGetModelsForAccount).mockReturnValue(
          copilotPending.promise,
        );
      } else if (kind === "xai") {
        vi.mocked(fetchXaiOauthModels).mockReturnValue(otherPromise);
      } else {
        vi.mocked(fetchModelsForConfig).mockReturnValue(otherPromise);
      }
      const props = makeProps(kind);
      const view = render(<Harness {...props} />);
      fireEvent.click(fetchButton());
      view.rerender(
        <Harness
          {...props}
          selectedGitHubAccountId="another-github-account"
          selectedXaiAccountId="another-xai-account"
          codexBaseUrl="https://other.example/v1"
        />,
      );

      await act(async () => {
        if (kind === "copilot") copilotPending.resolve([advertisedModel()]);
        else resolveOther([advertisedModel()]);
      });
      await waitFor(() => expect(fetchButton()).toBeEnabled());
      const options = screen.queryByTestId("model-options");
      if (kind === "copilot") {
        // With no fetched account capability, Auto is not published either.
        expect(options).toBeNull();
      } else {
        expect(options).not.toBeInTheDocument();
      }
      expect(props.onCatalogModelsChange).not.toHaveBeenCalled();
      expect(toast.success).not.toHaveBeenCalled();
    },
  );

  it("keeps Copilot filtering, applies reported prompt limits and selects a default model", async () => {
    vi.mocked(copilotGetModels).mockResolvedValue(
      modelOptions([
        advertisedModel(),
        {
          ...advertisedModel("messages-only"),
          supported_endpoints: ["/v1/messages"],
        },
      ]),
    );
    const props = {
      ...makeProps("copilot"),
      selectedGitHubAccountId: null,
      codexModel: "unavailable",
      catalogModels: [{ model: "model-1", contextWindow: 200_000 }],
    };
    render(<Harness {...props} />);
    fireEvent.click(fetchButton());

    await waitFor(() =>
      expect(props.onModelChange).toHaveBeenCalledWith("model-1"),
    );
    expect(copilotGetModels).toHaveBeenCalledTimes(1);
    expect(copilotGetModelsForAccount).not.toHaveBeenCalled();
    expect(props.onCatalogModelsChange).toHaveBeenCalledWith([
      expect.objectContaining({ model: "model-1", contextWindow: 400_000 }),
    ]);
    expect(screen.getAllByTestId("model-options")[0]).not.toHaveTextContent(
      "messages-only",
    );
  });

  it("publishes Auto from account capability metadata without attaching it to a concrete model", async () => {
    vi.mocked(copilotGetModelsForAccount).mockResolvedValue(
      modelOptions([advertisedModel("gpt-auto-pool")], true),
    );
    const props = makeProps("copilot");
    render(<Harness {...props} />);
    fireEvent.click(fetchButton());
    await waitFor(() =>
      expect(props.onCatalogModelsChange).toHaveBeenCalledWith(
        expect.arrayContaining([
          expect.objectContaining({ model: "copilot-fusion-auto" }),
          expect.objectContaining({ model: "gpt-auto-pool" }),
        ]),
      ),
    );
    expect(screen.getByTestId("model-options")).toHaveTextContent(
      "copilot-fusion-auto",
    );
  });

  it("overrides stale managed metadata with live Copilot capabilities", async () => {
    vi.mocked(copilotGetModelsForAccount).mockResolvedValue(
      modelOptions([
        {
          ...advertisedModel(),
          context_window: 922_000,
          supports_parallel_tool_calls: true,
          supports_vision: true,
          reasoning_effort: ["none", "low", "medium", "high", "xhigh"],
        },
      ]),
    );
    const props = {
      ...makeProps("copilot"),
      catalogModels: [
        {
          model: "model-1",
          contextWindow: 1_048_576,
          supportsParallelToolCalls: false,
          inputModalities: ["text"],
          reasoningLevels: ["max"],
          baseInstructions: "Keep me",
        },
      ],
    };
    render(<Harness {...props} />);
    fireEvent.click(fetchButton());

    await waitFor(() =>
      expect(props.onCatalogModelsChange).toHaveBeenCalledWith([
        expect.objectContaining({
          model: "model-1",
          contextWindow: 922_000,
          supportsParallelToolCalls: true,
          inputModalities: ["text", "image"],
          reasoningLevels: ["none", "low", "medium", "high", "xhigh"],
          baseInstructions: "Keep me",
        }),
      ]),
    );
  });

  it("preserves existing managed metadata when Copilot omits it", async () => {
    vi.mocked(copilotGetModelsForAccount).mockResolvedValue(
      modelOptions([
        {
          ...advertisedModel(),
          context_window: undefined,
        },
      ]),
    );
    const props = {
      ...makeProps("copilot"),
      catalogModels: [
        {
          model: "model-1",
          contextWindow: 222_000,
          supportsParallelToolCalls: true,
          inputModalities: ["text", "image"],
          reasoningLevels: ["high", "max"],
        },
      ],
    };
    render(<Harness {...props} />);
    fireEvent.click(fetchButton());

    await waitFor(() =>
      expect(props.onCatalogModelsChange).toHaveBeenCalledWith([
        expect.objectContaining({
          model: "model-1",
          contextWindow: 222_000,
          supportsParallelToolCalls: true,
          inputModalities: ["text", "image"],
          reasoningLevels: ["high", "max"],
        }),
      ]),
    );
  });

  it.each([
    { vision: true, previous: undefined, expected: ["text", "image"] },
    { vision: true, previous: ["text"], expected: ["text", "image"] },
    {
      vision: true,
      previous: ["text", "image"],
      expected: ["text", "image"],
    },
    { vision: false, previous: undefined, expected: ["text"] },
    { vision: false, previous: ["text"], expected: ["text"] },
    { vision: false, previous: ["text", "image"], expected: ["text"] },
    { vision: undefined, previous: undefined, expected: undefined },
    { vision: undefined, previous: ["text"], expected: ["text"] },
    {
      vision: undefined,
      previous: ["text", "image"],
      expected: ["text", "image"],
    },
  ])(
    "maps Copilot vision=$vision with previous modalities=$previous",
    async ({ vision, previous, expected }) => {
      vi.mocked(copilotGetModelsForAccount).mockResolvedValue(
        modelOptions([{ ...advertisedModel(), supports_vision: vision }]),
      );
      const props = {
        ...makeProps("copilot"),
        catalogModels: previous
          ? [{ model: "model-1", inputModalities: previous }]
          : [],
      };
      render(<Harness {...props} />);
      fireEvent.click(fetchButton());

      await waitFor(() => expect(fetchButton()).toBeEnabled());
      expect(props.onCatalogModelsChange).toHaveBeenCalledOnce();
      const [models] = vi.mocked(props.onCatalogModelsChange!).mock.calls[0];
      expect(models).toHaveLength(1);
      expect(models[0].model).toBe("model-1");
      expect(models[0].inputModalities).toEqual(expected);
      if (expected === undefined) {
        expect(models[0]).not.toHaveProperty("inputModalities");
      }
    },
  );

  it("clears stale reasoning levels when Copilot explicitly reports none", async () => {
    vi.mocked(copilotGetModelsForAccount).mockResolvedValue(
      modelOptions([
        {
          ...advertisedModel(),
          reasoning_effort: [],
        },
      ]),
    );
    const props = {
      ...makeProps("copilot"),
      catalogModels: [
        {
          model: "model-1",
          reasoningLevels: ["high", "max"],
        },
      ],
    };
    render(<Harness {...props} />);
    fireEvent.click(fetchButton());

    await waitFor(() =>
      expect(props.onCatalogModelsChange).toHaveBeenCalledWith([
        expect.objectContaining({
          model: "model-1",
          reasoningLevels: [],
        }),
      ]),
    );
  });

  it.each(providerKinds)("preserves %s preflight validation", (kind) => {
    render(
      <Harness
        {...makeProps(kind)}
        isCopilotAuthenticated={false}
        isXaiOauthAuthenticated={false}
        codexApiKey=""
        codexBaseUrl=""
      />,
    );
    fireEvent.click(fetchButton());

    expect(fetchMockFor(kind)).not.toHaveBeenCalled();
    expect(fetchButton()).toBeEnabled();
    if (kind === "config") {
      expect(showFetchModelsError).toHaveBeenCalledWith(
        null,
        expect.any(Function),
        { hasApiKey: false, hasBaseUrl: false },
      );
    } else {
      expect(toast.error).toHaveBeenCalledTimes(1);
    }
  });
  it("syncs capabilities on Apply even when model selection did not change", async () => {
    const codex = {
      contextWindow: 272_000,
      inputModalities: ["text", "image", "audio"],
      reasoningLevels: ["medium", "ultra", "persistent"],
      defaultReasoningLevel: "medium",
      fast: true,
      lite: true,
      nativeCatalog: {
        max_context_window: 872000,
        service_tiers: [],
        additional_speed_tiers: ["fast"],
      },
    };
    vi.mocked(fetchModelsForConfig).mockResolvedValue([
      { id: "model-1", ownedBy: null, codex },
    ]);
    const props: Props = {
      ...makeProps("config"),
      apiFormat: "openai_responses",
      catalogModels: [
        {
          model: "model-1",
          displayName: "My alias",
          toolMode: "direct",
          contextWindow: 128000,
        },
      ],
    };
    render(<Harness {...props} />);
    fireEvent.click(
      screen.getByRole("button", {
        name: "providerForm.modelPicker.syncCodex",
      }),
    );
    const dialog = await screen.findByRole("dialog");
    expect(fetchModelsForConfig).toHaveBeenCalledWith(
      props.codexBaseUrl,
      props.codexApiKey,
      false,
      undefined,
      props.customUserAgent,
      expect.objectContaining({ apiFormat: "codex-catalog" }),
    );
    expect(
      within(dialog).getByText(/Ultra.*Persistent.*Fast.*Lite/),
    ).toBeInTheDocument();
    expect(props.onCatalogModelsChange).not.toHaveBeenCalled();
    fireEvent.click(
      within(dialog).getByRole("button", {
        name: "providerForm.modelPicker.apply",
      }),
    );
    await waitFor(() =>
      expect(props.onCatalogModelsChange).toHaveBeenLastCalledWith([
        expect.objectContaining({
          ...codex,
          model: "model-1",
          displayName: "My alias",
          toolMode: "direct",
        }),
      ]),
    );
  });

  function renderCatalogWithOverride() {
    const catalogSource = {
      config: "model_catalog_json = 'old.json'",
      onChange: vi.fn(),
    };
    const props: Props = {
      ...makeProps("config"),
      apiFormat: "openai_responses",
      catalogModels: [{ model: "model-1" }],
      catalogSource,
    };
    vi.mocked(fetchModelsForConfig).mockResolvedValue([
      { id: "model-1", ownedBy: null, codex: { fast: true } },
      { id: "model-2", ownedBy: null, codex: { fast: true } },
    ]);
    render(<Harness {...props} />);
    fireEvent.click(
      screen.getByRole("button", {
        name: "providerForm.modelPicker.syncCodex",
      }),
    );
    return { props, catalogSource };
  }

  it("previews a custom catalog locally and switches only on explicit Apply", async () => {
    vi.mocked(previewCodexCatalogSwitch).mockResolvedValue("");
    const { props, catalogSource } = renderCatalogWithOverride();
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "providerForm.modelPicker.externalCatalog",
    );
    expect(previewCodexCatalogSwitch).toHaveBeenCalledWith(
      catalogSource.config,
    );
    expect(
      JSON.stringify(vi.mocked(fetchModelsForConfig).mock.calls),
    ).not.toContain("old.json");
    fireEvent.click(screen.getByRole("button", { name: "common.cancel" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(catalogSource.onChange).not.toHaveBeenCalled();
    expect(props.onCatalogModelsChange).not.toHaveBeenCalled();
    fireEvent.click(fetchButton());
    const dialog = within(await screen.findByRole("dialog"));
    fireEvent.click(dialog.getByRole("checkbox", { name: "model-1" }));
    expect(dialog.queryByRole("alert")).toBeNull();
    fireEvent.click(dialog.getByRole("checkbox", { name: "model-2" }));
    fireEvent.click(
      await dialog.findByRole("button", {
        name: "providerForm.modelPicker.applyAndSwitch",
      }),
    );
    expect(catalogSource.onChange).toHaveBeenCalledWith("");
    expect(catalogSource.onChange.mock.invocationCallOrder[0]).toBeLessThan(
      vi.mocked(props.onModelChange!).mock.invocationCallOrder[0],
    );
    expect(props.onModelChange).toHaveBeenCalledWith("model-2");
  });

  it("blocks Apply when the local catalog check fails", async () => {
    vi.mocked(previewCodexCatalogSwitch).mockRejectedValue(
      new Error("private text"),
    );
    const { catalogSource } = renderCatalogWithOverride();
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "providerForm.modelPicker.invalidConfig",
    );
    expect(
      screen.getByRole("button", { name: "providerForm.modelPicker.apply" }),
    ).toBeDisabled();
    expect(screen.queryByText(/private text/)).toBeNull();
    expect(catalogSource.onChange).not.toHaveBeenCalled();
  });

  it("keeps the normal Apply button for a managed catalog", async () => {
    vi.mocked(previewCodexCatalogSwitch).mockResolvedValue(null);
    const { catalogSource } = renderCatalogWithOverride();
    const button = await screen.findByRole("button", {
      name: "providerForm.modelPicker.apply",
    });
    await waitFor(() => expect(button).toBeEnabled());
    fireEvent.click(button);
    expect(catalogSource.onChange).not.toHaveBeenCalled();
  });

  it("does not inspect or switch a custom file on an ordinary model fetch", async () => {
    const catalogSource = {
      config: "model_catalog_json = 'old.json'",
      onChange: vi.fn(),
    };
    vi.mocked(fetchModelsForConfig).mockResolvedValue([
      { id: "model-2", ownedBy: null },
    ]);
    render(
      <Harness
        {...makeProps("config")}
        apiFormat="openai_responses"
        catalogSource={catalogSource}
      />,
    );
    fireEvent.click(fetchButton());
    const dialog = within(await screen.findByRole("dialog"));
    fireEvent.click(dialog.getByRole("checkbox", { name: "model-2" }));
    fireEvent.click(
      dialog.getByRole("button", { name: "providerForm.modelPicker.apply" }),
    );
    expect(previewCodexCatalogSwitch).not.toHaveBeenCalled();
    expect(catalogSource.onChange).not.toHaveBeenCalled();
  });

  it("does not offer native sync on a Chat Completions provider", () => {
    render(<Harness {...makeProps("config")} />);
    expect(
      screen.queryByRole("button", {
        name: "providerForm.modelPicker.syncCodex",
      }),
    ).not.toBeInTheDocument();
  });

  it("removes unchecked catalog rows and moves the default to the new first row", async () => {
    vi.mocked(fetchModelsForConfig).mockResolvedValue([
      { id: "model-1", ownedBy: null },
      { id: "model-2", ownedBy: null },
    ]);
    const props = {
      ...makeProps("config"),
      codexModel: "model-1",
      catalogModels: [
        { model: "model-1", contextWindow: 200_000 },
        { model: "model-2", contextWindow: 128_000 },
      ],
    };
    render(<Harness {...props} />);
    fireEvent.click(fetchButton());

    const dialog = await screen.findByRole("dialog");
    fireEvent.click(within(dialog).getByRole("checkbox", { name: "model-1" }));
    fireEvent.click(
      within(dialog).getByRole("button", {
        name: "providerForm.modelPicker.apply",
      }),
    );

    expect(props.onModelChange).toHaveBeenCalledWith("model-2");
    await waitFor(() =>
      expect(props.onCatalogModelsChange).toHaveBeenLastCalledWith([
        expect.objectContaining({ model: "model-2", contextWindow: 128_000 }),
      ]),
    );
  });
  it("keeps the success notification for the default model fetch button without a model list", async () => {
    vi.mocked(fetchModelsForConfig).mockResolvedValue([advertisedModel()]);
    render(
      <Harness {...makeProps("config")} onCatalogModelsChange={undefined} />,
    );
    fireEvent.click(fetchButton());

    await waitFor(() =>
      expect(toast.success).toHaveBeenCalledWith(
        "providerForm.fetchModelsSuccess",
      ),
    );
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });
});
