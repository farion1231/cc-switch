import { fireEvent, screen, waitFor } from "@testing-library/react";
import { renderWithQueryClient as render } from "../utils/testQueryClient";
import userEvent from "@testing-library/user-event";
import { parse as parseToml } from "smol-toml";
import { describe, expect, it, vi } from "vitest";
import { GrokBuildProviderForm } from "@/components/providers/forms/GrokBuildProviderForm";
import type { ProviderMeta } from "@/types";
import { expectSaveBlocked } from "../utils/saveBlocked";
import { settingsApi } from "@/lib/api";
import { toast } from "@/lib/toast";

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
      "500000",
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

  it("keeps Chat upstream when meta has no apiFormat (deeplink import)", async () => {
    const user = userEvent.setup();
    const onSubmit = vi.fn();
    const warn = vi.spyOn(toast, "warning");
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
        }}
      />,
    );

    await user.click(screen.getByRole("button", { name: "Save" }));

    expect(onSubmit).toHaveBeenCalledTimes(1);
    const submitted = onSubmit.mock.calls[0][0];
    // config 里的 chat_completions 不能因为 meta 缺格式被静默改成 responses 上游
    expect(submitted.meta.apiFormat).toBe("openai_chat");
    // 保存把 api_backend 改写成 responses、本地路由又没接管时，要提醒开启路由
    await waitFor(() =>
      expect(warn).toHaveBeenCalledWith(expect.stringContaining("本地路由")),
    );
    warn.mockRestore();
  });

  it("keeps the upstream format when editing unrelated config", async () => {
    const user = userEvent.setup();
    const onSubmit = vi.fn();
    // 表单保存过的 Chat 卡：api_backend 是 responses，真实格式只在 meta 里
    const configToml = `[models]
default = "grok-4.5"

[model."grok-4.5"]
model = "grok-4.5"
base_url = "https://relay.example.com/v1"
name = "Chat Relay"
api_key = "secret-key"
api_backend = "responses"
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

    // 只加一段无关的全局设置，上游格式不能被 api_backend 覆盖成 Responses
    fireEvent.change(screen.getByLabelText("raw-config"), {
      target: { value: `${configToml}\n[ui]\ntheme = "dark"\n` },
    });
    await user.click(screen.getByRole("button", { name: "Save" }));

    expect(onSubmit).toHaveBeenCalledTimes(1);
    expect(onSubmit.mock.calls[0][0].meta.apiFormat).toBe("openai_chat");
  });

  it("keeps the upstream format when typing unrelated config key by key", async () => {
    const user = userEvent.setup();
    const onSubmit = vi.fn();
    // 同上：api_backend 是 responses，真实格式只在 meta 里。逐字输入时
    // 中间态 TOML 无效（刚打出 `[`），不能因此把格式覆盖成 Responses。
    const configToml = `[models]
default = "grok-4.5"

[model."grok-4.5"]
model = "grok-4.5"
base_url = "https://relay.example.com/v1"
name = "Chat Relay"
api_key = "secret-key"
api_backend = "responses"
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

    const editor = screen.getByLabelText("raw-config");
    const addition = '\n[ui]\ntheme = "dark"\n';
    for (let i = 1; i <= addition.length; i += 1) {
      fireEvent.change(editor, {
        target: { value: configToml + addition.slice(0, i) },
      });
    }
    await user.click(screen.getByRole("button", { name: "Save" }));

    expect(onSubmit).toHaveBeenCalledTimes(1);
    expect(onSubmit.mock.calls[0][0].meta.apiFormat).toBe("openai_chat");
  });

  it("locks the form and keeps the text as typed while the TOML is broken", async () => {
    const onSubmit = vi.fn();
    const { container } = render(
      <GrokBuildProviderForm
        submitLabel="Save"
        onSubmit={onSubmit}
        onCancel={() => {}}
      />,
    );

    // 刚打开的空表单不该有红字
    expect(screen.queryByText(/Invalid config\.toml:/)).toBeNull();

    const raw = screen.getByLabelText<HTMLTextAreaElement>("raw-config");
    const broken = '[ui]\ntheme = "dark"\n[models';
    fireEvent.change(raw, { target: { value: broken } });

    expect(screen.getByText(/Invalid config\.toml:/)).toBeInTheDocument();
    expect(container.querySelector("#codexBaseUrl")).toBeDisabled();
    await expectSaveBlocked(
      screen.getByRole("button", { name: "Save" }),
      onSubmit,
      "grokbuild-config-toml",
    );
    expect(raw.value).toBe(broken);

    fireEvent.change(raw, { target: { value: '[ui]\ntheme = "dark"\n' } });
    expect(container.querySelector("#codexBaseUrl")).toBeEnabled();
    fireEvent.change(container.querySelector("#codexBaseUrl")!, {
      target: { value: "https://relay.example.com/v1" },
    });
    expect(parseToml(raw.value)).toMatchObject({ ui: { theme: "dark" } });
  });

  it("points at each unfilled field when saving", async () => {
    const onSubmit = vi.fn();
    const { container } = render(
      <GrokBuildProviderForm
        submitLabel="Save"
        onSubmit={onSubmit}
        onCancel={() => {}}
      />,
    );
    const save = screen.getByRole("button", { name: "Save" });
    const type = (selector: string, value: string) =>
      fireEvent.change(container.querySelector(selector)!, {
        target: { value },
      });

    await expectSaveBlocked(save, onSubmit, "name");
    type('input[name="name"]', "Relay");
    await expectSaveBlocked(
      save,
      onSubmit,
      "codexApiKey",
      "providerForm.validation.apiKeyRequired",
    );
    type("#codexApiKey", "sk-test");
    await expectSaveBlocked(
      save,
      onSubmit,
      "codexBaseUrl",
      "providerForm.validation.urlRequired",
    );
    type("#codexBaseUrl", "https://relay.example.com/v1");

    // 高级选项收着也能展开并跳到出错的那一项
    fireEvent.click(screen.getByRole("button", { name: /高级选项/ }));
    type("#codex-billing-multiplier", "abc");
    fireEvent.click(screen.getByRole("button", { name: /高级选项/ }));
    expect(container.querySelector("#codex-billing-multiplier")).toBeNull();
    await expectSaveBlocked(save, onSubmit, "codex-billing-multiplier");
  });

  it("accepts an env_key card without an API key", async () => {
    const onSubmit = vi.fn();
    render(
      <GrokBuildProviderForm
        providerId="env-relay"
        submitLabel="Save"
        onSubmit={onSubmit}
        onCancel={() => {}}
        initialData={{
          name: "Env Relay",
          settingsConfig: {
            config: `[models]
default = "grok-4.7"

[model."grok-4.7"]
model = "grok-4.7"
base_url = "https://relay.example.com/v1"
name = "Env Relay"
env_key = "RELAY_KEY"
api_backend = "responses"
context_window = 500000
`,
          },
        }}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledOnce());
    const { config } = JSON.parse(onSubmit.mock.calls[0][0].settingsConfig);
    expect((parseToml(config) as any).model["grok-4.7"].env_key).toBe(
      "RELAY_KEY",
    );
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

  it("shows read-only managed account info and preserves authBinding without a login-method picker", async () => {
    const user = userEvent.setup();
    const onSubmit = vi.fn();
    const onManageAuthAccounts = vi.fn();
    render(
      <GrokBuildProviderForm
        providerId="grok-official-2"
        submitLabel="Save"
        onSubmit={onSubmit}
        onCancel={() => {}}
        onManageAuthAccounts={onManageAuthAccounts}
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

    // 官方卡显示只读账号信息，不显示登录方式下拉框或 API Key / 模型等字段
    expect(screen.queryByRole("combobox", { name: "登录方式" })).toBeNull();
    expect(document.querySelector("#codexBaseUrl")).toBeNull();
    // 这台电脑的授权中心里没有这个号：照样显示出来，不悄悄改成跟随 Grok CLI 登录
    expect(await screen.findByText("不在这台电脑上的账号")).toBeTruthy();

    await user.click(screen.getByRole("button", { name: "前往授权中心" }));
    expect(onManageAuthAccounts).toHaveBeenCalledWith("xai_oauth");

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

  it("directs adding an official Grok card to the Auth Center", async () => {
    const user = userEvent.setup();
    const onAccountLoginChange = vi.fn();
    const onManageAuthAccounts = vi.fn();
    render(
      <GrokBuildProviderForm
        submitLabel="Add"
        onSubmit={vi.fn()}
        onCancel={() => {}}
        onAccountLoginChange={onAccountLoginChange}
        onManageAuthAccounts={onManageAuthAccounts}
      />,
    );

    await user.click(screen.getByRole("button", { name: /Grok Official/ }));
    expect(onAccountLoginChange).toHaveBeenCalledWith(true);
    expect(screen.queryByRole("button", { name: "Add" })).toBeNull();
    await user.click(
      screen.getByRole("button", { name: "前往授权中心管理账号" }),
    );
    expect(onManageAuthAccounts).toHaveBeenCalledWith("xai_oauth");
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

    expect(screen.getByText("未绑定官方账号")).toBeTruthy();
    expect(screen.queryByText("跟随 Grok CLI 登录")).toBeNull();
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

  const relayCard = (meta?: ProviderMeta) => ({
    name: "Relay",
    category: "custom" as const,
    settingsConfig: {
      config:
        '[models]\ndefault = "grok-4.7"\n\n[model."grok-4.7"]\nmodel = "grok-4.7"\nbase_url = "https://relay.example.com/v1"\nname = "Relay"\napi_key = "sk"\napi_backend = "responses"\ncontext_window = 500000\n',
    },
    meta,
  });

  it("keeps desktop sync off until the user turns it on", async () => {
    const status = vi
      .spyOn(settingsApi, "getGrokBuildDesktopStatus")
      .mockResolvedValue({
        supported: true,
        installed: true,
        version: "3.36.4",
        installPath: "/Applications/Cursor.app",
        dataDirExists: true,
      });
    try {
      const user = userEvent.setup();
      const onSubmit = vi.fn();
      render(
        <GrokBuildProviderForm
          providerId="relay"
          submitLabel="Save"
          onSubmit={onSubmit}
          onCancel={() => {}}
          initialData={relayCard()}
        />,
      );
      const toggle = await screen.findByRole("switch", {
        name: "同步到 Grok Build Desktop",
      });
      expect(toggle).not.toBeChecked();
      expect(toggle).toHaveAccessibleDescription(/经过 Grok Build 的服务器/);

      await user.click(screen.getByRole("button", { name: "Save" }));
      expect(onSubmit.mock.calls[0][0].meta.grokDesktopSync).toBeUndefined();

      await user.click(toggle);
      await user.click(screen.getByRole("button", { name: "Save" }));
      expect(onSubmit.mock.calls[1][0].meta.grokDesktopSync).toBe(true);
    } finally {
      status.mockRestore();
    }
  });

  it("hides desktop sync without the desktop app unless it is already on", async () => {
    const props = {
      providerId: "relay",
      submitLabel: "Save",
      onSubmit: vi.fn(),
      onCancel: () => {},
    };
    const name = "同步到 Grok Build Desktop";
    const { unmount } = render(
      <GrokBuildProviderForm {...props} initialData={relayCard()} />,
    );
    await waitFor(() => expect(screen.getByLabelText("API Key")).toBeVisible());
    expect(screen.queryByRole("switch", { name })).toBeNull();
    unmount();

    render(
      <GrokBuildProviderForm
        {...props}
        initialData={relayCard({ grokDesktopSync: true })}
      />,
    );
    expect(screen.getByRole("switch", { name })).toBeChecked();
  });

  it("explains why a card can't sync and only lets an enabled one be turned off", async () => {
    const status = vi
      .spyOn(settingsApi, "getGrokBuildDesktopStatus")
      .mockResolvedValue({
        supported: true,
        installed: true,
        version: "3.36.4",
        installPath: "/Applications/Cursor.app",
        dataDirExists: true,
      });
    const props = {
      providerId: "relay",
      submitLabel: "Save",
      onSubmit: vi.fn(),
      onCancel: () => {},
    };
    const name = "同步到 Grok Build Desktop";
    try {
      const { unmount } = render(
        <GrokBuildProviderForm
          {...props}
          initialData={relayCard({ apiFormat: "anthropic" })}
        />,
      );
      const toggle = await screen.findByRole("switch", { name });
      expect(toggle).toBeDisabled();
      expect(toggle).toHaveAccessibleDescription(
        /notifications\.grokBuildDesktop\.unsupportedCard|不能同步到/,
      );
      unmount();

      render(
        <GrokBuildProviderForm
          {...props}
          initialData={relayCard({
            apiFormat: "anthropic",
            grokDesktopSync: true,
          })}
        />,
      );
      const enabled = screen.getByRole("switch", { name });
      expect(enabled).toBeEnabled();
      await userEvent.click(enabled);
      expect(enabled).not.toBeChecked();
    } finally {
      status.mockRestore();
    }
  });

  it("offers the desktop account on official cards only with the desktop app", async () => {
    const status = vi.spyOn(settingsApi, "getGrokBuildDesktopStatus");
    try {
      render(
        <GrokBuildProviderForm
          providerId="grokbuild-official"
          submitLabel="Save"
          onSubmit={vi.fn()}
          onCancel={() => {}}
          initialData={{
            name: "Grok Official",
            category: "official",
            settingsConfig: { config: "" },
          }}
        />,
      );
      await waitFor(() => expect(status).toHaveBeenCalled());
      await status.mock.results[0].value;
      expect(
        screen.queryByLabelText("联动 Grok Build Desktop 账号"),
      ).toBeNull();
    } finally {
      status.mockRestore();
    }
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

  // #7724：官方条目只有名称/备注，没有任何配置编辑入口，用户改不了全局设置。
  // 与 Codex/Gemini 官方卡一致：编辑态渲染 config.toml 编辑器，内容作为全局
  // 设置透传（后端三方比较后写 live，行本身保持为空快照）。
  it("offers the config editor on official entries and passes edits through", async () => {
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

    // 没有自定义模型字段（官方走 Grok 自带 OAuth），但有 config.toml 编辑器。
    expect(screen.getByLabelText("raw-config")).toBeInTheDocument();

    fireEvent.change(screen.getByLabelText("raw-config"), {
      target: { value: '[ui]\ntheme = "dark"\n' },
    });
    await user.click(screen.getByRole("button", { name: "Save" }));

    expect(onSubmit).toHaveBeenCalledTimes(1);
    const submitted = onSubmit.mock.calls[0][0];
    expect(submitted.presetCategory).toBe("official");
    expect(JSON.parse(submitted.settingsConfig)).toEqual({
      config: '[ui]\ntheme = "dark"\n',
    });
  });

  it("shows no config editor for the official preset when adding", async () => {
    // 新增流程的官方条目走 ensure seed（行内容固定为空快照），编辑器不出现，
    // 免得用户填的全局设置被静默丢弃。
    const user = userEvent.setup();
    render(
      <GrokBuildProviderForm
        submitLabel="Save"
        onSubmit={() => {}}
        onCancel={() => {}}
      />,
    );

    await user.click(screen.getByRole("button", { name: /Grok Official/ }));

    expect(screen.queryByLabelText("raw-config")).toBeNull();
  });
});
