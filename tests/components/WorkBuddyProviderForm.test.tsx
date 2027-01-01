import type { ReactElement } from "react";
import { QueryClientProvider } from "@tanstack/react-query";
import {
  fireEvent,
  render as rtlRender,
  screen,
  waitFor,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { http } from "msw";
import { WorkBuddyOfficialAccountLine } from "@/components/providers/WorkBuddyOfficialAccountLine";
import { WorkBuddyProviderForm } from "@/components/providers/forms/WorkBuddyProviderForm";
import type { Provider } from "@/types";
import { server } from "../msw/server";
import {
  setProviders,
  setSettings,
  setWorkBuddyModelOwners,
} from "../msw/state";
import { createTestQueryClient } from "../utils/testQueryClient";
import { expectSaveBlocked } from "../utils/saveBlocked";

const modelFetchApiMock = vi.hoisted(() => ({
  fetchModelsForConfig: vi.fn(),
  showFetchModelsError: vi.fn(),
}));

vi.mock("@/lib/api/model-fetch", () => ({
  fetchModelsForConfig: modelFetchApiMock.fetchModelsForConfig,
  showFetchModelsError: modelFetchApiMock.showFetchModelsError,
}));

const authMocks = vi.hoisted(() => ({
  getStatus: vi.fn(),
  liveState: vi.fn(),
  importCurrent: vi.fn(),
  prepareNewLogin: vi.fn(),
  openApp: vi.fn(),
}));

vi.mock("@/lib/api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/api")>();
  return {
    ...actual,
    authApi: {
      ...actual.authApi,
      authGetStatus: authMocks.getStatus,
      workbuddyAccountLiveState: authMocks.liveState,
      workbuddyAccountImportCurrent: authMocks.importCurrent,
      workbuddyAccountPrepareNewLogin: authMocks.prepareNewLogin,
      workbuddyAccountOpenApp: authMocks.openApp,
    },
  };
});

const wbAccount = (id: string, login: string, plan?: string) => ({
  id,
  provider: "workbuddy_account",
  login,
  avatar_url: null,
  authenticated_at: 0,
  is_default: id === "u-1",
  github_domain: "workbuddy",
  requires_reauth: false,
  ...(plan ? { account_kind: plan } : {}),
});

const officialCard = (accountId: string) => ({
  name: "Work account",
  settingsConfig: {},
  category: "official" as const,
  meta: {
    authBinding: {
      source: "managed_account" as const,
      authProvider: "workbuddy_account",
      accountId,
    },
  },
});

vi.mock("@/components/JsonEditor", () => ({
  default: ({
    id,
    value,
    onChange,
  }: {
    id: string;
    value: string;
    onChange: (value: string) => void;
  }) => (
    <textarea
      id={id}
      value={value}
      onChange={(event) => onChange(event.target.value)}
    />
  ),
}));

const render = (ui: ReactElement) =>
  rtlRender(
    <QueryClientProvider client={createTestQueryClient()}>
      {ui}
    </QueryClientProvider>,
  );

const existing = {
  vendor: "DeepSeek",
  url: "https://api.deepseek.com/v1/chat/completions",
  apiKey: "local-test-key",
  models: [
    { id: "deepseek-chat", name: "DeepSeek Chat", supportsToolCall: true },
  ],
  futureSetting: { keep: true },
};

