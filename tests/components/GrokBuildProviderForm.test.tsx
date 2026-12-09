import { fireEvent, screen, waitFor } from "@testing-library/react";
import { renderWithQueryClient as render } from "../utils/testQueryClient";
import userEvent from "@testing-library/user-event";
import { parse as parseToml } from "smol-toml";
import { afterEach, describe, expect, it, vi } from "vitest";
import { authApi, settingsApi } from "@/lib/api";
import { toast } from "@/lib/toast";
import { GrokBuildProviderForm } from "@/components/providers/forms/GrokBuildProviderForm";

vi.mock("@/components/JsonEditor", () => ({
  default: ({
    value,
    onChange,
  }: {
    value: string;
    onChange: (value: string) => void;
  }) => (
    <textarea
      aria-label="raw-config"
      value={value}
      onChange={(event) => onChange(event.target.value)}
    />
  ),
}));

describe("GrokBuildProviderForm", () => {
  it("offers curated Grok Build presets and applies one", async () => {
    const user = userEvent.setup();
    const { container } = render(
      <GrokBuildProviderForm
        submitLabel="Save"
        onSubmit={() => {}}
        onCancel={() => {}}
      />,
    );

    // 国产官方直连（cn_official）不在 Grok Build 预设列表里
    expect(screen.queryByRole("button", { name: /BytePlus/ })).toBeNull();
    expect(screen.queryByRole("button", { name: /Kimi/ })).toBeNull();

    await user.click(screen.getByRole("button", { name: /PatewayAI/ }));

    const baseUrlInput =
      container.querySelector<HTMLInputElement>("#codexBaseUrl");
    const nameInput =
      container.querySelector<HTMLInputElement>('input[name="name"]');
    expect(baseUrlInput?.value).toBe("https://api.pateway.ai/v1");
    expect(nameInput?.value).toBe("PatewayAI");
  });

  it("points the get-API-key link at the preset's apiKeyUrl", async () => {
    const user = userEvent.setup();
    const { container } = render(
      <GrokBuildProviderForm
        submitLabel="Save"
        onSubmit={() => {}}
        onCancel={() => {}}
      />,
    );

    await user.click(screen.getByRole("button", { name: /88API/ }));

    const websiteInput = container.querySelector<HTMLInputElement>(
      'input[name="websiteUrl"]',
    );
    expect(websiteInput?.value).toBe("https://88api.net");
    expect(screen.getByRole("link", { name: /API Key/ })).toHaveAttribute(
      "href",
      "https://88api.net/sign-up?aff=HSGY",
    );
  });

  it("submits a complete config.toml payload with Grok defaults", async () => {
    const user = userEvent.setup();
    const onSubmit = vi.fn();
    const { container } = render(
      <GrokBuildProviderForm
        submitLabel="Save"
        onSubmit={onSubmit}
        onCancel={() => {}}
      />,
    );

    const nameInput =
      container.querySelector<HTMLInputElement>('input[name="name"]');
    const baseUrlInput =
      container.querySelector<HTMLInputElement>("#codexBaseUrl");
    expect(nameInput).not.toBeNull();
    expect(baseUrlInput).not.toBeNull();

    fireEvent.change(nameInput!, { target: { value: "Example Relay" } });
    fireEvent.change(baseUrlInput!, {
      target: { value: "https://relay.example.com/v1" },
    });
    fireEvent.change(screen.getByLabelText("API Key"), {
      target: { value: "secret-key" },
    });
    await user.click(screen.getByRole("button", { name: "Save" }));

    expect(onSubmit).toHaveBeenCalledTimes(1);
    const submitted = onSubmit.mock.calls[0][0];
    expect(submitted.icon).toBe("");
    const settings = JSON.parse(submitted.settingsConfig);
    const config = parseToml(settings.config) as any;

    expect(config.models.default).toBe("grok-4.7");
    expect(config.model["grok-4.7"]).toEqual({
      model: "grok-4.7",
      base_url: "https://relay.example.com/v1",
      name: "Example Relay",
      api_key: "secret-key",
      api_backend: "responses",
      context_window: 500000,
    });
  });

  it("uses the Codex-style advanced section without redundant Grok fields", () => {
    const { container } = render(
      <GrokBuildProviderForm
        submitLabel="Save"
        onSubmit={() => {}}
        onCancel={() => {}}
      />,
    );

    expect(container.querySelector("#grokbuild-profile")).toBeNull();
    expect(container.querySelector("#grokbuild-api-backend")).toBeNull();
    expect(screen.getByText("高级选项")).toBeInTheDocument();
    expect(container.querySelector("#grokbuild-context-window")).toHaveValue(
      500000,
    );
    // 默认的 Responses 格式不再把高级区自动展开。
    expect(screen.queryByText("上游格式")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: /高级选项/ }));
    expect(screen.getByText("上游格式")).toBeInTheDocument();
  });

  it("keeps the Grok client on Responses when the upstream uses Chat", async () => {
    const user = userEvent.setup();
    const onSubmit = vi.fn();
    const configToml = `[models]
default = "grok-4.5"

[model."grok-4.5"]
model = "grok-4.5"
base_url = "https://relay.example.com/v1"
name = "Chat Relay"
api_key = "secret-key"
api_backend = "chat_completions"
context_window = 500000
`;
    render(
      <GrokBuildProviderForm
        providerId="chat-relay"
        submitLabel="Save"
        onSubmit={onSubmit}
        onCancel={() => {}}
        initialData={{
          name: "Chat Relay",
          category: "custom",
          settingsConfig: { config: configToml },
          meta: { apiFormat: "openai_chat" },
        }}
      />,
    );

    await user.click(screen.getByRole("button", { name: "Save" }));

    expect(onSubmit).toHaveBeenCalledTimes(1);
    const submitted = onSubmit.mock.calls[0][0];
    const settings = JSON.parse(submitted.settingsConfig);
    const config = parseToml(settings.config) as any;
    expect(submitted.meta.apiFormat).toBe("openai_chat");
    const selected = config.model[config.models.default];
    expect(selected.api_backend).toBe("responses");
    expect(selected.model).toBe("grok-4.5");
    expect(selected.base_url).toBe("https://relay.example.com/v1");
  });

  it("renders localized validation feedback for malformed TOML", async () => {
    const onSubmit = vi.fn();
    render(
      <GrokBuildProviderForm
        submitLabel="Save"
        onSubmit={onSubmit}
        onCancel={() => {}}
      />,
    );

    fireEvent.change(screen.getByLabelText("raw-config"), {
      target: { value: "[models" },
    });

    expect(screen.getByText(/Invalid config\.toml:/)).toBeInTheDocument();
    expect(onSubmit).not.toHaveBeenCalled();
  });

  it("loads edit-mode values and does not resubmit stale custom endpoints", async () => {
    const user = userEvent.setup();
    const onSubmit = vi.fn();
    const config = `[models]
default = "existing-profile"

[model."existing-profile"]
model = "grok-upstream"
base_url = "https://existing.example.com/v1"
name = "Existing Relay"
api_key = "existing-key"
api_backend = "responses"
context_window = 250000
`;
    const { container } = render(
      <GrokBuildProviderForm
        providerId="existing-provider"
        submitLabel="Save"
        onSubmit={onSubmit}
        onCancel={() => {}}
        initialData={{
          name: "Existing Relay",
          settingsConfig: { config },
          meta: {
            custom_endpoints: {
              "https://deleted.example.com/v1": {
                url: "https://deleted.example.com/v1",
                addedAt: 1,
              },
            },
          },
        }}
      />,
    );

    expect(container.querySelector("#grokbuild-profile")).toBeNull();
    expect(
      container.querySelector<HTMLInputElement>("#codexDefaultModel")?.value,
    ).toBe("grok-upstream");
    expect(
      container.querySelector<HTMLInputElement>("#codexBaseUrl")?.value,
    ).toBe("https://existing.example.com/v1");

    await user.click(screen.getByRole("button", { name: "Save" }));

    expect(onSubmit).toHaveBeenCalledTimes(1);
    expect(onSubmit.mock.calls[0][0].meta.custom_endpoints).toBeUndefined();
  });

  it("keeps the xAI account bound to an official card when saving", async () => {
    const user = userEvent.setup();
    const onSubmit = vi.fn();
    render(
      <GrokBuildProviderForm
        providerId="grok-official-2"
        submitLabel="Save"
        onSubmit={onSubmit}
        onCancel={() => {}}
        initialData={{
          name: "Grok Official (a@example.com)",
          category: "official",
          settingsConfig: { config: "" },
          meta: {
            authBinding: {
              source: "managed_account",
              authProvider: "xai_oauth",
              accountId: "user-a",
            },
          },
        }}
      />,
    );

    // 官方卡显示登录方式选择，不显示 API Key / 模型等字段
    expect(screen.getByRole("combobox", { name: "登录方式" })).toBeTruthy();
    expect(document.querySelector("#codexBaseUrl")).toBeNull();
    // 这台电脑的授权中心里没有这个号：照样显示出来，不悄悄改成跟随 Grok CLI 登录
    expect(await screen.findByText("不在这台电脑上的账号")).toBeTruthy();

    await user.click(screen.getByRole("button", { name: "Save" }));

    expect(onSubmit).toHaveBeenCalledTimes(1);
    const submitted = onSubmit.mock.calls[0][0];
    expect(submitted.presetCategory).toBe("official");
    expect(submitted.meta.authBinding).toEqual({
      source: "managed_account",
      authProvider: "xai_oauth",
      accountId: "user-a",
    });
  });

  it("leaves an unbound official card following the Grok CLI sign-in", async () => {
    const user = userEvent.setup();
    const onSubmit = vi.fn();
    render(
      <GrokBuildProviderForm
        providerId="grokbuild-official"
        submitLabel="Save"
        onSubmit={onSubmit}
        onCancel={() => {}}
        initialData={{
          name: "Grok Official",
          category: "official",
          settingsConfig: { config: "" },
        }}
      />,
    );

    expect(screen.getByText("跟随 Grok CLI 登录")).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "Save" }));

    expect(onSubmit).toHaveBeenCalledTimes(1);
    expect(onSubmit.mock.calls[0][0].meta?.authBinding).toBeUndefined();
  });

  // #6427 复用 Codex 表单时把 Codex 专属文案原样带进了 Grok Build 表单。
  // 按 appId 分流后，Grok 表单不得再出现 Codex 字样或不适用条款（模型映射）。
  it("uses Grok-specific copy for the model field and collapsed advanced section", async () => {
    const user = userEvent.setup();
    const configToml = `[models]
default = "grok-4.5"

[model."grok-4.5"]
model = "grok-4.5"
base_url = "https://relay.example.com/v1"
name = "Chat Relay"
api_key = "secret-key"
api_backend = "chat_completions"
context_window = 500000
`;
    const { container } = render(
      <GrokBuildProviderForm
        providerId="chat-relay"
        submitLabel="Save"
        onSubmit={() => {}}
        onCancel={() => {}}
        initialData={{
          name: "Chat Relay",
          category: "custom",
          settingsConfig: { config: configToml },
          meta: { apiFormat: "openai_chat" },
        }}
      />,
    );

    const modelInput =
      container.querySelector<HTMLInputElement>("#codexDefaultModel");
    expect(modelInput?.placeholder).toBe("例如: grok-4.7");
    expect(screen.getByText(/Grok Build 默认请求的模型/)).toBeInTheDocument();
    expect(screen.queryByText(/Codex 默认请求的模型/)).toBeNull();
    // Grok 没有模型映射目录，不应出现"映射第一行"条款
    expect(screen.queryByText(/映射第一行/)).toBeNull();

    // Chat 格式且无已配置高级值时高级区默认折叠，折叠时不再挂说明小字
    expect(screen.queryByText(/思考能力与自定义 User-Agent/)).toBeNull();

    await user.click(screen.getByRole("button", { name: /高级选项/ }));
    expect(
      screen.getByText(/把请求中的 reasoning effort 转成上游 Chat 参数/),
    ).toBeInTheDocument();
    expect(screen.queryByText(/Codex 的 reasoning\.effort/)).toBeNull();
  });

  it("uses Grok-specific copy for the max output tokens hint", () => {
    const configToml = `[models]
default = "grok-4.5"

[model."grok-4.5"]
model = "grok-4.5"
base_url = "https://relay.example.com/v1"
name = "Anthropic Relay"
api_key = "secret-key"
api_backend = "messages"
context_window = 500000
`;
    render(
      <GrokBuildProviderForm
        providerId="anthropic-relay"
        submitLabel="Save"
        onSubmit={() => {}}
        onCancel={() => {}}
        initialData={{
          name: "Anthropic Relay",
          category: "custom",
          settingsConfig: { config: configToml },
          meta: { apiFormat: "anthropic" },
        }}
      />,
    );

    // 说明在「?」里（读屏副本一直在页面上），页面上只留超限会 400 的提醒。
    expect(
      screen.getByText(/^默认上限 32000，思考也算在内/),
    ).toBeInTheDocument();
    expect(screen.queryByText(/^Codex 不带输出上限/)).toBeNull();
    expect(
      screen.getByText("不要超过模型或网关的真实输出上限，否则会返回 400。"),
    ).toBeInTheDocument();
  });

  it("preserves and submits grokDesktopAccountId on official cards", async () => {
    const user = userEvent.setup();
    const onSubmit = vi.fn();
    render(
      <GrokBuildProviderForm
        providerId="grokbuild-official"
        submitLabel="Save"
        onSubmit={onSubmit}
        onCancel={() => {}}
        initialData={{
          name: "Grok Official",
          category: "official",
          settingsConfig: { config: "" },
          meta: {
            grokDesktopAccountId: "grok|user_desktop_1",
          },
        }}
      />,
    );

    expect(
      screen.getByLabelText("联动 Grok Build Desktop 账号"),
    ).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Save" }));
    expect(onSubmit).toHaveBeenCalledWith(
      expect.objectContaining({
        presetCategory: "official",
        meta: expect.objectContaining({
          grokDesktopAccountId: "grok|user_desktop_1",
        }),
      }),
    );
  });

  it("submits grokDesktopByokSync and explicit multi-provider BYOK settings on custom cards", async () => {
    const user = userEvent.setup();
    const onSubmit = vi.fn();
    const { container } = render(
      <GrokBuildProviderForm
        submitLabel="Save"
        onSubmit={onSubmit}
        onCancel={() => {}}
      />,
    );

    const nameInput =
      container.querySelector<HTMLInputElement>('input[name="name"]')!;
    const baseUrlInput =
      container.querySelector<HTMLInputElement>("#codexBaseUrl")!;
    fireEvent.change(nameInput, { target: { value: "BYOK Relay" } });
    fireEvent.change(baseUrlInput, {
      target: { value: "https://relay.example.com/v1" },
    });
    fireEvent.change(screen.getByLabelText("API Key"), {
      target: { value: "secret-key" },
    });

    await user.click(
      screen.getByRole("switch", {
        name: "同步 Grok Build Desktop BYOK 配置",
      }),
    );
    await user.click(
      screen.getByRole("switch", {
        name: /自定义多厂商 BYOK/,
      }),
    );
    await user.click(screen.getByRole("switch", { name: "Anthropic Claude" }));
    fireEvent.change(screen.getByLabelText("Desktop Claude API Key"), {
      target: { value: "sk-ant-desktop" },
    });
    fireEvent.change(screen.getByLabelText(/Desktop 自定义模型列表/), {
      target: { value: "grok-4.7, claude-sonnet-4-6" },
    });

    await user.click(screen.getByRole("button", { name: "Save" }));
    expect(onSubmit).toHaveBeenCalledWith(
      expect.objectContaining({
        meta: expect.objectContaining({
          grokDesktopByokSync: true,
          grokDesktopByok: expect.objectContaining({
            useClaudeKey: true,
            claudeKey: "sk-ant-desktop",
            customModels: ["grok-4.7", "claude-sonnet-4-6"],
          }),
        }),
      }),
    );
  });

  describe("Desktop BYOK quick actions and validation", () => {
    afterEach(() => {
      delete (window as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
      vi.restoreAllMocks();
    });

    it("auto-enables Desktop BYOK sync on new custom cards when Desktop is detected", async () => {
      const user = userEvent.setup();
      const onSubmit = vi.fn();
      (window as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__ = {};
      vi.spyOn(settingsApi, "getGrokBuildDesktopStatus").mockResolvedValue({
        supported: true,
        installed: true,
        version: "3.33.38",
        installPath: "D:\\GrokBuild\\Cursor.exe",
        dataDirExists: true,
      });

      const { container } = render(
        <GrokBuildProviderForm
          submitLabel="Save"
          onSubmit={onSubmit}
          onCancel={() => {}}
        />,
      );

      const syncSwitch = screen.getByRole("switch", {
        name: "同步 Grok Build Desktop BYOK 配置",
      });
      await waitFor(() =>
        expect(syncSwitch).toHaveAttribute("aria-checked", "true"),
      );

      const nameInput =
        container.querySelector<HTMLInputElement>('input[name="name"]')!;
      const baseUrlInput =
        container.querySelector<HTMLInputElement>("#codexBaseUrl")!;
      fireEvent.change(nameInput, { target: { value: "Auto BYOK Relay" } });
      fireEvent.change(baseUrlInput, {
        target: { value: "https://relay.example.com/v1" },
      });
      fireEvent.change(screen.getByLabelText("API Key"), {
        target: { value: "sk-auto-byok" },
      });

      await user.click(screen.getByRole("button", { name: "Save" }));
      expect(onSubmit).toHaveBeenCalledWith(
        expect.objectContaining({
          meta: expect.objectContaining({
            grokDesktopByokSync: true,
          }),
        }),
      );
    });

    it("supports auto-mapping summary and immediate write for Claude models", async () => {
      const user = userEvent.setup();
      const saveSpy = vi
        .spyOn(authApi, "grokbuildDesktopSaveByok")
        .mockResolvedValue(undefined);
      const { container } = render(
        <GrokBuildProviderForm
          submitLabel="Save"
          onSubmit={() => {}}
          onCancel={() => {}}
        />,
      );

      const baseUrlInput =
        container.querySelector<HTMLInputElement>("#codexBaseUrl")!;
      const modelInput =
        container.querySelector<HTMLInputElement>("#codexDefaultModel")!;
      fireEvent.change(baseUrlInput, {
        target: { value: "https://relay.example.com/v1" },
      });
      fireEvent.change(screen.getByLabelText("API Key"), {
        target: { value: "sk-claude-relay" },
      });
      fireEvent.change(modelInput, {
        target: { value: "claude-sonnet-4-6" },
      });

      await user.click(
        screen.getByRole("switch", {
          name: "同步 Grok Build Desktop BYOK 配置",
        }),
      );

      expect(
        screen.getByText(/Claude 通道.*claude-sonnet-4-6/),
      ).toBeInTheDocument();

      await user.click(
        screen.getByRole("button", { name: "立即写入 Desktop" }),
      );

      await waitFor(() =>
        expect(saveSpy).toHaveBeenCalledWith(
          expect.objectContaining({
            claudeKey: "sk-claude-relay",
            useClaudeKey: true,
            useOpenAIKey: false,
            openAIBaseUrl: "https://relay.example.com/v1",
            customModels: ["claude-sonnet-4-6"],
          }),
        ),
      );
    });

    it("warns and blocks immediate write when explicit BYOK toggle is on after loading sealed config", async () => {
      const user = userEvent.setup();
      vi.spyOn(authApi, "grokbuildDesktopGetByok").mockResolvedValue({
        config: {
          openAIKey: "",
          claudeKey: "",
          googleKey: "",
          useOpenAIKey: true,
          useClaudeKey: false,
          useGoogleKey: false,
          openAIBaseUrl: "https://relay.example.com/v1",
          useAzure: false,
          azureBaseUrl: "",
          azureDeployment: "",
          azureApiKey: "",
          useBedrock: false,
          bedrockRegion: "",
          bedrockAccessKey: "",
          bedrockSecretKey: "",
          teamBedrock: false,
          customModels: ["grok-4.7"],
        },
        sealed: true,
        exists: true,
        running: false,
      });
      const saveSpy = vi
        .spyOn(authApi, "grokbuildDesktopSaveByok")
        .mockResolvedValue(undefined);
      const toastErrorSpy = vi
        .spyOn(toast, "error")
        .mockImplementation(() => "");

      render(
        <GrokBuildProviderForm
          submitLabel="Save"
          onSubmit={() => {}}
          onCancel={() => {}}
        />,
      );

      await user.click(
        screen.getByRole("switch", {
          name: "同步 Grok Build Desktop BYOK 配置",
        }),
      );
      await user.click(
        screen.getByRole("switch", {
          name: /自定义多厂商 BYOK/,
        }),
      );

      await user.click(
        screen.getByRole("button", { name: "从本机 Desktop 读取" }),
      );

      await waitFor(() =>
        expect(
          screen.getByText(/本地 OpenAI 密钥已由桌面端加密读取为空/),
        ).toBeInTheDocument(),
      );

      await user.click(
        screen.getByRole("button", { name: "立即写入 Desktop" }),
      );

      expect(saveSpy).not.toHaveBeenCalled();
      expect(toastErrorSpy).toHaveBeenCalled();
    });

    it("preserves plaintext keys while disabling BYOK switches on official cards", async () => {
      const user = userEvent.setup();
      vi.spyOn(authApi, "grokbuildDesktopGetByok").mockResolvedValue({
        config: {
          openAIKey: "sk-keep-plaintext",
          claudeKey: "",
          googleKey: "",
          useOpenAIKey: true,
          useClaudeKey: false,
          useGoogleKey: false,
          openAIBaseUrl: "https://relay.example.com/v1",
          useAzure: false,
          azureBaseUrl: "",
          azureDeployment: "",
          azureApiKey: "",
          useBedrock: false,
          bedrockRegion: "",
          bedrockAccessKey: "",
          bedrockSecretKey: "",
          teamBedrock: false,
          customModels: ["grok-4.7"],
        },
        sealed: false,
        exists: true,
        running: false,
      });
      const saveSpy = vi
        .spyOn(authApi, "grokbuildDesktopSaveByok")
        .mockResolvedValue(undefined);

      render(
        <GrokBuildProviderForm
          providerId="grokbuild-official"
          submitLabel="Save"
          onSubmit={() => {}}
          onCancel={() => {}}
          initialData={{
            name: "Grok Official",
            category: "official",
            settingsConfig: { config: "" },
            meta: { grokDesktopByokSync: true },
          }}
        />,
      );

      await user.click(
        screen.getByRole("button", { name: "立即关闭 Desktop BYOK" }),
      );

      await waitFor(() =>
        expect(saveSpy).toHaveBeenCalledWith(
          expect.objectContaining({
            openAIKey: "sk-keep-plaintext",
            useOpenAIKey: false,
            useClaudeKey: false,
            useGoogleKey: false,
            useAzure: false,
            useBedrock: false,
          }),
        ),
      );
    });
  });
});
