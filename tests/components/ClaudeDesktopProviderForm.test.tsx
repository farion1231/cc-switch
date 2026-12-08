import {
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { QueryClientProvider } from "@tanstack/react-query";
import type { ComponentProps } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { ClaudeDesktopProviderForm } from "@/components/providers/forms/ClaudeDesktopProviderForm";
import type { ProviderMeta } from "@/types";
import { createTestQueryClient } from "../utils/testQueryClient";

const authState = vi.hoisted(() => ({
  codexReauthRequired: false,
  copilotAuthenticated: false,
}));
const toastMocks = vi.hoisted(() => ({
  error: vi.fn(),
}));
const modelFetchMocks = vi.hoisted(() => ({
  fetchCodexOauthModels: vi.fn(),
}));

vi.mock("@/lib/api/model-fetch", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/api/model-fetch")>();
  return {
    ...actual,
    fetchCodexOauthModels: modelFetchMocks.fetchCodexOauthModels,
  };
});

vi.mock("sonner", () => ({
  toast: {
    error: toastMocks.error,
    success: vi.fn(),
  },
}));

vi.mock("@/components/providers/forms/hooks", async (importOriginal) => {
  const actual =
    await importOriginal<typeof import("@/components/providers/forms/hooks")>();
  return {
    ...actual,
    useCopilotAuth: () => ({
      isAuthenticated: authState.copilotAuthenticated,
      accounts: authState.copilotAuthenticated
        ? [
            {
              id: "copilot-default",
              login: "copilot-user",
              is_default: true,
            },
          ]
        : [],
    }),
    useCodexOauth: () => ({
      isAuthenticated: true,
      defaultAccountId: "acct-managed",
      accounts: [
        {
          id: "acct-managed",
          is_default: true,
          reauth_required: authState.codexReauthRequired,
          requires_reauth: false,
        },
      ],
    }),
    useXaiOauth: () => ({
      isAuthenticated: false,
      accounts: [],
    }),
  };
});

vi.mock("@/components/providers/forms/CodexOAuthSection", () => ({
  CodexOAuthSection: () => <div data-testid="codex-oauth-section" />,
}));

vi.mock("@/components/providers/forms/CopilotAuthSection", () => ({
  CopilotAuthSection: () => <div data-testid="copilot-auth-section" />,
}));

vi.mock("@/components/providers/forms/XaiOAuthSection", () => ({
  XaiOAuthSection: () => <div data-testid="xai-oauth-section" />,
}));

vi.mock("@/lib/api/providers", () => ({
  providersApi: {
    getClaudeDesktopDefaultRoutes: () => Promise.resolve([]),
  },
}));

function renderForm(
  initialData: ComponentProps<typeof ClaudeDesktopProviderForm>["initialData"],
  onSubmit = vi.fn(),
) {
  const queryClient = createTestQueryClient();
  const view = render(
    <QueryClientProvider client={queryClient}>
      <ClaudeDesktopProviderForm
        submitLabel="保存"
        onSubmit={onSubmit}
        onCancel={vi.fn()}
        initialData={initialData}
      />
    </QueryClientProvider>,
  );
  return { ...view, onSubmit };
}