describe("WorkBuddyProviderForm", () => {
  beforeEach(() => {
    for (const mock of Object.values(authMocks)) mock.mockReset();
    authMocks.getStatus.mockResolvedValue({
      provider: "workbuddy_account",
      authenticated: true,
      default_account_id: "u-1",
      accounts: [wbAccount("u-1", "Alice", "pro"), wbAccount("u-2", "Bob")],
    });
    authMocks.liveState.mockResolvedValue({
      running: false,
      signedIn: true,
      recognized: true,
      imported: true,
    });
    authMocks.openApp.mockResolvedValue(undefined);
  });

  it("directs creating an official sign-in card to the Auth Center", async () => {
    setProviders("workbuddy", {});
    const onAccountLoginChange = vi.fn();
    const onManageAuthAccounts = vi.fn();
    render(
      <WorkBuddyProviderForm
        appId="workbuddy"
        initialData={undefined}
        submitLabel="Add"
        onSubmit={vi.fn()}
        onCancel={() => {}}
        onAccountLoginChange={onAccountLoginChange}
        onManageAuthAccounts={onManageAuthAccounts}
      />,
    );
    fireEvent.click(await screen.findByText("workbuddy.official.presetName"));

    await waitFor(() =>
      expect(onAccountLoginChange).toHaveBeenCalledWith(true),
    );
    expect(screen.queryByRole("button", { name: "Add" })).toBeNull();
    expect(screen.queryByLabelText(/workbuddy.form.url/)).toBeNull();
    expect(screen.queryByLabelText(/opencode.providerKey/)).toBeNull();
    expect(screen.queryByLabelText("provider.configJson")).toBeNull();

    fireEvent.click(
      screen.getByRole("button", { name: "前往授权中心管理账号" }),
    );
    expect(onManageAuthAccounts).toHaveBeenCalledWith("workbuddy_account");
  });

  it("keeps the binding when editing an official card without an account selector", async () => {
    const submit = vi.fn();
    const onManageAuthAccounts = vi.fn();
    render(
      <WorkBuddyProviderForm
        appId="workbuddy"
        providerId="workbuddy-official"
        initialData={officialCard("u-2")}
        submitLabel="Save"
        onSubmit={submit}
        onCancel={() => {}}
        onManageAuthAccounts={onManageAuthAccounts}
      />,
    );
    expect(screen.queryByLabelText("workbuddy.official.account")).toBeNull();
    expect(await screen.findByText("Bob")).toBeInTheDocument();
    const save = screen.getByRole("button", { name: "Save" });
    await waitFor(() => expect(save).toBeEnabled());
    expect(screen.getByLabelText("provider.name")).toHaveValue("Work account");
    fireEvent.click(save);
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    expect(submit.mock.calls[0][0]).toMatchObject({
      providerKey: "workbuddy-official",
      presetCategory: "official",
      meta: { authBinding: { accountId: "u-2" } },
    });
  });

  it("reads managed accounts for the selected WorkBuddy edition", async () => {
    setSettings({ workbuddyEdition: "global" });
    authMocks.getStatus.mockResolvedValue({
      provider: "workbuddy_account",
      authenticated: true,
      default_account_id: "ai:u-1",
      accounts: [wbAccount("ai:u-1", "Alice AI", "pro")],
    });
    render(
      <WorkBuddyProviderForm
        appId="workbuddy"
        providerId="wb-ai"
        initialData={officialCard("ai:u-1")}
        submitLabel="Save"
        onSubmit={vi.fn()}
        onCancel={() => {}}
      />,
    );
    expect(await screen.findByText("Alice AI")).toBeInTheDocument();
    expect(
      screen.queryByRole("combobox", { name: "绑定到授权中心账号" }),
    ).toBeNull();
  });

  it("binds an official card left unbound from before the upgrade once", async () => {
    const user = userEvent.setup();
    const submit = vi.fn();
    const unbound = { ...officialCard("u-1"), meta: {} };
    render(
      <WorkBuddyProviderForm
        appId="workbuddy"
        providerId="workbuddy-official"
        initialData={unbound}
        submitLabel="Save"
        onSubmit={submit}
        onCancel={() => {}}
      />,
    );
    await user.click(
      await screen.findByRole("combobox", { name: "绑定到授权中心账号" }),
    );
    await user.click(await screen.findByRole("option", { name: "Bob" }));
    const save = screen.getByRole("button", { name: "Save" });
    fireEvent.click(save);
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    expect(submit.mock.calls[0][0]).toMatchObject({
      meta: { authBinding: { accountId: "u-2" } },
    });
  });

  it("offers no account picker once an official card is bound", async () => {
    render(
      <WorkBuddyProviderForm
        appId="workbuddy"
        providerId="workbuddy-official"
        initialData={officialCard("u-2")}
        submitLabel="Save"
        onSubmit={vi.fn()}
        onCancel={() => {}}
      />,
    );
    expect(await screen.findByText("Bob")).toBeInTheDocument();
    expect(
      screen.queryByRole("combobox", { name: "绑定到授权中心账号" }),
    ).toBeNull();
  });

  it("shows missing-account status while allowing metadata edits on an official card", async () => {
    const submit = vi.fn();
    const onManageAuthAccounts = vi.fn();
    render(
      <WorkBuddyProviderForm
        appId="workbuddy"
        providerId="workbuddy-official"
        initialData={officialCard("u-9")}
        submitLabel="Save"
        onSubmit={submit}
        onCancel={() => {}}
        onManageAuthAccounts={onManageAuthAccounts}
      />,
    );
    expect(await screen.findByText("不在这台电脑上的账号")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    fireEvent.click(screen.getByRole("button", { name: "前往授权中心" }));
    expect(onManageAuthAccounts).toHaveBeenCalledWith("workbuddy_account");
  });

  it("edits fields while keeping the key and unknown settings", async () => {
    const submit = vi.fn();
    render(
      <WorkBuddyProviderForm
        appId="workbuddy"
        providerId="deepseek"
        initialData={{ name: "DeepSeek", settingsConfig: existing }}
        submitLabel="Save"
        onSubmit={submit}
        onCancel={() => {}}
      />,
    );
    expect(screen.getByLabelText(/opencode.providerKey/)).toBeDisabled();
    fireEvent.change(screen.getByLabelText("opencode.modelName"), {
      target: { value: "Chat" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    const call = submit.mock.calls[0][0];
    expect(call.providerKey).toBe("deepseek");
    expect(JSON.parse(call.settingsConfig)).toEqual({
      ...existing,
      models: [{ ...existing.models[0], name: "Chat" }],
    });
  });

  it("blocks saving until a model and endpoint are filled in", async () => {
    const submit = vi.fn();
    render(
      <WorkBuddyProviderForm
        appId="workbuddy"
        initialData={undefined}
        submitLabel="Add"
        onSubmit={submit}
        onCancel={() => {}}
      />,
    );
    const save = screen.getByRole("button", { name: "Add" });
    await expectSaveBlocked(
      save,
      submit,
      "workbuddy-provider-key",
      "opencode.providerKeyRequired",
    );

    fireEvent.change(screen.getByLabelText(/opencode.providerKey/), {
      target: { value: "My Key" },
    });
    expect(screen.getByLabelText(/opencode.providerKey/)).toHaveValue("mykey");
    fireEvent.change(screen.getByLabelText("provider.name"), {
      target: { value: "Mine" },
    });
    fireEvent.change(
      screen.getByRole("textbox", { name: /workbuddy.form.url/ }),
      {
        target: { value: "https://api.example.com/v1/chat/completions" },
      },
    );
    await expectSaveBlocked(
      save,
      submit,
      "workbuddy-add-model",
      "opencode.modelsRequired",
    );

    fireEvent.click(screen.getByRole("button", { name: /opencode.addModel/ }));
    fireEvent.change(screen.getByLabelText("opencode.modelId"), {
      target: { value: " my-model " },
    });
    fireEvent.click(save);
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    const call = submit.mock.calls[0][0];
    expect(call.providerKey).toBe("mykey");
    expect(JSON.parse(call.settingsConfig)).toMatchObject({
      url: "https://api.example.com/v1/chat/completions",
      models: [{ id: "my-model", supportsToolCall: true }],
    });
  });

  it("uses the shared API key and Chat Completions endpoint fields", () => {
    render(
      <WorkBuddyProviderForm
        appId="workbuddy"
        providerId="deepseek"
        initialData={{ name: "DeepSeek", settingsConfig: existing }}
        submitLabel="Save"
        onSubmit={vi.fn()}
        onCancel={() => {}}
      />,
    );
    expect(
      screen.getByRole("combobox", { name: "opencode.npmPackage" }),
    ).toHaveTextContent("OpenAI Chat Completions");
    expect(screen.getByLabelText("API Key")).toHaveValue("local-test-key");
    expect(screen.getByLabelText("API Key")).toHaveAttribute(
      "placeholder",
      "codebuddy.apiKeyPlaceholder",
    );
    expect(
      screen.getByRole("textbox", { name: "workbuddy.form.url" }),
    ).toHaveAttribute("aria-required", "true");
    expect(
      screen.getByRole("textbox", { name: "workbuddy.form.url" }),
    ).toHaveAttribute(
      "placeholder",
      "https://api.example.com/v1/chat/completions",
    );
    expect(
      screen.getByRole("button", { name: "workbuddy.form.url" }),
    ).toHaveAccessibleDescription("workbuddy.form.urlHint");
  });

  it("keeps an existing api field untouched when saving", async () => {
    const submit = vi.fn().mockResolvedValue(undefined);
    render(
      <WorkBuddyProviderForm
        appId="workbuddy"
        providerId="deepseek"
        initialData={{
          name: "DeepSeek",
          settingsConfig: {
            ...existing,
            url: "https://api.example.com/v1",
            api: "openai-responses",
          },
        }}
        submitLabel="Save"
        onSubmit={submit}
        onCancel={() => {}}
      />,
    );
    expect(
      screen.getByRole("combobox", { name: "opencode.npmPackage" }),
    ).toHaveTextContent("OpenAI Responses");
    expect(
      screen.getByRole("button", { name: "workbuddy.form.url" }),
    ).toHaveAccessibleDescription("workbuddy.form.urlResponsesHint");
    const save = screen.getByRole("button", { name: "Save" });
    fireEvent.click(save);
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    expect(JSON.parse(submit.mock.calls[0][0].settingsConfig)).toMatchObject({
      url: "https://api.example.com/v1",
      api: "openai-responses",
    });
  });

  it("switches between Chat Completions and Responses, converting the URL", async () => {
    const user = userEvent.setup();
    const submit = vi.fn().mockResolvedValue(undefined);
    render(
      <WorkBuddyProviderForm
        appId="workbuddy"
        providerId="deepseek"
        initialData={{ name: "DeepSeek", settingsConfig: existing }}
        submitLabel="Save"
        onSubmit={submit}
        onCancel={() => {}}
      />,
    );
    const pick = async (name: string) => {
      await user.click(
        screen.getByRole("combobox", { name: "opencode.npmPackage" }),
      );
      await user.click(await screen.findByRole("option", { name }));
    };
    const url = () =>
      screen.getByRole("textbox", { name: "workbuddy.form.url" });

    await pick("OpenAI Responses");
    expect(url()).toHaveValue("https://api.deepseek.com/v1");
    await pick("OpenAI Chat Completions");
    expect(url()).toHaveValue("https://api.deepseek.com/v1/chat/completions");
    await pick("OpenAI Responses");
    // 贴进来的完整 Chat 地址保存时也换成基础地址
    fireEvent.change(url(), {
      target: { value: "https://api.example.com/v1/chat/completions/" },
    });
    await user.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    expect(JSON.parse(submit.mock.calls[0][0].settingsConfig)).toEqual({
      ...existing,
      url: "https://api.example.com/v1",
      api: "openai-responses",
    });
  });

  it("drops the api field when switching back to Chat Completions", async () => {
    const user = userEvent.setup();
    const submit = vi.fn().mockResolvedValue(undefined);
    render(
      <WorkBuddyProviderForm
        appId="workbuddy"
        providerId="deepseek"
        initialData={{
          name: "DeepSeek",
          settingsConfig: {
            ...existing,
            url: "https://api.example.com/v1/responses",
            api: "openai-responses",
          },
        }}
        submitLabel="Save"
        onSubmit={submit}
        onCancel={() => {}}
      />,
    );
    await user.click(
      screen.getByRole("combobox", { name: "opencode.npmPackage" }),
    );
    await user.click(
      await screen.findByRole("option", { name: "OpenAI Chat Completions" }),
    );
    await user.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    expect(JSON.parse(submit.mock.calls[0][0].settingsConfig)).toEqual({
      ...existing,
      url: "https://api.example.com/v1/chat/completions",
    });
  });

  it("lays models out as rows with details behind the expand arrow", () => {
    render(
      <WorkBuddyProviderForm
        appId="workbuddy"
        providerId="deepseek"
        initialData={{
          name: "DeepSeek",
          settingsConfig: {
            ...existing,
            models: [
              { id: "first", maxInputTokens: 111 },
              { id: "second", maxInputTokens: 222 },
              { id: "third", maxInputTokens: 333 },
            ],
          },
        }}
        submitLabel="Save"
        onSubmit={vi.fn()}
        onCancel={() => {}}
      />,
    );
    expect(screen.getAllByLabelText("opencode.modelId")).toHaveLength(3);
    expect(
      screen.queryByLabelText("workbuddy.form.maxInputTokens"),
    ).not.toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "opencode.models" }),
    ).toBeInTheDocument();

    const toggles = screen.getAllByRole("button", {
      name: "opencode.toggleModelDetails",
    });
    fireEvent.click(toggles[2]);
    expect(toggles[2]).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByLabelText("workbuddy.form.maxInputTokens")).toHaveValue(
      333,
    );
    expect(
      screen.getByLabelText("workbuddy.form.maxOutputTokens"),
    ).toBeInTheDocument();

    // 删掉第一行，展开的仍是原来那一行。
    fireEvent.click(
      screen.getAllByRole("button", { name: "common.delete" })[0],
    );
    expect(screen.getAllByLabelText("opencode.modelId")).toHaveLength(2);
    expect(screen.getByLabelText("workbuddy.form.maxInputTokens")).toHaveValue(
      333,
    );
  });

  it("toggles model capabilities with switches", async () => {
    const submit = vi.fn();
    render(
      <WorkBuddyProviderForm
        appId="workbuddy"
        providerId="deepseek"
        initialData={{ name: "DeepSeek", settingsConfig: existing }}
        submitLabel="Save"
        onSubmit={submit}
        onCancel={() => {}}
      />,
    );
    fireEvent.click(
      screen.getByRole("button", { name: "opencode.toggleModelDetails" }),
    );
    const reasoning = screen.getByRole("switch", {
      name: "kimi.capabilities.thinking",
    });
    expect(reasoning).not.toBeChecked();
    fireEvent.click(reasoning);
    expect(reasoning).toBeChecked();
    fireEvent.click(
      screen.getByRole("switch", { name: "kimi.capabilities.tool_use" }),
    );
    // 打开思考后可以选强度
    fireEvent.click(
      screen.getByRole("button", { name: "pi.form.thinkingLevels.high" }),
    );
    fireEvent.click(
      screen.getByRole("button", { name: "pi.form.thinkingLevels.max" }),
    );
    expect(
      screen.getByRole("button", { name: "pi.form.thinkingLevels.max" }),
    ).toHaveAttribute("aria-pressed", "true");
    fireEvent.click(
      screen.getByRole("switch", { name: "workbuddy.form.canDisableThinking" }),
    );
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    expect(
      JSON.parse(submit.mock.calls[0][0].settingsConfig).models[0],
    ).toMatchObject({
      supportsReasoning: true,
      supportsToolCall: false,
      reasoning: {
        supportedEfforts: ["high", "max"],
        defaultEffort: "high",
        canDisableThinking: false,
      },
      thinkingLevelMap: { off: null, low: null, high: "high", max: "max" },
    });
  });

  it("rejects malformed and taken provider keys and non-http URLs", async () => {
    setProviders("workbuddy", {
      taken: { id: "taken", name: "Taken", settingsConfig: existing },
    });
    const submit = vi.fn();
    render(
      <WorkBuddyProviderForm
        appId="workbuddy"
        initialData={undefined}
        submitLabel="Add"
        onSubmit={submit}
        onCancel={() => {}}
      />,
    );
    const save = screen.getByRole("button", { name: "Add" });
    const key = screen.getByLabelText(/opencode.providerKey/);
    fireEvent.change(screen.getByLabelText("provider.name"), {
      target: { value: "Mine" },
    });
    fireEvent.change(
      screen.getByRole("textbox", { name: "workbuddy.form.url" }),
      {
        target: { value: "api.example.com/v1/chat/completions" },
      },
    );
    fireEvent.click(screen.getByRole("button", { name: /opencode.addModel/ }));
    fireEvent.change(screen.getByLabelText("opencode.modelId"), {
      target: { value: "m" },
    });
    fireEvent.change(key, { target: { value: "mine" } });
    await expectSaveBlocked(
      save,
      submit,
      "workbuddy-url",
      "providerForm.validation.urlInvalid",
    );

    fireEvent.change(
      screen.getByRole("textbox", { name: "workbuddy.form.url" }),
      {
        target: { value: "https://api.example.com/v1/chat/completions" },
      },
    );
    expect(
      screen.queryByText("providerForm.validation.urlInvalid"),
    ).not.toBeInTheDocument();

    fireEvent.change(key, { target: { value: "-bad-" } });
    await expectSaveBlocked(
      save,
      submit,
      "workbuddy-provider-key",
      "opencode.providerKeyInvalid",
    );
    fireEvent.change(key, { target: { value: "taken" } });
    expect(
      await screen.findByText("opencode.providerKeyDuplicate"),
    ).toBeInTheDocument();
    await expectSaveBlocked(save, submit, "workbuddy-provider-key");
  });

  it("saves an endpoint that is a variable WorkBuddy expands at startup", async () => {
    const submit = vi.fn();
    render(
      <WorkBuddyProviderForm
        appId="workbuddy"
        providerId="deepseek"
        initialData={{
          name: "DeepSeek",
          settingsConfig: { ...existing, url: "${MY_ENDPOINT}" },
        }}
        submitLabel="Save"
        onSubmit={submit}
        onCancel={() => {}}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    expect(JSON.parse(submit.mock.calls[0][0].settingsConfig).url).toBe(
      "${MY_ENDPOINT}",
    );
  });

  it("points at the JSON editor while its text is broken", async () => {
    const submit = vi.fn();
    render(
      <WorkBuddyProviderForm
        appId="workbuddy"
        providerId="deepseek"
        initialData={{ name: "DeepSeek", settingsConfig: existing }}
        submitLabel="Save"
        onSubmit={submit}
        onCancel={() => {}}
      />,
    );
    fireEvent.change(screen.getByLabelText("provider.configJson"), {
      target: { value: "{" },
    });
    expect(
      screen.getByText("providerForm.configJsonError"),
    ).toBeInTheDocument();
    await expectSaveBlocked(
      screen.getByRole("button", { name: "Save" }),
      submit,
      "workbuddy-settings-config",
      "providerForm.configJsonError",
    );
  });

  it("fetches models from the base of the Chat Completions URL", async () => {
    modelFetchApiMock.fetchModelsForConfig.mockResolvedValue([]);
    render(
      <WorkBuddyProviderForm
        appId="workbuddy"
        providerId="deepseek"
        initialData={{ name: "DeepSeek", settingsConfig: existing }}
        submitLabel="Save"
        onSubmit={vi.fn()}
        onCancel={() => {}}
      />,
    );
    fireEvent.click(
      screen.getByRole("button", { name: /providerForm.fetchModels/ }),
    );
    await waitFor(() =>
      expect(modelFetchApiMock.fetchModelsForConfig).toHaveBeenCalledWith(
        "https://api.deepseek.com/v1",
        "local-test-key",
        undefined,
        undefined,
        undefined,
        { apiFormat: "openai-completions", includeNonChatModels: true },
      ),
    );
  });
  it("skips preset models another card already holds", async () => {
    setProviders("workbuddy", {
      kimi: { id: "kimi", name: "My Kimi", settingsConfig: existing },
    });
    setWorkBuddyModelOwners([
      { id: "kimi-k3.1-pro", owner: "kimi" },
      { id: "glm-5.3", owner: null },
    ]);
    const submit = vi.fn();
    const client = createTestQueryClient();
    rtlRender(
      <QueryClientProvider client={client}>
        <WorkBuddyProviderForm
          appId="workbuddy"
          initialData={undefined}
          submitLabel="Add"
          onSubmit={submit}
          onCancel={() => {}}
        />
      </QueryClientProvider>,
    );
    // 等占用列表到了再选预设
    await waitFor(() =>
      expect(
        client.getQueryData(["workbuddy", "modelOwners", "cn"]),
      ).toBeDefined(),
    );
    // OpenCode 的 Go 和 Zen 合成一行，默认选 Go；图标的 <title> 也叫 OpenCode，排除掉
    fireEvent.click(screen.getByText("OpenCode", { ignore: "title" }));

    expect(
      await screen.findByText("workbuddy.form.presetModelsSkipped"),
    ).toBeInTheDocument();
    const ids = screen
      .getAllByLabelText("opencode.modelId")
      .map((input) => (input as HTMLInputElement).value);
    expect(ids).not.toContain("kimi-k3.1-pro");
    expect(ids).not.toContain("glm-5.3");
    expect(ids).toContain("glm-5.3-flash");
    // 名称留空，占位提示写的是厂商标签
    expect(screen.getAllByLabelText("opencode.modelName")[0]).toHaveAttribute(
      "placeholder",
      "OpenCode Go",
    );

    fireEvent.change(screen.getByLabelText("API Key"), {
      target: { value: "local-test-key" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Add" }));
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
  });

  it("blocks a model ID another card already holds", async () => {
    setProviders("workbuddy", {
      kimi: { id: "kimi", name: "My Kimi", settingsConfig: existing },
    });
    setWorkBuddyModelOwners([
      { id: "kimi-k3", owner: "kimi" },
      { id: "deepseek-chat", owner: "deepseek" },
    ]);
    const submit = vi.fn();
    render(
      <WorkBuddyProviderForm
        appId="workbuddy"
        providerId="deepseek"
        initialData={{ name: "DeepSeek", settingsConfig: existing }}
        submitLabel="Save"
        onSubmit={submit}
        onCancel={() => {}}
      />,
    );
    const save = screen.getByRole("button", { name: "Save" });
    fireEvent.change(screen.getByLabelText("opencode.modelId"), {
      target: { value: "kimi-k3" },
    });
    expect(
      await screen.findByText("workbuddy.form.modelIdTaken"),
    ).toBeInTheDocument();
    expect(screen.getByLabelText("opencode.modelId")).toHaveAttribute(
      "aria-invalid",
      "true",
    );
    await expectSaveBlocked(
      save,
      submit,
      "workbuddy-model-id-0",
      "workbuddy.form.modelIdTaken",
    );
    // 自己的条目不算占用
    fireEvent.change(screen.getByLabelText("opencode.modelId"), {
      target: { value: "deepseek-chat" },
    });
    fireEvent.click(save);
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
  });

  it("ignores pre-populated disabled query caches while edition is unresolved or mismatched", async () => {
    const submit = vi.fn();
    const client = createTestQueryClient();
    client.setQueryData(["managed-auth-status", "workbuddy_account"], {
      provider: "workbuddy_account",
      authenticated: true,
      default_account_id: "u-1",
      accounts: [wbAccount("u-1", "LeakedAlice", "pro")],
    });
    client.setQueryData(["workbuddy-account-live"], {
      running: true,
      signedIn: true,
      recognized: true,
      imported: true,
    });

    server.use(
      http.post("http://tauri.local/get_settings", () => new Promise(() => {})),
    );
    try {
      rtlRender(
        <QueryClientProvider client={client}>
          <WorkBuddyProviderForm
            appId="workbuddy"
            providerId="workbuddy-official"
            initialData={officialCard("u-1")}
            submitLabel="Save"
            onSubmit={submit}
            onCancel={() => {}}
          />
        </QueryClientProvider>,
      );

      // Editing metadata does not require local credentials, but cached accounts must not leak.
      fireEvent.click(screen.getByRole("button", { name: "Save" }));
      await waitFor(() => expect(submit).toHaveBeenCalledOnce());
      expect(screen.queryByText("LeakedAlice")).toBeNull();
      expect(
        screen.queryByText("authCenter.workbuddy.runningTitle"),
      ).toBeNull();
      expect(authMocks.getStatus).not.toHaveBeenCalled();
      expect(authMocks.liveState).not.toHaveBeenCalled();
    } finally {
      server.resetHandlers();
    }

    const lineClient = createTestQueryClient();
    lineClient.setQueryData(["settings"], { workbuddyEdition: "cn" });
    lineClient.setQueryData(
      ["managed-auth-status", "workbuddy_account", "cn"],
      {
        provider: "workbuddy_account",
        authenticated: true,
        default_account_id: "u-1",
        accounts: [wbAccount("ai:u-1", "StaleCrossEdition", "pro")],
      },
    );
    const crossCard: Provider = {
      id: "wb-ai",
      name: "AI Card",
      category: "official",
      settingsConfig: {},
      meta: {
        authBinding: {
          source: "managed_account",
          authProvider: "workbuddy_account",
          accountId: "ai:u-1",
        },
      },
    };
    rtlRender(
      <QueryClientProvider client={lineClient}>
        <WorkBuddyOfficialAccountLine provider={crossCard} />
      </QueryClientProvider>,
    );
    expect(
      screen.getByText("workbuddy.official.otherEditionHint"),
    ).toBeInTheDocument();
    expect(screen.queryByText(/StaleCrossEdition/)).toBeNull();
    expect(authMocks.getStatus).not.toHaveBeenCalled();
  });
});
