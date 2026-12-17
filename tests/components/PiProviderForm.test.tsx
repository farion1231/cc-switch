import {
  act,
  fireEvent,
  render as testingLibraryRender,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import userEvent from "@testing-library/user-event";
import type { ReactElement } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { PiProviderForm } from "@/components/providers/forms/PiProviderForm";
import type { ProviderFormProps } from "@/components/providers/forms/ProviderForm";
import { parse as parseYaml } from "yaml";
import { http, HttpResponse } from "msw";
import { server } from "../msw/server";
import { piProviderPresets } from "@/config/piProviderPresets";
import { createTestQueryClient } from "../utils/testQueryClient";
import {
  completeModel,
  ompNode,
  openAdvancedOptions,
} from "./piProviderFormTestHelpers";
import { expectSaveBlocked } from "../utils/saveBlocked";
import { piKeys } from "@/lib/query/pi";

const TAURI_ENDPOINT = "http://tauri.local";

function render(
  ui: ReactElement,
  {
    seedCurrentState = true,
    nativeAuthProviderIds = [],
  }: {
    seedCurrentState?: boolean;
    nativeAuthProviderIds?: string[];
  } = {},
) {
  const queryClient = createTestQueryClient();
  for (const app of ["pi", "omp", "stepcode"]) {
    const queryKey = [app, "currentState"];
    queryClient.setQueryDefaults(queryKey, { staleTime: Infinity });
    if (seedCurrentState) {
      queryClient.setQueryData(queryKey, {
        enabledProviderIds: [],
        defaultProviderId: null,
        ...(app === "stepcode" ? { nativeAuthProviderIds } : {}),
      });
    }
  }
  return {
    ...testingLibraryRender(
      <QueryClientProvider client={queryClient}>{ui}</QueryClientProvider>,
    ),
    queryClient,
  };
}

const toastWarning = vi.fn();

vi.mock("@/lib/toast", () => ({
  toast: {
    warning: (...args: unknown[]) => toastWarning(...args),
    success: vi.fn(),
    error: vi.fn(),
    info: vi.fn(),
  },
}));

vi.mock("@/components/JsonEditor", () => ({
  default: ({
    id,
    value,
    onChange,
    readOnly,
  }: {
    id?: string;
    value: string;
    onChange: (value: string) => void;
    readOnly?: boolean;
  }) => (
    <textarea
      id={id}
      value={value}
      readOnly={readOnly}
      onChange={(event) => onChange(event.target.value)}
    />
  ),
}));

vi.mock("@/components/IconPicker", () => ({
  IconPicker: () => <div data-testid="icon-picker" />,
}));

vi.mock("@/components/ProviderIconBox", () => ({
  ProviderIconBox: () => (
    <span aria-hidden="true" data-testid="provider-icon-box" />
  ),
}));

describe("PiProviderForm", () => {
  beforeEach(() => {
    Element.prototype.scrollIntoView = vi.fn();
  });

  it("shows a preset's provider key and blocks saving when it is already taken", async () => {
    const user = userEvent.setup();
    const preset = piProviderPresets.find((entry) => entry.name === "Kimi")!;
    server.use(
      http.post("http://tauri.local/get_providers", () =>
        HttpResponse.json({
          [preset.providerKey]: {
            id: preset.providerKey,
            name: "Kimi",
            settingsConfig: {},
          },
        }),
      ),
    );
    const onSubmit = vi.fn();
    render(
      <PiProviderForm
        appId="pi"
        submitLabel="Save Pi provider"
        onSubmit={onSubmit}
        onCancel={() => {}}
      />,
    );
    await user.click(
      screen.getByRole("button", { name: /^providerPreset\.group\.vendor / }),
    );
    await user.click(screen.getByRole("button", { name: "Kimi" }));
    expect(screen.getByLabelText("opencode.providerKey")).toHaveValue(
      preset.providerKey,
    );
    expect(
      await screen.findByText("opencode.providerKeyDuplicate"),
    ).toBeInTheDocument();

    await expectSaveBlocked(
      screen.getByRole("button", { name: "Save Pi provider" }),
      onSubmit,
      "pi-provider-key",
      "opencode.providerKeyDuplicate",
    );
  });

  it("checks provider keys against the current app only", async () => {
    const user = userEvent.setup();
    server.use(
      http.post("http://tauri.local/get_providers", async ({ request }) => {
        const { app } = (await request.json()) as { app: string };
        const key = app === "pi" ? "pi-only" : "omp-only";
        return HttpResponse.json({
          [key]: { id: key, name: key, settingsConfig: {} },
        });
      }),
    );
    render(
      <PiProviderForm
        appId="omp"
        submitLabel="Save omp provider"
        onSubmit={() => {}}
        onCancel={() => {}}
      />,
    );
    const keyInput = screen.getByLabelText("opencode.providerKey");

    // Pi 已有的标识在 omp 里可以用
    await user.clear(keyInput);
    await user.type(keyInput, "pi-only");
    await waitFor(() =>
      expect(
        screen.queryByText("opencode.providerKeyDuplicate"),
      ).not.toBeInTheDocument(),
    );

    await user.clear(keyInput);
    await user.type(keyInput, "omp-only");
    expect(
      await screen.findByText("opencode.providerKeyDuplicate"),
    ).toBeInTheDocument();
  });

  it("offers the Mistral API format in Pi but not in omp", async () => {
    const user = userEvent.setup();
    for (const appId of ["pi", "omp"] as const) {
      const { unmount } = render(
        <PiProviderForm
          appId={appId}
          submitLabel="Save"
          onSubmit={() => {}}
          onCancel={() => {}}
          initialData={{
            name: "gateway",
            settingsConfig: { api: "openai-completions" },
          }}
        />,
      );
      await user.click(document.querySelector("#pi-provider-api-select")!);
      await screen.findByRole("option", { name: "Anthropic Messages" });
      const mistral = screen.queryByRole("option", { name: "Mistral" });
      if (appId === "pi") expect(mistral).toBeInTheDocument();
      else expect(mistral).not.toBeInTheDocument();
      await user.keyboard("{Escape}");
      unmount();
    }
  });

  it("keeps showing an existing omp API value the format list no longer offers", () => {
    render(
      <PiProviderForm
        appId="omp"
        submitLabel="Save"
        onSubmit={() => {}}
        onCancel={() => {}}
        initialData={{
          name: "legacy",
          settingsConfig: { api: "mistral-conversations" },
        }}
      />,
    );
    expect(document.querySelector("#pi-provider-api-select")).toHaveTextContent(
      "mistral-conversations",
    );
  });

  it("starts in the same editable custom state as OpenCode", () => {
    const { container } = render(
      <PiProviderForm
        appId="pi"
        submitLabel="Save preset"
        onSubmit={() => {}}
        onCancel={() => {}}
      />,
    );

    // 表单直接铺在添加页里，不再套一层卡片
    expect(container.querySelector("#provider-form")).not.toHaveClass("glass");
    expect(screen.getByLabelText("provider.name")).toBeInTheDocument();
    expect(screen.getByLabelText("provider.notes")).toBeInTheDocument();
    expect(screen.getByLabelText("provider.websiteUrl")).toBeInTheDocument();
    expect(screen.getByLabelText(/opencode\.providerKey/)).toBeEnabled();
    expect(screen.getByRole("button", { name: "Save preset" })).toBeEnabled();
    expect(screen.queryByText("pi.form.stepPreset")).not.toBeInTheDocument();
    expect(screen.queryByText("pi.form.stepAuth")).not.toBeInTheDocument();
    expect(screen.queryByText("pi.form.stepModel")).not.toBeInTheDocument();
  });

  it.each(["pi", "omp"] as const)(
    "submits a renamed %s key after removal from live config",
    async (appId) => {
      const onSubmit = vi.fn().mockResolvedValue(undefined);
      render(
        <PiProviderForm
          appId={appId}
          providerId="saved-provider"
          submitLabel="Save renamed provider"
          onSubmit={onSubmit}
          onCancel={() => {}}
          initialData={{ name: "Saved provider", settingsConfig: {} }}
        />,
      );

      const providerKeyInput = screen.getByLabelText(/opencode\.providerKey/);
      expect(providerKeyInput).toBeEnabled();
      fireEvent.change(providerKeyInput, {
        target: { value: "renamed-provider" },
      });
      fireEvent.click(
        screen.getByRole("button", { name: "Save renamed provider" }),
      );

      await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
      expect(onSubmit.mock.calls[0][0].providerKey).toBe("renamed-provider");
    },
  );

  it("saves an inactive Step Code provider using auth.json without adding a key to models.json", async () => {
    const onSubmit = vi.fn();
    render(
      <PiProviderForm
        appId="stepcode"
        providerId="custom"
        submitLabel="Save Step Code"
        onSubmit={onSubmit}
        onCancel={() => {}}
        initialData={{
          name: "Native",
          settingsConfig: {
            api: "openai-completions",
            baseUrl: "https://example.com/v1",
            models: [completeModel("model-a")],
          },
        }}
      />,
      { nativeAuthProviderIds: ["custom"] },
    );
    fireEvent.click(screen.getByRole("button", { name: "Save Step Code" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledOnce());
    expect(
      JSON.parse(onSubmit.mock.calls[0][0].settingsConfig),
    ).not.toHaveProperty("apiKey");
  });

  it("requires a key for Step Code models even on a local server", async () => {
    const onSubmit = vi.fn();
    render(
      <PiProviderForm
        appId="stepcode"
        providerId="local"
        submitLabel="Save Step Code"
        onSubmit={onSubmit}
        onCancel={() => {}}
        initialData={{
          name: "Local",
          settingsConfig: {
            api: "openai-completions",
            baseUrl: "http://localhost:4000/v1",
            models: [completeModel("local")],
          },
        }}
      />,
      { nativeAuthProviderIds: ["other"] },
    );
    const save = screen.getByRole("button", { name: "Save Step Code" });
    await expectSaveBlocked(
      save,
      onSubmit,
      "pi-api-key",
      "providerForm.validation.apiKeyRequired",
    );
    fireEvent.change(screen.getByLabelText("pi.form.credential"), {
      target: { value: "local-placeholder" },
    });
    fireEvent.click(save);
    await waitFor(() => expect(onSubmit).toHaveBeenCalledOnce());
    expect(JSON.parse(onSubmit.mock.calls[0][0].settingsConfig).apiKey).toBe(
      "local-placeholder",
    );
  });

  it("keeps saved Step Code keys locked even when Pi has no live providers", () => {
    render(
      <PiProviderForm
        appId="stepcode"
        providerId="saved-provider"
        submitLabel="Save provider"
        onSubmit={() => {}}
        onCancel={() => {}}
        initialData={{ name: "Saved provider", settingsConfig: {} }}
      />,
    );

    expect(screen.getByLabelText(/opencode\.providerKey/)).toBeDisabled();
  });

  it.each(["pi", "omp"] as const)(
    "blocks renaming a %s provider to an existing key",
    async (appId) => {
      server.use(
        http.post(`${TAURI_ENDPOINT}/get_providers`, () =>
          HttpResponse.json({
            "taken-provider": { id: "taken-provider", name: "Taken provider" },
          }),
        ),
      );
      const onSubmit = vi.fn();
      render(
        <PiProviderForm
          appId={appId}
          providerId="saved-provider"
          submitLabel="Save renamed provider"
          onSubmit={onSubmit}
          onCancel={() => {}}
          initialData={{ name: "Saved provider", settingsConfig: {} }}
        />,
      );

      fireEvent.change(screen.getByLabelText(/opencode\.providerKey/), {
        target: { value: "taken-provider" },
      });
      expect(
        await screen.findByText("opencode.providerKeyDuplicate"),
      ).toBeInTheDocument();
      fireEvent.click(
        screen.getByRole("button", { name: "Save renamed provider" }),
      );
      expect(onSubmit).not.toHaveBeenCalled();
    },
  );

  it.each(["pi", "omp"] as const)(
    "keeps the %s provider key locked while the live state is unresolved",
    async (appId) => {
      let resolveCurrentState!: () => void;
      const currentStateReady = new Promise<void>((resolve) => {
        resolveCurrentState = resolve;
      });
      server.use(
        http.post(`${TAURI_ENDPOINT}/get_${appId}_current_state`, async () => {
          await currentStateReady;
          return HttpResponse.json({
            enabledProviderIds: ["live-provider"],
            defaultProviderId: "live-provider",
          });
        }),
      );
      const user = userEvent.setup();

      render(
        <PiProviderForm
          appId={appId}
          providerId="live-provider"
          submitLabel="Save live provider"
          onSubmit={() => {}}
          onCancel={() => {}}
          initialData={{
            name: "Live provider",
            settingsConfig: {
              name: "Live provider",
              baseUrl: "https://api.example.com/v1",
            },
          }}
        />,
        { seedCurrentState: false },
      );

      const providerKeyInput = screen.getByLabelText(/opencode\.providerKey/);
      expect(providerKeyInput).toBeDisabled();
      await user.type(providerKeyInput, "-renamed");
      expect(providerKeyInput).toHaveValue("live-provider");

      act(() => resolveCurrentState());

      await waitFor(() =>
        expect(
          screen.getByText("opencode.providerKeyLockedHint"),
        ).toBeInTheDocument(),
      );
      expect(providerKeyInput).toBeDisabled();
      expect(providerKeyInput).toHaveValue("live-provider");
    },
  );

  it("uses the OpenCode-style provider hierarchy without per-model endpoints", () => {
    render(
      <PiProviderForm
        appId="pi"
        submitLabel="Save provider hierarchy"
        onSubmit={() => {}}
        onCancel={() => {}}
      />,
    );

    fireEvent.click(
      screen.getByRole("button", { name: "providerPreset.custom" }),
    );
    const apiFormat = document.querySelector("#pi-provider-api-select");
    const apiKey = screen.getByLabelText("pi.form.credential");
    const baseUrl = screen.getByLabelText("Base URL");
    const advanced = screen.getByRole("button", {
      name: "providerForm.advancedOptionsToggle",
    });
    const models = screen.getByText("模型配置");

    expect(apiFormat).toHaveAttribute("role", "combobox");
    expect(apiFormat?.compareDocumentPosition(apiKey)).toBe(
      Node.DOCUMENT_POSITION_FOLLOWING,
    );
    expect(apiKey.compareDocumentPosition(baseUrl)).toBe(
      Node.DOCUMENT_POSITION_FOLLOWING,
    );
    expect(baseUrl.compareDocumentPosition(models)).toBe(
      Node.DOCUMENT_POSITION_FOLLOWING,
    );
    // 高级选项和 Claude Code、Codex 一样排在模型配置后面
    expect(models.compareDocumentPosition(advanced)).toBe(
      Node.DOCUMENT_POSITION_FOLLOWING,
    );
    // 请求头和兼容性收在高级选项里，默认不展开
    expect(advanced).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByText("Headers")).not.toBeInTheDocument();
    expect(screen.queryByText("pi.form.compatibility")).not.toBeInTheDocument();

    openAdvancedOptions();
    const headers = screen.getByText("Headers");
    const compatibility = screen.getByText("pi.form.compatibility");
    expect(headers.compareDocumentPosition(compatibility)).toBe(
      Node.DOCUMENT_POSITION_FOLLOWING,
    );
    expect(models.compareDocumentPosition(headers)).toBe(
      Node.DOCUMENT_POSITION_FOLLOWING,
    );

    fireEvent.click(screen.getByRole("button", { name: "pi.form.addModel" }));

    expect(screen.getByText("接口格式")).toBeInTheDocument();
    expect(screen.queryByText("自定义接口格式")).not.toBeInTheDocument();
    expect(screen.getByLabelText("pi.form.modelId")).toBeInTheDocument();
    expect(screen.getByLabelText("pi.form.modelName")).toBeInTheDocument();
    expect(screen.queryByText("pi.form.modelApi")).not.toBeInTheDocument();
    expect(screen.queryByText("pi.form.modelBaseUrl")).not.toBeInTheDocument();
    expect(models).not.toHaveClass("font-medium");
    expect(headers).toHaveClass("font-medium");
  });

  it("uses the shared request-header hierarchy while config JSON stays visible", async () => {
    const user = userEvent.setup();
    render(
      <PiProviderForm
        appId="pi"
        submitLabel="Save progressive fields"
        onSubmit={() => {}}
        onCancel={() => {}}
      />,
    );

    await user.click(
      screen.getByRole("button", { name: "providerPreset.custom" }),
    );

    openAdvancedOptions();
    expect(screen.getByText("Headers")).toBeInTheDocument();
    expect(
      screen.getByText("No custom headers configured"),
    ).toBeInTheDocument();
    expect(
      screen.getByText(
        "Optional HTTP headers sent with provider requests, such as HTTP-Referer or X-Title.",
      ),
    ).toBeInTheDocument();
    expect(
      document.querySelector("#pi-header-identity"),
    ).not.toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "Add header" }),
    ).toBeInTheDocument();
    expect(screen.getByText("pi.form.compatibility")).toBeInTheDocument();
    expect(
      within(
        document.querySelector("#pi-provider-compat") as HTMLElement,
      ).getByRole("button", { name: "pi.form.compatibility" }),
    ).toHaveAttribute("aria-expanded", "false");
    expect(
      screen.getByText("pi.form.noCompatibilityOptions"),
    ).toBeInTheDocument();
    expect(
      screen.queryByLabelText(/pi\.form\.modelAdditionalConfig/),
    ).not.toBeInTheDocument();
    expect(screen.getByText("provider.configJson")).toBeInTheDocument();
    expect(screen.getByLabelText("provider.configJson")).not.toHaveAttribute(
      "readonly",
    );

    await user.click(screen.getByRole("button", { name: "Add header" }));
    expect(screen.getByText("Headers")).toBeInTheDocument();
    expect(screen.getByLabelText("Header")).toBeInTheDocument();
    expect(screen.getByLabelText("Value")).toBeInTheDocument();
  });

  it("edits provider compatibility options and keeps JSON synchronized", async () => {
    const user = userEvent.setup();
    const onSubmit = vi.fn().mockResolvedValue(undefined);
    render(
      <PiProviderForm
        appId="pi"
        providerId="compat-provider"
        submitLabel="Save compatibility"
        onSubmit={onSubmit}
        onCancel={() => {}}
        initialData={{
          name: "Compatibility provider",
          settingsConfig: { name: "Compatibility provider" },
        }}
      />,
    );

    openAdvancedOptions();
    const compatibilitySection = document.querySelector("#pi-provider-compat");
    expect(compatibilitySection).not.toBeNull();

    await user.click(
      within(compatibilitySection as HTMLElement).getByRole("button", {
        name: "pi.form.addCompatibilityOption",
      }),
    );
    const optionKey = screen.getByLabelText("pi.form.optionKey");
    await user.type(optionKey, "supportsDeveloperRole");
    await user.tab();
    const optionValue = screen.getByLabelText("pi.form.optionValue");
    expect(optionValue).toHaveFocus();
    await user.type(optionValue, "false");
    await user.tab();
    expect(
      within(compatibilitySection as HTMLElement).getByRole("button", {
        name: "pi.form.removeCompatibilityOption",
      }),
    ).toHaveFocus();
    await user.tab();

    const preview = screen.getByLabelText(
      "provider.configJson",
    ) as HTMLTextAreaElement;
    await waitFor(() =>
      expect(JSON.parse(preview.value)).toMatchObject({
        compat: {
          supportsDeveloperRole: false,
        },
      }),
    );

    fireEvent.click(screen.getByRole("button", { name: "Save compatibility" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    expect(JSON.parse(onSubmit.mock.calls[0][0].settingsConfig)).toMatchObject({
      compat: {
        supportsDeveloperRole: false,
      },
    });
  });

  it("stores Pi-native request headers without mixing them with API-key auth", async () => {
    const user = userEvent.setup();
    const onSubmit = vi.fn().mockResolvedValue(undefined);
    render(
      <PiProviderForm
        appId="pi"
        submitLabel="Save identity"
        onSubmit={onSubmit}
        onCancel={() => {}}
      />,
    );

    await user.click(
      screen.getByRole("button", { name: "providerPreset.custom" }),
    );
    fireEvent.change(screen.getByPlaceholderText("my-provider"), {
      target: { value: "identity-provider" },
    });
    fireEvent.change(screen.getByLabelText("provider.name"), {
      target: { value: "Identity provider" },
    });
    await user.click(document.querySelector("#pi-provider-api-select")!);
    await user.click(
      await screen.findByRole("option", { name: "Anthropic Messages" }),
    );
    fireEvent.change(
      screen.getByPlaceholderText("https://api.example.com/v1"),
      {
        target: { value: "https://api.example.com" },
      },
    );
    fireEvent.click(screen.getByRole("button", { name: "pi.form.addModel" }));
    fireEvent.change(screen.getByPlaceholderText("model-id"), {
      target: { value: "identity-model" },
    });
    await user.click(
      screen.getByRole("button", { name: "展开或收起模型详情" }),
    );
    fireEvent.change(
      screen.getByLabelText("providerForm.tokenLimits.contextWindow"),
      {
        target: { value: "128000" },
      },
    );
    fireEvent.change(
      screen.getByLabelText("providerForm.tokenLimits.maxOutputTokens"),
      {
        target: { value: "16384" },
      },
    );

    openAdvancedOptions();
    await user.click(screen.getByRole("button", { name: "Add header" }));
    const headerName = screen.getByLabelText("Header");
    fireEvent.change(headerName, {
      target: { value: "X-Client-Name" },
    });
    fireEvent.blur(headerName);
    fireEvent.change(screen.getByLabelText("Value"), {
      target: { value: "pi-ui" },
    });
    await user.click(screen.getByRole("button", { name: "Save identity" }));

    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    const config = JSON.parse(onSubmit.mock.calls[0][0].settingsConfig);
    expect(config.headers).toEqual({ "X-Client-Name": "pi-ui" });
    expect(config).not.toHaveProperty("authHeader");
    expect(config.headers).not.toHaveProperty("authorization");
    expect(config.headers).not.toHaveProperty("x-api-key");
  });

  it("echoes existing Pi headers and preserves them when saving", async () => {
    const onSubmit = vi.fn().mockResolvedValue(undefined);
    const input = {
      name: "Existing headers",
      api: "openai-completions",
      baseUrl: "https://api.example.com/v1",
      headers: {
        "HTTP-Referer": "https://cc-switch.example",
        "X-Title": "CC Switch",
      },
      models: [completeModel("model-a", "Model A")],
    };

    render(
      <PiProviderForm
        appId="pi"
        providerId="existing-headers"
        submitLabel="Save existing headers"
        onSubmit={onSubmit}
        onCancel={() => {}}
        initialData={{ name: input.name, settingsConfig: input }}
      />,
    );

    openAdvancedOptions();
    expect(
      document.querySelector("#pi-header-identity"),
    ).not.toBeInTheDocument();
    expect(
      screen
        .getAllByLabelText("Header")
        .map((element) => element.getAttribute("value")),
    ).toEqual(["HTTP-Referer", "X-Title"]);
    expect(
      screen
        .getAllByLabelText("Value")
        .map((element) => element.getAttribute("value")),
    ).toEqual(["https://cc-switch.example", "CC Switch"]);

    fireEvent.click(
      screen.getByRole("button", { name: "Save existing headers" }),
    );

    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    expect(JSON.parse(onSubmit.mock.calls[0][0].settingsConfig)).toEqual(input);
  });

  it("applies a maintained preset without creating a Pi-owned provider key", async () => {
    const onSubmit = vi.fn().mockResolvedValue(undefined);
    render(
      <PiProviderForm
        appId="pi"
        submitLabel="Save preset"
        onSubmit={onSubmit}
        onCancel={() => {}}
      />,
    );

    fireEvent.click(screen.getByText("Kimi", { selector: "span" }));
    fireEvent.change(screen.getByLabelText("pi.form.credential"), {
      target: { value: "literal-key" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save preset" }));

    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    expect(onSubmit.mock.calls[0][0]).toMatchObject({
      providerKey: "cc-switch-kimi",
      name: "Kimi",
      presetCategory: "cn_official",
    });
    expect(JSON.parse(onSubmit.mock.calls[0][0].settingsConfig)).toMatchObject({
      api: "openai-completions",
      baseUrl: "https://api.moonshot.cn/v1",
      apiKey: "literal-key",
    });
    expect(
      screen.queryByText("pi.form.nativeLoginAlternative"),
    ).not.toBeInTheDocument();
  });

  it("drops injectV1 when omp discovery leaves openai-models-list", async () => {
    const user = userEvent.setup();
    render(
      <PiProviderForm
        appId="omp"
        submitLabel="Save omp provider"
        onSubmit={() => {}}
        onCancel={() => {}}
        initialData={{
          name: "gateway",
          settingsConfig: {
            baseUrl: "https://gateway.example.com/v3/compat",
            api: "openai-completions",
            discovery: {
              type: "openai-models-list",
              injectV1: false,
              timeoutMs: 500,
            },
          },
        }}
      />,
    );
    const configEditor = screen.getByLabelText(
      "providerForm.nativeConfig.title",
    ) as HTMLTextAreaElement;
    expect(parseYaml(configEditor.value)).toHaveProperty(
      "providers.custom.discovery.injectV1",
      false,
    );

    // omp 只允许 openai-models-list 带 injectV1，其余子键照旧保留
    openAdvancedOptions();
    await user.click(document.querySelector("#omp-discovery-type")!);
    await user.click(
      await screen.findByRole("option", {
        name: "omp.form.discoveryTypes.ollama",
      }),
    );
    expect(ompNode(configEditor).discovery).toEqual({
      type: "ollama",
      timeoutMs: 500,
    });
  });

  it("writes omp presets without Pi-only fields and edits discovery", async () => {
    const user = userEvent.setup();
    const onSubmit = vi.fn().mockResolvedValue(undefined);
    render(
      <PiProviderForm
        appId="omp"
        submitLabel="Save omp preset"
        onSubmit={onSubmit}
        onCancel={() => {}}
      />,
    );

    fireEvent.click(screen.getByText("Kimi", { selector: "span" }));
    const configEditor = screen.getByLabelText(
      "providerForm.nativeConfig.title",
    ) as HTMLTextAreaElement;
    const preset = ompNode(configEditor);
    // omp 的 models.yml 没有供应商级 name，也没有 thinkingLevelMap
    expect(preset).not.toHaveProperty("name");
    expect(preset.models.length).toBeGreaterThan(0);
    for (const model of preset.models) {
      expect(model).not.toHaveProperty("thinkingLevelMap");
    }

    expect(document.querySelector("#omp-discovery-type")).toBeNull();
    openAdvancedOptions();
    await user.click(document.querySelector("#omp-discovery-type")!);
    await user.click(
      await screen.findByRole("option", {
        name: "omp.form.discoveryTypes.openaiModelsList",
      }),
    );
    expect(ompNode(configEditor).discovery).toEqual({
      type: "openai-models-list",
    });

    await user.click(document.querySelector("#omp-discovery-type")!);
    await user.click(
      await screen.findByRole("option", { name: "omp.form.discoveryOff" }),
    );
    expect(ompNode(configEditor)).not.toHaveProperty("discovery");

    fireEvent.change(screen.getByLabelText("pi.form.credential"), {
      target: { value: "literal-key" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save omp preset" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    expect(
      JSON.parse(onSubmit.mock.calls[0][0].settingsConfig),
    ).not.toHaveProperty("name");
  });

  it("edits omp through its providers node in models.yml", async () => {
    const onSubmit = vi.fn().mockResolvedValue(undefined);
    render(
      <PiProviderForm
        appId="omp"
        providerId="gateway"
        submitLabel="Save omp provider"
        onSubmit={onSubmit}
        onCancel={() => {}}
        initialData={{
          name: "gateway",
          settingsConfig: {
            baseUrl: "https://gateway.example.com/v1",
            api: "openai-completions",
            apiKey: "literal-key",
            models: [{ id: "model-x" }],
          },
        }}
      />,
    );
    const editor = screen.getByLabelText(
      "providerForm.nativeConfig.title",
    ) as HTMLTextAreaElement;
    expect(editor.value.startsWith("providers:\n  gateway:\n")).toBe(true);

    // 另一家的节点或全局设置不归这张卡：拦住保存，结构化字段也先不让动
    fireEvent.change(editor, {
      target: { value: "providers:\n  other:\n    baseUrl: x\n" },
    });
    expect(screen.getByText("providerForm.nativeConfig.scope")).toBeVisible();
    expect(
      screen.getByPlaceholderText("https://api.example.com/v1"),
    ).toBeDisabled();
    fireEvent.click(screen.getByRole("button", { name: "Save omp provider" }));
    expect(onSubmit).not.toHaveBeenCalled();

    fireEvent.change(editor, {
      target: {
        value: [
          "providers:",
          "  gateway:",
          "    baseUrl: https://edited.example.com/v1",
          "    api: openai-completions",
          "    apiKey: literal-key",
          "    models:",
          "      - id: model-x",
          "",
        ].join("\n"),
      },
    });
    expect(
      screen.queryByText("providerForm.nativeConfig.scope"),
    ).not.toBeInTheDocument();
    expect(
      screen.getByPlaceholderText("https://api.example.com/v1"),
    ).toHaveValue("https://edited.example.com/v1");
    fireEvent.click(screen.getByRole("button", { name: "Save omp provider" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    expect(JSON.parse(onSubmit.mock.calls[0][0].settingsConfig)).toMatchObject({
      baseUrl: "https://edited.example.com/v1",
    });
  });

  it("keeps preset model order without exposing a default-model field", async () => {
    const onSubmit = vi.fn().mockResolvedValue(undefined);
    render(
      <PiProviderForm
        appId="pi"
        submitLabel="Save preset"
        onSubmit={onSubmit}
        onCancel={() => {}}
      />,
    );

    fireEvent.click(screen.getByText("Kimi", { selector: "span" }));
    fireEvent.change(screen.getByLabelText("pi.form.credential"), {
      target: { value: "literal-key" },
    });
    expect(
      document.querySelector("#pi-activation-model"),
    ).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Save preset" }));

    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    const submitted = onSubmit.mock.calls[0][0];
    const config = JSON.parse(submitted.settingsConfig);
    expect(config.models.map((model: { id: string }) => model.id)).toEqual([
      "kimi-k3.1-pro",
      "kimi-k3.1-pro-highspeed",
      "kimi-k3.2-flash",
      "kimi-k3",
    ]);
    expect(
      config.models.map((model: { id: string; name?: string }) => ({
        id: model.id,
        name: model.name,
      })),
    ).toEqual([
      { id: "kimi-k3.1-pro", name: "Kimi K3.1 Pro" },
      { id: "kimi-k3.1-pro-highspeed", name: "Kimi K3.1 Pro HighSpeed" },
      { id: "kimi-k3.2-flash", name: "Kimi K3.2 Flash" },
      { id: "kimi-k3", name: "Kimi K3" },
    ]);
    for (const model of config.models) {
      expect(model).toMatchObject({
        reasoning: true,
        input: ["text", "image"],
      });
      expect(model.contextWindow).toBeGreaterThan(0);
      expect(model.maxTokens).toBeGreaterThan(0);
    }
    expect(submitted).not.toHaveProperty("piActivateModelId");
  });

  it("requires a preset's API key under the field itself", async () => {
    const onSubmit = vi.fn();
    render(
      <PiProviderForm
        appId="pi"
        submitLabel="Save preset"
        onSubmit={onSubmit}
        onCancel={() => {}}
      />,
    );

    fireEvent.click(screen.getByText("Kimi", { selector: "span" }));
    await expectSaveBlocked(
      screen.getByRole("button", { name: "Save preset" }),
      onSubmit,
      "pi-api-key",
      "providerForm.validation.apiKeyRequired",
    );
  });

  const missing = () =>
    Object.fromEntries(
      ["pi-api-key", "pi-provider-base-url", "pi-add-model"].map((field) => [
        field,
        document.getElementById(`${field}-error`),
      ]),
    );

  // 没填的项等点了保存再一起标红；Pi 的自定义卡可以不带 Key，omp 的后端不收没有 Key 的
  it.each([
    ["pi", false],
    ["omp", true],
    ["stepcode", true],
  ] as const)(
    "lists every unfilled field of a blank %s card at once",
    async (appId, needsApiKey) => {
      const onSubmit = vi.fn();
      render(
        <PiProviderForm
          appId={appId}
          submitLabel="Save blank"
          onSubmit={onSubmit}
          onCancel={() => {}}
        />,
      );
      expect(
        screen.queryByText("providerForm.validation.urlRequired"),
      ).not.toBeInTheDocument();

      await expectSaveBlocked(
        screen.getByRole("button", { name: "Save blank" }),
        onSubmit,
        "pi-provider-key",
        "opencode.providerKeyRequired",
      );
      expect(
        screen.getByText("providerForm.fillSupplierName"),
      ).toBeInTheDocument();
      const errors = missing();
      expect(errors["pi-provider-base-url"]).toHaveTextContent(
        "providerForm.validation.urlRequired",
      );
      expect(errors["pi-add-model"]).toHaveTextContent(
        "opencode.modelsRequired",
      );
      expect(Boolean(errors["pi-api-key"])).toBe(needsApiKey);
    },
  );

  it("marks the other unfilled fields when the website URL is malformed too", async () => {
    render(
      <PiProviderForm
        appId="pi"
        submitLabel="Save"
        onSubmit={vi.fn()}
        onCancel={() => {}}
      />,
    );
    fireEvent.change(screen.getByLabelText("provider.websiteUrl"), {
      target: { value: "not a url" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(
      await screen.findByText("opencode.providerKeyRequired"),
    ).toBeInTheDocument();
  });

  // omp 的 validate_provider：有模型时节点自己要有地址和 Key，编辑也一样；auth 为 none 时不用 Key
  it("applies omp's own address and key rules when editing", async () => {
    const onSubmit = vi.fn();
    const edit = (settingsConfig: Record<string, unknown>) =>
      render(
        <PiProviderForm
          appId="omp"
          providerId="gateway"
          submitLabel="Save omp"
          onSubmit={onSubmit}
          onCancel={() => {}}
          initialData={{ name: "Gateway", settingsConfig }}
        />,
      );
    const node = {
      api: "openai-completions",
      baseUrl: "http://localhost:4000/v1",
      models: [completeModel("local")],
    };

    const first = edit({ api: node.api, models: node.models });
    await expectSaveBlocked(
      screen.getByRole("button", { name: "Save omp" }),
      onSubmit,
      "pi-api-key",
      "providerForm.validation.apiKeyRequired",
    );
    expect(missing()["pi-provider-base-url"]).toHaveTextContent(
      "providerForm.validation.urlRequired",
    );
    first.unmount();

    edit({ ...node, auth: "none" });
    fireEvent.click(screen.getByRole("button", { name: "Save omp" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
  });

  it("sends an unreadable config back to the editor instead of saving", async () => {
    const onSubmit = vi.fn();
    render(
      <PiProviderForm
        appId="omp"
        providerId="gateway"
        submitLabel="Save omp"
        onSubmit={onSubmit}
        onCancel={() => {}}
        initialData={{
          name: "Gateway",
          settingsConfig: {
            api: "openai-completions",
            baseUrl: "http://localhost:4000/v1",
            apiKey: "key",
            models: [completeModel("local")],
          },
        }}
      />,
    );
    fireEvent.change(document.getElementById("pi-settings-config")!, {
      target: { value: "providers: [" },
    });
    await expectSaveBlocked(
      screen.getByRole("button", { name: "Save omp" }),
      onSubmit,
      "pi-settings-config",
    );
  });

  it("shows a save failure from the backend at the top of the form", async () => {
    render(
      <PiProviderForm
        appId="pi"
        providerId="gateway"
        submitLabel="Save"
        onSubmit={() =>
          Promise.reject(
            new Error(
              "Pi provider key 'gateway' already exists in models.json",
            ),
          )
        }
        onCancel={() => {}}
        initialData={{ name: "Gateway", settingsConfig: { apiKey: "key" } }}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "opencode.providerKeyDuplicate",
    );
  });

  // #6308: the provider key normalizes to [a-z0-9-] on every change. Running
  // that on marked text erases the composition as it is typed, so the
  // normalization has to wait for the IME to commit (same fix as the Hermes
  // provider ID in #6333).
  it("defers provider key normalization until the IME commits", () => {
    render(
      <PiProviderForm
        appId="pi"
        submitLabel="Save Pi provider"
        onSubmit={vi.fn()}
        onCancel={() => {}}
      />,
    );

    fireEvent.click(
      screen.getByRole("button", { name: "providerPreset.custom" }),
    );
    const providerKeyInput = screen.getByPlaceholderText("my-provider");

    fireEvent.compositionStart(providerKeyInput);
    fireEvent.change(providerKeyInput, { target: { value: "深度求索" } });

    // Normalizing mid-composition would strip every CJK character and leave the
    // field empty while the candidate window is still open.
    expect(providerKeyInput).toHaveValue("深度求索");

    fireEvent.compositionEnd(providerKeyInput, {
      data: "深度求索-Key",
      target: { value: "深度求索-Key" },
    });

    // Normalization still applies once, to the committed value.
    expect(providerKeyInput).toHaveValue("-key");
  });

  it("supports Step Code presets, JSON editor, and rejects reserved 'step' provider key", async () => {
    const onSubmit = vi.fn();
    render(
      <PiProviderForm
        appId="stepcode"
        submitLabel="Save Step Code provider"
        onSubmit={onSubmit}
        onCancel={() => {}}
      />,
    );

    expect(
      screen.getByText("OpenAI API", { selector: "span" }),
    ).toBeInTheDocument();

    fireEvent.click(
      screen.getByRole("button", { name: "providerPreset.custom" }),
    );
    const jsonEditor = screen.getByLabelText(
      "provider.configJson",
    ) as HTMLTextAreaElement;
    expect(jsonEditor).toBeInTheDocument();
    expect(() => JSON.parse(jsonEditor.value)).not.toThrow();

    fireEvent.change(screen.getByPlaceholderText("my-provider"), {
      target: { value: "step" },
    });
    expect(
      screen.getByText("stepcode.errors.reservedStepKey"),
    ).toBeInTheDocument();

    fireEvent.change(screen.getByPlaceholderText("provider.namePlaceholder"), {
      target: { value: "Custom Step" },
    });
    await expectSaveBlocked(
      screen.getByRole("button", { name: "Save Step Code provider" }),
      onSubmit,
      "pi-provider-key",
      "stepcode.errors.reservedStepKey",
    );
  });

  it("directs Step Plan sign-in to the Authorization Center without creating a duplicate provider", () => {
    const onManageAuthAccounts = vi.fn();
    const onSubmit = vi.fn();
    render(
      <PiProviderForm
        appId="stepcode"
        submitLabel="Save Step Code provider"
        onSubmit={onSubmit}
        onCancel={() => {}}
        onManageAuthAccounts={onManageAuthAccounts}
      />,
    );
    fireEvent.click(screen.getByText("stepcode.official.presetName"));
    expect(
      screen.queryByPlaceholderText("my-provider"),
    ).not.toBeInTheDocument();
    fireEvent.click(
      screen.getByRole("button", { name: "前往授权中心管理账号" }),
    );
    expect(onManageAuthAccounts).toHaveBeenCalledWith("stepcode_oauth");
    expect(onSubmit).not.toHaveBeenCalled();
  });

  describe("model order and default-model sync", () => {
    const orderedConfig = {
      name: "Ordered provider",
      api: "openai-completions",
      baseUrl: "https://api.example.com/v1",
      models: [
        completeModel("model-a", "Model A"),
        completeModel("model-b", "Model B"),
      ],
    };

    function renderOrderedProvider(
      initialData: Partial<ProviderFormProps["initialData"]> = {},
    ) {
      const onSubmit = vi.fn().mockResolvedValue(undefined);
      const { queryClient } = render(
        <PiProviderForm
          appId="pi"
          providerId="ordered-provider"
          submitLabel="Save ordered provider"
          onSubmit={onSubmit}
          onCancel={() => {}}
          initialData={{
            name: "Ordered provider",
            settingsConfig: orderedConfig,
            ...initialData,
          }}
        />,
      );
      return { onSubmit, queryClient };
    }

    beforeEach(() => {
      toastWarning.mockClear();
    });

    it("gives every model row a grip handle without making the inline controls sortable", () => {
      renderOrderedProvider();

      const section = document.querySelector(
        "#pi-models-section",
      ) as HTMLElement;
      const handles = within(section).getAllByRole("button", {
        name: "provider.dragHandle",
      });
      expect(handles).toHaveLength(2);
      for (const handle of handles) {
        expect(handle).toHaveAttribute("type", "button");
        expect(handle).toHaveAttribute("aria-roledescription", "sortable");
        expect(handle).toHaveAttribute("tabindex", "0");
      }

      // The sortable attributes live on the handles only: inputs, switches and
      // the details toggles inside the rows keep their native behaviour.
      expect(
        section.querySelectorAll('[aria-roledescription="sortable"]'),
      ).toHaveLength(handles.length);
      for (const control of [
        ...within(section).getAllByLabelText("pi.form.modelId"),
        ...within(section).getAllByLabelText("pi.form.modelName"),
        ...within(section).getAllByRole("button", {
          name: "pi.form.removeModel",
        }),
        ...within(section).getAllByRole("button", {
          name: "展开或收起模型详情",
        }),
        within(section).getByRole("switch", {
          name: "pi.form.defaultModelSync",
        }),
      ]) {
        expect(control).not.toHaveAttribute("aria-roledescription");
      }

      // The drag surface is the model section only, never the whole form.
      const form = document.querySelector("#provider-form") as HTMLElement;
      expect(
        form.querySelectorAll('[aria-roledescription="sortable"]'),
      ).toHaveLength(handles.length);
      expect(form).toContainElement(section);
    });

    it("reorders with the keyboard handle and saves the preview order with inline edits", async () => {
      const user = userEvent.setup();
      const onSubmit = vi.fn().mockResolvedValue(undefined);
      render(
        <PiProviderForm
          appId="pi"
          providerId="managed"
          submitLabel="Save order"
          onSubmit={onSubmit}
          onCancel={() => {}}
          initialData={{
            name: "Managed",
            settingsConfig: { models: [{ id: "a" }, { id: "b" }] },
          }}
        />,
      );
      const handles = screen.getAllByRole("button", {
        name: "provider.dragHandle",
      });
      expect(handles).toHaveLength(2);
      // jsdom has no layout. Give the real keyboard sensor two distinct
      // targets: the sortable node is SortablePiModelRow's wrapper, which sits
      // three levels above the grip handle (handle -> left controls -> row toolbar -> SortablePiModelRow).
      handles.forEach((handle, index) => {
        handle.parentElement!.parentElement!.parentElement!.getBoundingClientRect =
          () => new DOMRect(0, 48 * index, 360, 40);
      });
      fireEvent.change(screen.getAllByLabelText("pi.form.modelId")[0], {
        target: { value: "edited" },
      });
      fireEvent.click(
        screen.getAllByRole("button", { name: "展开或收起模型详情" })[0],
      );
      await user.click(screen.getByLabelText("pi.form.reasoning"));
      handles[0].focus();
      await user.keyboard("[Space][ArrowDown][Space]");
      const expected = [{ id: "b" }, { id: "edited", reasoning: true }];
      const editor = screen.getByLabelText(
        "provider.configJson",
      ) as HTMLTextAreaElement;
      await waitFor(() =>
        expect(JSON.parse(editor.value).models).toEqual(expected),
      );
      // The reordered row keeps its expanded details and inline edits.
      expect(screen.getByLabelText("pi.form.reasoning")).toBeChecked();
      fireEvent.click(screen.getByRole("button", { name: "Save order" }));
      await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
      expect(
        JSON.parse(onSubmit.mock.calls[0][0].settingsConfig).models,
      ).toEqual(expected);
    });

    it("saves the model order as listed and keeps the default-model switch off unless enabled", async () => {
      const user = userEvent.setup();
      const { onSubmit } = renderOrderedProvider();
      const syncRequests: { id: string }[] = [];
      server.use(
        http.post(
          `${TAURI_ENDPOINT}/sync_pi_native_default`,
          async ({ request }) => {
            syncRequests.push((await request.json()) as { id: string });
            return HttpResponse.json(null);
          },
        ),
      );

      const syncSwitch = screen.getByRole("switch", {
        name: "pi.form.defaultModelSync",
      });
      expect(syncSwitch).not.toBeChecked();
      const helpButton = screen.getByRole("button", {
        name: "pi.form.defaultModelSync",
      });
      expect(helpButton).toBeInTheDocument();
      expect(screen.getByText("pi.form.defaultModelSyncHint")).toHaveClass(
        "sr-only",
      );

      fireEvent.click(
        screen.getByRole("button", { name: "Save ordered provider" }),
      );
      await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
      expect(
        JSON.parse(onSubmit.mock.calls[0][0].settingsConfig).models.map(
          (model: { id: string }) => model.id,
        ),
      ).toEqual(["model-a", "model-b"]);
      expect(onSubmit.mock.calls[0][0].meta).toBeUndefined();
      expect(syncRequests).toEqual([]);

      await user.click(syncSwitch);
      expect(syncSwitch).toBeChecked();
      fireEvent.click(
        screen.getByRole("button", { name: "Save ordered provider" }),
      );
      await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(2));
      expect(onSubmit.mock.calls[1][0]).toMatchObject({
        providerKey: "ordered-provider",
        meta: { piDefaultModelSync: true },
      });
      // waitFor passes the moment the list is non-empty, so a second request
      // queued behind the first would slip past it: let the pending work settle
      // before counting.
      await waitFor(() => expect(syncRequests.length).toBeGreaterThan(0));
      await act(async () => {
        await new Promise((resolve) => setTimeout(resolve, 0));
      });
      expect(syncRequests).toEqual([{ id: "ordered-provider" }]);
      expect(toastWarning).not.toHaveBeenCalled();
      expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    });

    // The provider mutations invalidate the Pi caches before the form sends its
    // sync request, and that request is the only write to Pi's settings.json:
    // the cached default provider must be refreshed once it has settled, or
    // removing the saved provider right away misses the default-provider warning.
    it("refreshes the cached Pi default provider once the default-model sync has settled", async () => {
      const user = userEvent.setup();
      const { onSubmit, queryClient } = renderOrderedProvider();
      const syncRequests: { id: string }[] = [];
      let settleSync = () => {};
      const syncSettled = new Promise<void>((resolve) => {
        settleSync = resolve;
      });
      server.use(
        http.post(
          `${TAURI_ENDPOINT}/sync_pi_native_default`,
          async ({ request }) => {
            syncRequests.push((await request.json()) as { id: string });
            await syncSettled;
            return HttpResponse.json(null);
          },
        ),
      );
      const invalidateQueries = vi.spyOn(queryClient, "invalidateQueries");

      fireEvent.click(
        screen.getByRole("button", { name: "Save ordered provider" }),
      );
      await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
      await act(async () => {});
      // Switch off: nothing was synced, so nothing needs refreshing.
      expect(syncRequests).toEqual([]);
      expect(invalidateQueries).not.toHaveBeenCalled();

      await user.click(
        screen.getByRole("switch", { name: "pi.form.defaultModelSync" }),
      );
      fireEvent.click(
        screen.getByRole("button", { name: "Save ordered provider" }),
      );
      await waitFor(() => expect(syncRequests).toHaveLength(1));
      // The request is still in flight: the cache must keep describing the
      // old default until the sync has settled.
      expect(invalidateQueries).not.toHaveBeenCalled();

      await act(async () => {
        settleSync();
      });
      await waitFor(() =>
        expect(invalidateQueries).toHaveBeenCalledWith({
          queryKey: piKeys.currentState,
        }),
      );
      // Only the current-state entry: the provider list is not refreshed again.
      expect(invalidateQueries).toHaveBeenCalledTimes(1);
      expect(toastWarning).not.toHaveBeenCalled();
    });

    it("drops a previously saved flag when the switch is turned off", async () => {
      const user = userEvent.setup();
      const { onSubmit } = renderOrderedProvider({
        meta: { isPartner: true, piDefaultModelSync: true },
      });
      const syncRequests: { id: string }[] = [];
      server.use(
        http.post(
          `${TAURI_ENDPOINT}/sync_pi_native_default`,
          async ({ request }) => {
            syncRequests.push((await request.json()) as { id: string });
            return HttpResponse.json(null);
          },
        ),
      );

      const syncSwitch = screen.getByRole("switch", {
        name: "pi.form.defaultModelSync",
      });
      expect(syncSwitch).toBeChecked();
      await user.click(syncSwitch);
      expect(syncSwitch).not.toBeChecked();

      fireEvent.click(
        screen.getByRole("button", { name: "Save ordered provider" }),
      );
      await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
      expect(onSubmit.mock.calls[0][0].meta).toEqual({ isPartner: true });
      expect(syncRequests).toEqual([]);
    });

    it("warns about a failed default-model sync without reporting the save as failed", async () => {
      const user = userEvent.setup();
      const { onSubmit } = renderOrderedProvider();
      server.use(
        http.post(`${TAURI_ENDPOINT}/sync_pi_native_default`, () =>
          HttpResponse.text("Pi settings file is not valid JSON/JSONC", {
            status: 500,
          }),
        ),
      );

      await user.click(
        screen.getByRole("switch", { name: "pi.form.defaultModelSync" }),
      );
      fireEvent.click(
        screen.getByRole("button", { name: "Save ordered provider" }),
      );

      await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
      await waitFor(() =>
        expect(toastWarning).toHaveBeenCalledWith(
          "pi.form.defaultModelSyncFailed",
          {
            description: "pi.form.defaultModelSyncFailedHint",
            closeButton: true,
          },
        ),
      );
      expect(screen.queryByRole("alert")).not.toBeInTheDocument();
      expect(
        screen.getByRole("button", { name: "Save ordered provider" }),
      ).toBeEnabled();
    });

    it("turns the default-model switch back off when another preset is selected", async () => {
      const user = userEvent.setup();
      render(
        <PiProviderForm
          appId="pi"
          submitLabel="Save preset"
          onSubmit={() => {}}
          onCancel={() => {}}
        />,
      );
      const syncSwitch = screen.getByRole("switch", {
        name: "pi.form.defaultModelSync",
      });
      await user.click(syncSwitch);
      expect(syncSwitch).toBeChecked();

      fireEvent.click(screen.getByText("Kimi", { selector: "span" }));

      expect(
        screen.getByRole("switch", { name: "pi.form.defaultModelSync" }),
      ).not.toBeChecked();
    });

    it("disables and hides the grip handle when there is only one model", () => {
      renderOrderedProvider({
        settingsConfig: {
          ...orderedConfig,
          models: [completeModel("model-only", "Only Model")],
        },
      });

      const handle = screen.getByRole("button", {
        name: "provider.dragHandle",
      });
      expect(handle).toBeDisabled();
      expect(handle).toHaveClass("disabled:invisible");
    });

    // omp shares this form but was never part of the drag-reorder design, and
    // the switch writes Pi's own settings.json: its model section must stay
    // exactly as it was, with no handle and no switch to drag or sync.
    it("keeps omp's model list free of handles and the default-model switch", async () => {
      const onSubmit = vi.fn().mockResolvedValue(undefined);
      const syncRequests: { id: string }[] = [];
      server.use(
        http.post(
          `${TAURI_ENDPOINT}/sync_pi_native_default`,
          async ({ request }) => {
            syncRequests.push((await request.json()) as { id: string });
            return HttpResponse.json(null);
          },
        ),
      );

      render(
        <PiProviderForm
          appId="omp"
          providerId="gateway"
          submitLabel="Save omp provider"
          onSubmit={onSubmit}
          onCancel={() => {}}
          initialData={{
            name: "gateway",
            meta: { piDefaultModelSync: true },
            settingsConfig: {
              baseUrl: "https://gateway.example.com/v1",
              api: "openai-completions",
              apiKey: "literal-key",
              models: [{ id: "model-a" }, { id: "model-b" }],
            },
          }}
        />,
      );

      expect(
        screen.queryByRole("button", { name: "provider.dragHandle" }),
      ).not.toBeInTheDocument();
      expect(
        screen.queryByRole("switch", { name: "pi.form.defaultModelSync" }),
      ).not.toBeInTheDocument();
      expect(
        document.querySelectorAll('[aria-roledescription="sortable"]'),
      ).toHaveLength(0);
      // The models themselves are still listed and editable.
      expect(screen.getAllByLabelText("pi.form.modelId")).toHaveLength(2);

      fireEvent.click(
        screen.getByRole("button", { name: "Save omp provider" }),
      );
      await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
      expect(syncRequests).toEqual([]);
    });
  });
});