describe("ClaudeDesktopProviderForm", () => {
  beforeEach(() => {
    authState.codexReauthRequired = false;
    authState.copilotAuthenticated = false;
    toastMocks.error.mockReset();
    modelFetchMocks.fetchCodexOauthModels.mockReset();
  });

  it("保留旧 Key，保存新增 Key 后可重新选择原 Key", async () => {
    const user = userEvent.setup();
    const initialData = {
      name: "Example Provider",
      settingsConfig: {
        env: {
          ANTHROPIC_BASE_URL: "https://api.example.com",
          ANTHROPIC_AUTH_TOKEN: "test-original-token",
        },
      },
    };
    const { onSubmit, unmount } = renderForm(initialData);

    expect(screen.getByLabelText("API Key")).toHaveValue("test-original-token");
    await user.click(
      screen.getByRole("button", { name: "claudeDesktop.apiKeys.add" }),
    );
    expect(screen.getByLabelText("API Key")).toHaveValue("");
    fireEvent.change(screen.getByLabelText("claudeDesktop.apiKeys.label"), {
      target: { value: "Backup" },
    });
    fireEvent.change(screen.getByLabelText("API Key"), {
      target: { value: "test-backup-token" },
    });
    await user.click(screen.getByRole("button", { name: "保存" }));

    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    const firstSave = onSubmit.mock.calls[0][0];
    const keys = firstSave.meta.claudeDesktopApiKeys;
    expect(keys).toEqual([
      {
        id: expect.any(String),
        name: expect.any(String),
        key: "test-original-token",
      },
      { id: expect.any(String), name: "Backup", key: "test-backup-token" },
    ]);
    expect(firstSave.meta.claudeDesktopActiveApiKeyId).toBe(keys[1].id);
    expect(JSON.parse(firstSave.settingsConfig).env).toEqual({
      ANTHROPIC_BASE_URL: "https://api.example.com",
      ANTHROPIC_AUTH_TOKEN: "test-backup-token",
    });

    unmount();
    const reopened = renderForm({
      ...initialData,
      settingsConfig: JSON.parse(firstSave.settingsConfig),
      meta: firstSave.meta,
    });

    const picker = screen.getByRole("combobox", {
      name: "claudeDesktop.apiKeys.active",
    });
    expect(picker).toHaveValue(keys[1].id);
    expect(screen.getByLabelText("API Key")).toHaveValue("test-backup-token");
    await user.selectOptions(picker, keys[0].id);
    expect(screen.getByLabelText("API Key")).toHaveValue("test-original-token");
    await user.click(screen.getByRole("button", { name: "保存" }));

    await waitFor(() => expect(reopened.onSubmit).toHaveBeenCalledTimes(1));
    const secondSave = reopened.onSubmit.mock.calls[0][0];
    expect(secondSave.meta.claudeDesktopApiKeys).toEqual(keys);
    expect(secondSave.meta.claudeDesktopActiveApiKeyId).toBe(keys[0].id);
    expect(JSON.parse(secondSave.settingsConfig).env).toEqual(
      initialData.settingsConfig.env,
    );
  });

  it("托管 OAuth 供应商也能获取模型并在映射行里选择（#8426）", async () => {
    modelFetchMocks.fetchCodexOauthModels.mockResolvedValue([
      { id: "gpt-5.6", ownedBy: "openai" },
    ]);
    renderForm({
      name: "Codex OAuth Provider",
      category: "third_party",
      settingsConfig: { env: {} },
      meta: {
        providerType: "codex_oauth",
        authBinding: {
          source: "managed_account",
          authProvider: "codex_oauth",
          accountId: "acct-managed",
        },
        claudeDesktopMode: "proxy",
        claudeDesktopModelRoutes: {
          "claude-sonnet-5": { model: "upstream-model" },
        },
      },
    });

    fireEvent.click(screen.getByRole("button", { name: /获取模型/ }));

    await waitFor(() =>
      expect(modelFetchMocks.fetchCodexOauthModels).toHaveBeenCalledWith(
        "acct-managed",
      ),
    );
    await waitFor(() =>
      expect(
        screen.getAllByRole("button", { name: "Select model" }).length,
      ).toBeGreaterThan(0),
    );
  });

  it("未登录的 Copilot 获取模型时提示先登录", async () => {
    renderForm({
      name: "Copilot Provider",
      category: "third_party",
      settingsConfig: { env: {} },
      meta: {
        providerType: "github_copilot",
        claudeDesktopMode: "proxy",
        claudeDesktopModelRoutes: {
          "claude-sonnet-5": { model: "claude-sonnet-5" },
        },
      },
    });

    fireEvent.click(screen.getByRole("button", { name: /获取模型/ }));

    await waitFor(() =>
      expect(toastMocks.error).toHaveBeenCalledWith("请先登录 GitHub Copilot"),
    );
  });

  it.each(["github_copilot", "codex_oauth", "xai_oauth"])(
    "托管 OAuth %s 即使旧数据是 direct 也强制开启模型映射",
    (providerType) => {
      renderForm({
        name: "Managed OAuth Provider",
        category: "third_party",
        settingsConfig: {
          env: {
            ANTHROPIC_BASE_URL: "https://api.example.com",
          },
        },
        meta: {
          providerType,
          claudeDesktopMode: "direct",
          apiFormat: "anthropic",
          claudeDesktopModelRoutes: {
            "claude-sonnet-5": { model: "upstream-model" },
          },
        },
      });

      const modelModePicker = screen.getByRole("combobox", {
        name: "接入方式",
      });
      expect(modelModePicker).toHaveTextContent("模型映射");
      expect(modelModePicker).toBeDisabled();
      if (providerType === "github_copilot") {
        const formatControl = screen
          .getByText("copilot.automaticFormat")
          .closest("button");
        expect(formatControl).toBeDisabled();
        expect(screen.getByText(/copilot.automaticFormatHint/)).toBeVisible();
      }
    },
  );

  it.each(["codex_oauth", "xai_oauth"])(
    "%s 忽略 Copilot 地址并保留自身协议与认证方式",
    (providerType) => {
      renderForm({
        name: "Managed OAuth Provider",
        settingsConfig: {
          env: { ANTHROPIC_BASE_URL: "https://api.githubcopilot.com" },
        },
        meta: {
          providerType,
          claudeDesktopMode: "proxy",
          apiFormat: "openai_responses",
        },
      });

      expect(
        screen.queryByText("copilot.automaticFormat"),
      ).not.toBeInTheDocument();
      expect(
        screen.queryByText("copilot.automaticFormatHint"),
      ).not.toBeInTheDocument();
      expect(
        screen.queryByTestId("copilot-auth-section"),
      ).not.toBeInTheDocument();
      expect(
        screen.getByTestId(
          providerType === "codex_oauth"
            ? "codex-oauth-section"
            : "xai-oauth-section",
        ),
      ).toBeVisible();
      if (providerType === "codex_oauth") {
        expect(
          screen
            .getAllByRole("combobox")
            .find((control) =>
              control.textContent?.includes(
                "OpenAI Responses API (需开启路由)",
              ),
            ),
        ).toBeEnabled();
      }
    },
  );

  it.each([
    "anthropic",
    "openai_chat",
    "openai_responses",
    "gemini_native",
  ] as const)("手动配置 Copilot 地址时禁用旧格式 %s 的手选", (apiFormat) => {
    renderForm({
      name: "Custom Copilot",
      settingsConfig: {
        env: {
          ANTHROPIC_BASE_URL: "https://api.githubcopilot.com",
          ANTHROPIC_AUTH_TOKEN: "test-token",
        },
      },
      meta: { claudeDesktopMode: "proxy", apiFormat },
    });

    expect(
      screen.getByText("copilot.automaticFormat").closest("button"),
    ).toBeDisabled();
    expect(screen.getByText("copilot.automaticFormatHint")).toBeVisible();
    expect(screen.getByLabelText("API Key")).toBeVisible();
    expect(
      screen.queryByTestId("copilot-auth-section"),
    ).not.toBeInTheDocument();
  });

  it.each([
    [
      "https://api.githubcopilot.com",
      "https://api.githubcopilot.com",
      "anthropic",
    ],
    ["https://api.example.com", "https://api.githubcopilot.com", "anthropic"],
    [
      "https://api.githubcopilot.com",
      "https://api.example.com",
      "gemini_native",
    ],
    ["https://api.example.com", "https://api.example.com", "gemini_native"],
  ])(
    "遗留 Gemini 格式从 %s 编辑为 %s 后保存为 %s",
    async (initialUrl, finalUrl, expectedFormat) => {
      const { onSubmit } = renderForm({
        name: "Legacy Gemini Provider",
        settingsConfig: {
          api_format: "gemini_native",
          env: {
            ANTHROPIC_BASE_URL: initialUrl,
            ANTHROPIC_AUTH_TOKEN: "test-token",
          },
        },
        meta: {
          claudeDesktopMode: "proxy",
          apiFormat: "gemini_native",
          claudeDesktopModelRoutes: {
            "claude-sonnet-5": { model: "upstream-model" },
          },
        },
      });

      fireEvent.change(screen.getByLabelText("providerForm.apiEndpoint"), {
        target: { value: finalUrl },
      });
      if (finalUrl.includes("githubcopilot.com")) {
        expect(
          screen.getByText("copilot.automaticFormat").closest("button"),
        ).toBeDisabled();
      }
      fireEvent.click(screen.getByRole("button", { name: "保存" }));

      await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
      const values = onSubmit.mock.calls[0][0];
      expect(values.meta.apiFormat).toBe(expectedFormat);
      expect(values.meta.providerType).toBeUndefined();
      expect(values.meta.authBinding).toBeUndefined();
      expect(JSON.parse(values.settingsConfig).env).toMatchObject({
        ANTHROPIC_BASE_URL: finalUrl,
        ANTHROPIC_AUTH_TOKEN: "test-token",
      });
    },
  );

  it("修改自定义上游地址时同步切换自动格式并保留原格式", async () => {
    renderForm({
      name: "Custom Provider",
      settingsConfig: {
        env: { ANTHROPIC_BASE_URL: "https://api.example.com" },
      },
      meta: { claudeDesktopMode: "proxy", apiFormat: "openai_chat" },
    });

    const formatControl = screen
      .getAllByRole("combobox")
      .find((control) =>
        control.textContent?.includes("OpenAI Chat Completions (需开启路由)"),
      );
    expect(formatControl).toBeEnabled();
    expect(
      screen.queryByText("copilot.automaticFormatHint"),
    ).not.toBeInTheDocument();

    const endpoint = screen.getByLabelText("providerForm.apiEndpoint");
    fireEvent.change(endpoint, {
      target: { value: "https://api.business.githubcopilot.com" },
    });
    expect(formatControl).toBeDisabled();
    await waitFor(() =>
      expect(formatControl).toHaveTextContent("copilot.automaticFormat"),
    );
    expect(screen.getByText("copilot.automaticFormatHint")).toBeVisible();

    fireEvent.change(endpoint, {
      target: { value: "https://api.example.com" },
    });
    expect(formatControl).toBeEnabled();
    expect(formatControl).toHaveTextContent(
      "OpenAI Chat Completions (需开启路由)",
    );
    expect(
      screen.queryByText("copilot.automaticFormatHint"),
    ).not.toBeInTheDocument();
  });

  it("新建自定义供应商默认使用直连并显示模型列表", () => {
    renderForm(undefined);

    expect(
      screen.getByRole("combobox", { name: "接入方式" }),
    ).toHaveTextContent("直连");
    expect(screen.getByText("模型列表")).toBeInTheDocument();
    expect(screen.queryByText("模型角色")).not.toBeInTheDocument();
  });

  it("直连预设保留预设模型列表", async () => {
    const user = userEvent.setup();
    const onSubmit = vi.fn();
    renderForm(undefined, onSubmit);

    await user.click(screen.getByRole("button", { name: /PackyCode/ }));

    expect(screen.getByDisplayValue("claude-sonnet-5")).toBeInTheDocument();
    expect(screen.getByDisplayValue("claude-opus-5")).toBeInTheDocument();
    expect(screen.getByDisplayValue("claude-haiku-4-5")).toBeInTheDocument();

    await user.clear(screen.getByDisplayValue("claude-sonnet-5"));
    await user.type(screen.getByLabelText("API Key"), "sk-test");
    await user.click(screen.getByRole("button", { name: "保存" }));

    await waitFor(() => expect(onSubmit).toHaveBeenCalled());
    expect(
      onSubmit.mock.calls[0][0].meta.claudeDesktopModelRoutes,
    ).toMatchObject({
      "claude-opus-5": { model: "claude-opus-5" },
      "claude-haiku-4-5": { model: "claude-haiku-4-5" },
    });
    expect(
      onSubmit.mock.calls[0][0].meta.claudeDesktopModelRoutes,
    ).not.toHaveProperty("claude-sonnet-5");
  });

  it("直连与模型映射分别保留自己的模型列表", async () => {
    Object.defineProperty(HTMLElement.prototype, "scrollIntoView", {
      configurable: true,
      value: vi.fn(),
    });
    const user = userEvent.setup();
    renderForm({
      name: "Proxy Provider",
      settingsConfig: {
        env: {
          ANTHROPIC_BASE_URL: "https://api.example.com",
          ANTHROPIC_AUTH_TOKEN: "sk-test",
        },
      },
      meta: {
        claudeDesktopMode: "proxy",
        claudeDesktopModelRoutes: {
          "claude-sonnet-5": {
            model: "upstream-sonnet",
          },
        },
      },
    });

    expect(screen.getByDisplayValue("upstream-sonnet")).toBeInTheDocument();

    await user.click(screen.getByRole("combobox", { name: "接入方式" }));
    await user.click(await screen.findByRole("option", { name: "直连" }));

    expect(screen.getByText("模型列表")).toBeInTheDocument();
    expect(
      screen.queryByPlaceholderText("claude-sonnet-4-6"),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByDisplayValue("claude-sonnet-5"),
    ).not.toBeInTheDocument();

    await user.click(screen.getByRole("combobox", { name: "接入方式" }));
    await user.click(await screen.findByRole("option", { name: "模型映射" }));

    expect(screen.getByDisplayValue("upstream-sonnet")).toBeInTheDocument();
  });

  it("编辑模型映射的菜单显示名时保持输入框焦点", () => {
    renderForm({
      name: "Proxy Provider",
      settingsConfig: {
        env: {
          ANTHROPIC_BASE_URL: "https://api.example.com",
          ANTHROPIC_AUTH_TOKEN: "sk-test",
        },
      },
      meta: {
        claudeDesktopMode: "proxy",
        claudeDesktopModelRoutes: {
          "claude-old": {
            model: "upstream-old",
          },
        },
      },
    });

    // 固定四档（Sonnet / Opus / Fable / Haiku）下有四个菜单显示名输入，取 Sonnet（首个）。
    const input = screen.getAllByPlaceholderText(
      "DeepSeek V4 Pro",
    )[0] as HTMLInputElement;
    input.focus();

    fireEvent.change(input, { target: { value: "DeepSeek V4 Pro" } });

    const currentInput = screen.getAllByPlaceholderText(
      "DeepSeek V4 Pro",
    )[0] as HTMLInputElement;
    expect(currentInput).toHaveValue("DeepSeek V4 Pro");
    expect(document.activeElement).toBe(currentInput);
  });

  it("编辑直连模型列表的模型 ID 时保持输入框焦点", () => {
    renderForm({
      name: "Direct Provider",
      settingsConfig: {
        env: {
          ANTHROPIC_BASE_URL: "https://api.example.com",
          ANTHROPIC_AUTH_TOKEN: "sk-test",
        },
      },
      meta: {
        claudeDesktopMode: "direct",
        claudeDesktopModelRoutes: {
          "claude-old": {
            model: "claude-old",
          },
        },
      },
    });

    const input = screen.getByPlaceholderText(
      "claude-sonnet-4-6",
    ) as HTMLInputElement;
    input.focus();

    fireEvent.change(input, { target: { value: "claude-12345" } });

    const currentInput = screen.getByPlaceholderText(
      "claude-sonnet-4-6",
    ) as HTMLInputElement;
    expect(currentInput).toHaveValue("claude-12345");
    expect(document.activeElement).toBe(currentInput);
  });

  // #6308: 菜单显示名是用户手输的中文，走输入法合成。合成期间任何父级回写都会
  // 替换掉浏览器自己管理的候选区。#6333 为 Hermes / OpenClaw 的同类行做了修复，
  // 这个编辑器此前仍是原生受控输入。
  it("模型映射的菜单显示名在输入法提交前不写回路由状态", async () => {
    const onSubmit = vi.fn();
    renderForm(
      {
        name: "Proxy Provider",
        settingsConfig: {
          env: {
            ANTHROPIC_BASE_URL: "https://api.example.com",
            ANTHROPIC_AUTH_TOKEN: "sk-test",
          },
        },
        meta: {
          claudeDesktopMode: "proxy",
          claudeDesktopModelRoutes: {
            "claude-old": {
              model: "upstream-old",
            },
          },
        },
      },
      onSubmit,
    );

    const input = screen.getAllByPlaceholderText(
      "DeepSeek V4 Pro",
    )[0] as HTMLInputElement;
    input.focus();

    fireEvent.compositionStart(input);
    fireEvent.change(input, { target: { value: "深度求索" } });

    // 候选文本留在本地草稿里，输入框既不被重建也不丢焦点。
    expect(input).toHaveValue("深度求索");
    expect(document.activeElement).toBe(input);

    fireEvent.compositionEnd(input, {
      data: "深度求索 V4 Pro",
      target: { value: "深度求索 V4 Pro" },
    });

    expect(screen.getAllByPlaceholderText("DeepSeek V4 Pro")[0]).toHaveValue(
      "深度求索 V4 Pro",
    );

    // 显示值对不足以说明问题：原生受控输入没有 compositionend 处理器，界面上留着
    // 合成后的文本，写进路由的却仍是合成中途那半截。所以要断言落库的值。
    fireEvent.click(screen.getByRole("button", { name: "保存" }));

    await waitFor(() => expect(onSubmit).toHaveBeenCalled());
    expect(
      onSubmit.mock.calls[0][0].meta.claudeDesktopModelRoutes["claude-sonnet-5"]
        .labelOverride,
    ).toBe("深度求索 V4 Pro");
  });

  it("代理模式始终渲染 Sonnet / Opus / Fable / Haiku 四档（即使只配了一档）", () => {
    renderForm({
      name: "Proxy Provider",
      settingsConfig: {
        env: {
          ANTHROPIC_BASE_URL: "https://api.example.com",
          ANTHROPIC_AUTH_TOKEN: "sk-test",
        },
      },
      meta: {
        claudeDesktopMode: "proxy",
        claudeDesktopModelRoutes: {
          "claude-sonnet-4-6": { model: "upstream-sonnet" },
        },
      },
    });

    // 固定四档：每档各一个「菜单显示名」输入框，无论初始只配了几档。
    // Haiku 档的占位示例是 "DeepSeek V4 Flash"、其余三档是 "DeepSeek V4 Pro"
    // （见组件的 role-consistent 占位逻辑），故用正则同时匹配两种占位、数满四档。
    expect(
      screen.getAllByPlaceholderText(/DeepSeek V4 (Pro|Flash)/),
    ).toHaveLength(4);
  });

  it("代理模式初始无路由且默认路由未就绪时不渲染空四档", () => {
    // mock 的 getClaudeDesktopDefaultRoutes 返回 []，模拟默认路由尚未就绪。
    // 修复前：normalizeProxyRows([]) 会渲染空行并把 routes.length 撑起来，
    // 永久挡住 seed effect 的默认路由回填。修复后应保持空、等待 seed。
    renderForm({
      name: "Proxy Provider",
      settingsConfig: {
        env: {
          ANTHROPIC_BASE_URL: "https://api.example.com",
          ANTHROPIC_AUTH_TOKEN: "sk-test",
        },
      },
      meta: {
        claudeDesktopMode: "proxy",
        claudeDesktopModelRoutes: {},
      },
    });

    expect(screen.queryAllByPlaceholderText("DeepSeek V4 Pro")).toHaveLength(0);
  });

  it("保存模型映射时补齐固定四档并把留空档回填为 Sonnet 模型", async () => {
    const onSubmit = vi.fn();
    renderForm(
      {
        name: "Proxy Provider",
        settingsConfig: {
          env: {
            ANTHROPIC_BASE_URL: "https://api.example.com",
            ANTHROPIC_AUTH_TOKEN: "sk-test",
          },
        },
        meta: {
          claudeDesktopMode: "proxy",
          claudeDesktopModelRoutes: {
            "claude-old": {
              model: "upstream-old",
            },
          },
        },
      },
      onSubmit,
    );

    fireEvent.click(screen.getByRole("button", { name: "保存" }));

    await waitFor(() => expect(onSubmit).toHaveBeenCalled());
    const submitted = onSubmit.mock.calls[0][0];
    // claude-old 迁移到 Sonnet；留空的 Opus / Fable / Haiku 回填为 Sonnet 的
    // 上游模型，保证落库四档齐全，子 agent 调用的各档始终可解析。
    expect(submitted.meta.claudeDesktopModelRoutes).toMatchObject({
      "claude-sonnet-5": {
        model: "upstream-old",
        labelOverride: "upstream-old",
      },
      "claude-opus-5": { model: "upstream-old" },
      "claude-fable-5": { model: "upstream-old" },
      "claude-haiku-4-5": { model: "upstream-old" },
    });
    expect(Object.keys(submitted.meta.claudeDesktopModelRoutes).sort()).toEqual(
      [
        "claude-fable-5",
        "claude-haiku-4-5",
        "claude-opus-5",
        "claude-sonnet-5",
      ],
    );
  });

  it("编辑映射卡只改实际请求模型时，自动填出的菜单显示名跟着更新（#9203）", async () => {
    const onSubmit = vi.fn();
    renderForm(
      {
        name: "Proxy Provider",
        settingsConfig: {
          env: {
            ANTHROPIC_BASE_URL: "https://api.example.com",
            ANTHROPIC_AUTH_TOKEN: "sk-test",
          },
        },
        meta: {
          claudeDesktopMode: "proxy",
          claudeDesktopModelRoutes: {
            "claude-sonnet-5": {
              model: "old-model",
              labelOverride: "old-model",
            },
            "claude-opus-5": {
              model: "old-model",
              labelOverride: "My Opus",
            },
          },
        },
      },
      onSubmit,
    );

    // 前三档（Sonnet / Opus / Fable）的实际请求模型占位都是 deepseek-v4-pro。
    const [sonnetModel, opusModel] =
      screen.getAllByPlaceholderText("deepseek-v4-pro");
    fireEvent.change(sonnetModel, { target: { value: "new-model" } });
    fireEvent.change(opusModel, { target: { value: "new-opus" } });
    fireEvent.click(screen.getByRole("button", { name: "保存" }));

    await waitFor(() => expect(onSubmit).toHaveBeenCalled());
    const routes = onSubmit.mock.calls[0][0].meta.claudeDesktopModelRoutes;
    // 显示名原本就是自动回落出来的模型名：跟着换成新模型。
    expect(routes["claude-sonnet-5"]).toMatchObject({
      model: "new-model",
      labelOverride: "new-model",
    });
    // 用户自己起的显示名保持不动。
    expect(routes["claude-opus-5"]).toMatchObject({
      model: "new-opus",
      labelOverride: "My Opus",
    });
  });

  it("回填空档时继承 Sonnet 的 1M 声明", async () => {
    const onSubmit = vi.fn();
    renderForm(
      {
        name: "Proxy Provider",
        settingsConfig: {
          env: {
            ANTHROPIC_BASE_URL: "https://api.example.com",
            ANTHROPIC_AUTH_TOKEN: "sk-test",
          },
        },
        meta: {
          claudeDesktopMode: "proxy",
          claudeDesktopModelRoutes: {
            "claude-sonnet-4-6": { model: "deepseek-v4-pro", supports1m: true },
          },
        },
      },
      onSubmit,
    );

    fireEvent.click(screen.getByRole("button", { name: "保存" }));

    await waitFor(() => expect(onSubmit).toHaveBeenCalled());
    const routes = onSubmit.mock.calls[0][0].meta.claudeDesktopModelRoutes;
    // 留空的 Opus / Haiku 回填同一上游模型，1M 声明应与 Sonnet 一致。
    expect(routes["claude-sonnet-5"]).toMatchObject({
      model: "deepseek-v4-pro",
      supports1m: true,
    });
    expect(routes["claude-opus-5"]).toMatchObject({
      model: "deepseek-v4-pro",
      supports1m: true,
    });
    expect(routes["claude-haiku-4-5"]).toMatchObject({
      model: "deepseek-v4-pro",
      supports1m: true,
    });
  });

  it("保存直连模型列表时不会保留旧 route 作为隐藏映射目标", async () => {
    const onSubmit = vi.fn();
    renderForm(
      {
        name: "Direct Provider",
        settingsConfig: {
          env: {
            ANTHROPIC_BASE_URL: "https://api.example.com",
            ANTHROPIC_AUTH_TOKEN: "sk-test",
          },
        },
        meta: {
          claudeDesktopMode: "direct",
          claudeDesktopModelRoutes: {
            "claude-old": {
              model: "claude-old",
            },
          },
        },
      },
      onSubmit,
    );

    fireEvent.click(screen.getByRole("button", { name: "保存" }));

    await waitFor(() => expect(onSubmit).toHaveBeenCalled());
    const submitted = onSubmit.mock.calls[0][0];
    expect(submitted.meta.claudeDesktopModelRoutes).toMatchObject({
      "claude-sonnet-5": {
        model: "claude-sonnet-5",
      },
    });
  });

  it("不允许保存需要重新登录的 Codex OAuth 账号", async () => {
    authState.codexReauthRequired = true;
    const onSubmit = vi.fn();
    renderForm(
      {
        name: "Codex OAuth Provider",
        category: "third_party",
        settingsConfig: { env: {} },
        meta: {
          providerType: "codex_oauth",
          authBinding: {
            source: "managed_account",
            authProvider: "codex_oauth",
            accountId: "acct-managed",
          },
          claudeDesktopMode: "proxy",
          claudeDesktopModelRoutes: {
            "claude-sonnet-5": { model: "upstream-model" },
          },
        },
      },
      onSubmit,
    );

    fireEvent.click(screen.getByRole("button", { name: "保存" }));

    await waitFor(() =>
      expect(toastMocks.error).toHaveBeenCalledWith(
        "已绑定账号不存在或需要重新登录，请重新选择账号",
      ),
    );
    expect(onSubmit).not.toHaveBeenCalled();
  });

  it("未选择账号时不允许保存需要重新登录的 Codex OAuth 默认账号", async () => {
    authState.codexReauthRequired = true;
    const onSubmit = vi.fn();
    renderForm(
      {
        name: "Codex OAuth Default Account Provider",
        category: "third_party",
        settingsConfig: { env: {} },
        meta: {
          providerType: "codex_oauth",
          claudeDesktopMode: "proxy",
          claudeDesktopModelRoutes: {
            "claude-sonnet-5": { model: "upstream-model" },
          },
        },
      },
      onSubmit,
    );

    fireEvent.click(screen.getByRole("button", { name: "保存" }));

    await waitFor(() =>
      expect(toastMocks.error).toHaveBeenCalledWith(
        "已绑定账号不存在或需要重新登录，请重新选择账号",
      ),
    );
    expect(onSubmit).not.toHaveBeenCalled();
  });

  it("a Copilot route can be set to the virtual model while other roles stay concrete, saving without strategy meta", async () => {
    authState.copilotAuthenticated = true;
    const onSubmit = vi.fn();
    renderForm(
      {
        name: "Copilot Provider",
        category: "third_party",
        settingsConfig: {
          env: {
            ANTHROPIC_BASE_URL: "https://api.individual.githubcopilot.com",
            ANTHROPIC_AUTH_TOKEN: "copilot-placeholder",
          },
        },
        meta: {
          providerType: "github_copilot",
          claudeDesktopMode: "proxy",
          claudeDesktopModelRoutes: {
            "claude-sonnet-5": { model: "gpt-4o" },
          },
        },
      },
      onSubmit,
    );

    expect(screen.getByText("模型角色")).toBeVisible();
    const modelInputs = screen.getAllByPlaceholderText(/deepseek-v4/);
    fireEvent.change(modelInputs[0], {
      target: { value: "copilot-fusion-auto" },
    });
    fireEvent.change(modelInputs[1], { target: { value: "gpt-4o" } });

    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));

    const saved = onSubmit.mock.calls[0][0];
    expect(
      Object.keys((saved.meta ?? {}) as Record<string, unknown>),
    ).not.toContain("copilotModelSelection");
    expect(
      saved.meta?.claudeDesktopModelRoutes?.["claude-sonnet-5"]?.model,
    ).toBe("copilot-fusion-auto");
    expect(saved.meta?.claudeDesktopModelRoutes?.["claude-opus-5"]?.model).toBe(
      "gpt-4o",
    );
  });

  it("does not list Auto until the Copilot account catalogue advertises it", async () => {
    authState.copilotAuthenticated = true;
    renderForm({
      name: "Copilot Provider",
      category: "third_party",
      settingsConfig: {
        env: {
          ANTHROPIC_BASE_URL: "https://api.individual.githubcopilot.com",
          ANTHROPIC_AUTH_TOKEN: "copilot-placeholder",
        },
      },
      meta: {
        providerType: "github_copilot",
        claudeDesktopMode: "proxy",
        claudeDesktopModelRoutes: {
          "claude-sonnet-5": { model: "gpt-4o" },
        },
      },
    });

    const modelInputs = screen.getAllByPlaceholderText(/deepseek-v4/);
    expect(
      within(modelInputs[0].parentElement as HTMLElement).queryByRole(
        "button",
        {
          name: "Select model",
        },
      ),
    ).not.toBeInTheDocument();
  });

  it("legacy fusion strategy meta is inert: the route table shows the saved virtual rows and saving keeps them", async () => {
    authState.copilotAuthenticated = true;
    const onSubmit = vi.fn();
    renderForm(
      {
        name: "Copilot Provider",
        category: "third_party",
        settingsConfig: {
          env: {
            ANTHROPIC_BASE_URL: "https://api.individual.githubcopilot.com",
            ANTHROPIC_AUTH_TOKEN: "copilot-placeholder",
          },
        },
        meta: {
          providerType: "github_copilot",
          copilotModelSelection: "fusion",
          claudeDesktopMode: "proxy",
          claudeDesktopModelRoutes: {
            "claude-sonnet-5": { model: "copilot-fusion-auto" },
            "claude-opus-5": { model: "copilot-fusion-auto" },
          },
          copilotSavedFixedDesktopRoutes: {
            "claude-sonnet-5": { model: "persisted-fixed-sonnet" },
          },
        } as unknown as ProviderMeta,
      },
      onSubmit,
    );

    // 旧版策略选择器已不存在，路由表直接可见，虚拟行照常显示。
    expect(screen.queryByRole("combobox", { name: "模型选择策略" })).toBeNull();
    expect(screen.getByText("模型角色")).toBeVisible();
    expect(screen.getAllByDisplayValue("copilot-fusion-auto").length).toBe(2);

    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));

    const saved = onSubmit.mock.calls[0][0];
    expect(
      saved.meta?.claudeDesktopModelRoutes?.["claude-sonnet-5"]?.model,
    ).toBe("copilot-fusion-auto");
    expect(saved.meta?.claudeDesktopModelRoutes?.["claude-opus-5"]?.model).toBe(
      "copilot-fusion-auto",
    );
  });
  it("模型映射模式下显示「完整 URL」开关并随保存写入 meta（#8393）", async () => {
    const user = userEvent.setup();
    const onSubmit = vi.fn();
    renderForm(
      {
        name: "Zhipu Proxy Provider",
        settingsConfig: {
          env: {
            ANTHROPIC_BASE_URL: "https://open.bigmodel.cn/api/paas/v4",
            ANTHROPIC_AUTH_TOKEN: "sk-test",
          },
        },
        meta: {
          claudeDesktopMode: "proxy",
          apiFormat: "openai_chat",
          claudeDesktopModelRoutes: {
            "claude-sonnet-5": { model: "glm-4.6" },
          },
        },
      },
      onSubmit,
    );

    const toggle = screen.getByRole("switch", { name: "完整 URL" });
    expect(toggle).not.toBeChecked();

    await user.click(toggle);
    fireEvent.click(screen.getByRole("button", { name: "保存" }));

    await waitFor(() => expect(onSubmit).toHaveBeenCalled());
    expect(onSubmit.mock.calls[0][0].meta.isFullUrl).toBe(true);
  });

  it("已有的完整 URL 标记在编辑时回显为开启（#8393）", () => {
    renderForm({
      name: "Proxy Provider",
      settingsConfig: {
        env: {
          ANTHROPIC_BASE_URL: "https://open.bigmodel.cn/api/paas/v4",
          ANTHROPIC_AUTH_TOKEN: "sk-test",
        },
      },
      meta: {
        claudeDesktopMode: "proxy",
        apiFormat: "openai_chat",
        isFullUrl: true,
        claudeDesktopModelRoutes: {
          "claude-sonnet-5": { model: "glm-4.6" },
        },
      },
    });

    expect(screen.getByRole("switch", { name: "完整 URL" })).toBeChecked();
  });

  it("直连模式不显示「完整 URL」开关（#8393）", () => {
    renderForm({
      name: "Direct Provider",
      settingsConfig: {
        env: {
          ANTHROPIC_BASE_URL: "https://api.example.com",
          ANTHROPIC_AUTH_TOKEN: "sk-test",
        },
      },
      meta: {
        claudeDesktopMode: "direct",
        isFullUrl: true,
        claudeDesktopModelRoutes: {
          "claude-sonnet-5": { model: "claude-sonnet-5" },
        },
      },
    });

    expect(
      screen.queryByRole("switch", { name: "完整 URL" }),
    ).not.toBeInTheDocument();
  });

  it("托管 OAuth 供应商不显示「完整 URL」开关（#8393）", () => {
    renderForm({
      name: "Codex OAuth Provider",
      category: "third_party",
      settingsConfig: { env: {} },
      meta: {
        providerType: "codex_oauth",
        authBinding: {
          source: "managed_account",
          authProvider: "codex_oauth",
          accountId: "acct-managed",
        },
        claudeDesktopMode: "proxy",
        claudeDesktopModelRoutes: {
          "claude-sonnet-5": { model: "upstream-model" },
        },
      },
    });

    expect(
      screen.queryByRole("switch", { name: "完整 URL" }),
    ).not.toBeInTheDocument();
  });

  it("从模型映射切回直连时清掉完整 URL 标记（#8393）", async () => {
    const user = userEvent.setup();
    const onSubmit = vi.fn();
    renderForm(
      {
        name: "Proxy Provider",
        settingsConfig: {
          env: {
            ANTHROPIC_BASE_URL: "https://open.bigmodel.cn/api/paas/v4",
            ANTHROPIC_AUTH_TOKEN: "sk-test",
          },
        },
        meta: {
          claudeDesktopMode: "proxy",
          apiFormat: "openai_chat",
          isFullUrl: true,
          claudeDesktopModelRoutes: {
            "claude-sonnet-5": { model: "glm-4.6" },
          },
        },
      },
      onSubmit,
    );

    await user.click(screen.getByRole("combobox", { name: "接入方式" }));
    await user.click(await screen.findByRole("option", { name: "直连" }));

    fireEvent.click(screen.getByRole("button", { name: "保存" }));

    await waitFor(() => expect(onSubmit).toHaveBeenCalled());
    expect(onSubmit.mock.calls[0][0].meta.isFullUrl).toBeUndefined();
  });
});
