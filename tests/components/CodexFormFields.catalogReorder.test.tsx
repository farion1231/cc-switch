import type { ComponentProps } from "react";
import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { FormProvider, useForm } from "react-hook-form";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { renderWithQueryClient as render } from "../utils/testQueryClient";
import {
  CodexFormFields,
  reorderCatalogRows,
} from "@/components/providers/forms/CodexFormFields";

vi.mock("@/hooks/useModelMetadataFill", () => ({
  useModelMetadataFill: () => () => {},
}));

type Props = ComponentProps<typeof CodexFormFields>;

function makeProps(overrides: Partial<Props> = {}): Props {
  return {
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
    apiFormat: "openai_responses",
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
    proxyUrl: "",
    onProxyUrlChange: vi.fn(),
    localProxyHeadersOverride: "",
    onLocalProxyHeadersOverrideChange: vi.fn(),
    localProxyBodyOverride: "",
    onLocalProxyBodyOverrideChange: vi.fn(),
    ...overrides,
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

const DRAG_HANDLE = /^(provider\.dragHandle|拖拽排序)$/;

const rows = (...models: string[]) =>
  models.map((model, i) => ({ rowId: `r${i}`, model }));

describe("per-model capabilities", () => {
  // jsdom 没有 scrollIntoView，Radix 下拉打开时会调。
  beforeEach(() => {
    Element.prototype.scrollIntoView = vi.fn();
  });

  it.each(["auto", "openai_chat", "openai_responses"] as const)(
    "hides unsupported Fast and Lite for Copilot %s",
    (copilotApiFormat) => {
      render(
        <Harness
          {...makeProps({
            isCopilotPreset: true,
            copilotApiFormat,
            apiFormat: "openai_responses",
            catalogModels: [{ model: "model-1", fast: true, lite: true }],
          })}
        />,
      );
      expect(screen.queryByRole("combobox", { name: "Fast" })).toBeNull();
      expect(screen.queryByRole("combobox", { name: "Lite" })).toBeNull();
    },
  );
  it("shows stored Fast and Lite and updates the selected row", async () => {
    const user = userEvent.setup();
    const onCatalogModelsChange = vi.fn();
    render(
      <Harness
        {...makeProps({
          catalogModels: [{ model: "model-1", fast: true, lite: true }],
          onCatalogModelsChange,
        })}
      />,
    );
    expect(screen.getByRole("combobox", { name: "Fast" })).toHaveTextContent(
      "开启",
    );
    await user.click(screen.getByRole("combobox", { name: "Lite" }));
    await user.click(await screen.findByRole("option", { name: "关闭" }));
    expect(onCatalogModelsChange).toHaveBeenLastCalledWith(
      expect.arrayContaining([
        expect.objectContaining({ model: "model-1", fast: true, lite: false }),
      ]),
    );
  });

  it.each(["openai_responses", "openai_chat", "anthropic"] as const)(
    "sets and resets classic sub-agent tools for one row using %s",
    async (apiFormat) => {
      const user = userEvent.setup();
      const onCatalogModelsChange = vi.fn();
      render(
        <Harness
          {...makeProps({
            apiFormat,
            catalogModels: [
              { model: "copilot/gpt-6-sol", multiAgentVersion: "v1" },
              { model: "gpt-6-sol" },
            ],
            onCatalogModelsChange,
          })}
        />,
      );
      const [classic, other] = screen.getAllByRole("combobox", {
        name: "子 agent 工具",
      });
      expect(classic).toHaveTextContent("经典");
      expect(other).toHaveTextContent("默认");
      await user.click(classic);
      await user.click(await screen.findByRole("option", { name: "默认" }));
      expect(onCatalogModelsChange).toHaveBeenLastCalledWith([
        expect.objectContaining({
          model: "copilot/gpt-6-sol",
          multiAgentVersion: undefined,
        }),
        expect.objectContaining({ model: "gpt-6-sol" }),
      ]);
      await user.click(classic);
      await user.click(await screen.findByRole("option", { name: "经典" }));
      expect(onCatalogModelsChange).toHaveBeenLastCalledWith([
        expect.objectContaining({
          model: "copilot/gpt-6-sol",
          multiAgentVersion: "v1",
        }),
        expect.objectContaining({ model: "gpt-6-sol" }),
      ]);
    },
  );

  it("syncs a sub-agent-only prop change without echoing it back", async () => {
    const props = makeProps({ catalogModels: [{ model: "model-1" }] });
    const { rerender } = render(<Harness {...props} />);
    expect(
      screen.getByRole("combobox", { name: "子 agent 工具" }),
    ).toHaveTextContent("默认");
    rerender(
      <Harness
        {...props}
        catalogModels={[{ model: "model-1", multiAgentVersion: "v1" }]}
      />,
    );
    await waitFor(() =>
      expect(
        screen.getByRole("combobox", { name: "子 agent 工具" }),
      ).toHaveTextContent("经典"),
    );
    expect(props.onCatalogModelsChange).not.toHaveBeenCalled();
  });

  it("sets and resets the tool mode of a row", async () => {
    const user = userEvent.setup();
    const onCatalogModelsChange = vi.fn();
    render(
      <Harness
        {...makeProps({
          catalogModels: [{ model: "model-1" }],
          onCatalogModelsChange,
        })}
      />,
    );
    const box = screen.getByRole("combobox", { name: "工具模式" });
    expect(box).toHaveTextContent("默认");
    await user.click(box);
    await user.click(await screen.findByRole("option", { name: "Code Mode" }));
    expect(onCatalogModelsChange).toHaveBeenLastCalledWith([
      expect.objectContaining({ model: "model-1", toolMode: "code_mode_only" }),
    ]);
    await user.click(box);
    await user.click(await screen.findByRole("option", { name: "默认" }));
    expect(onCatalogModelsChange).toHaveBeenLastCalledWith([
      expect.objectContaining({ model: "model-1", toolMode: undefined }),
    ]);
  });

  // 转换协议、Copilot 不认它；xAI 登录经路由会丢掉 Code Mode 用的自定义工具。
  it.each([
    { apiFormat: "openai_chat" },
    { apiFormat: "anthropic" },
    { isCopilotPreset: true },
    { isXaiOauthPreset: true },
  ] as Partial<Props>[])("hides the tool mode for %o", (overrides) => {
    render(
      <Harness
        {...makeProps({
          catalogModels: [{ model: "model-1", toolMode: "code_mode_only" }],
          ...overrides,
        })}
      />,
    );
    expect(screen.queryByRole("combobox", { name: "工具模式" })).toBeNull();
  });

  it("says the default is off and resets overrides", async () => {
    const user = userEvent.setup();
    const onCatalogModelsChange = vi.fn();
    render(
      <Harness
        {...makeProps({
          catalogModels: [{ model: "model-1" }],
          onCatalogModelsChange,
        })}
      />,
    );
    const fast = screen.getByRole("combobox", { name: "Fast" });
    const lite = screen.getByRole("combobox", { name: "Lite" });
    expect(fast).toHaveTextContent("默认（关）");
    expect(lite).toHaveTextContent("默认（关）");
    expect(
      screen.queryByRole("switch", { name: /保留官方 Fast 档/ }),
    ).toBeNull();

    const choose = async (box: HTMLElement, option: string) => {
      await user.click(box);
      await user.click(await screen.findByRole("option", { name: option }));
    };
    await choose(fast, "开启");
    expect(onCatalogModelsChange).toHaveBeenLastCalledWith(
      expect.arrayContaining([expect.objectContaining({ fast: true })]),
    );
    await choose(fast, "默认（关）");
    expect(onCatalogModelsChange).toHaveBeenLastCalledWith(
      expect.arrayContaining([expect.objectContaining({ fast: undefined })]),
    );
    await choose(lite, "开启");
    expect(onCatalogModelsChange).toHaveBeenLastCalledWith(
      expect.arrayContaining([expect.objectContaining({ lite: true })]),
    );
  });
});

// #7688：glm-5.3 行改名成 glm-5.3-flash 后沿用了它隐藏的 ["text"]，Codex 拦下图片；
// 界面上又没有改回来的地方。
describe("hidden image-input declaration", () => {
  const textOnlyRow = {
    model: "glm-5.3",
    displayName: "GLM-5.3",
    contextWindow: "1048576",
    inputModalities: ["text"],
  };

  it("drops it when the row's model changes", async () => {
    const onCatalogModelsChange = vi.fn();
    render(
      <Harness
        {...makeProps({
          codexModel: "glm-5.3",
          catalogModels: [textOnlyRow],
          onCatalogModelsChange,
        })}
      />,
    );
    fireEvent.change(screen.getByRole("textbox", { name: "实际请求模型" }), {
      target: { value: "glm-5.3-flash" },
    });
    await waitFor(() =>
      expect(onCatalogModelsChange).toHaveBeenLastCalledWith([
        expect.objectContaining({ model: "glm-5.3-flash" }),
      ]),
    );
    expect(onCatalogModelsChange.mock.calls.at(-1)?.[0][0]).not.toHaveProperty(
      "inputModalities",
    );
  });

  it("keeps it when only other fields change", async () => {
    const onCatalogModelsChange = vi.fn();
    render(
      <Harness
        {...makeProps({
          codexModel: "glm-5.3",
          catalogModels: [textOnlyRow],
          onCatalogModelsChange,
        })}
      />,
    );
    fireEvent.change(screen.getByRole("textbox", { name: "菜单显示名" }), {
      target: { value: "GLM 5.3" },
    });
    await waitFor(() =>
      expect(onCatalogModelsChange).toHaveBeenLastCalledWith([
        expect.objectContaining({
          model: "glm-5.3",
          displayName: "GLM 5.3",
          inputModalities: ["text"],
        }),
      ]),
    );
  });
});

describe("reorderCatalogRows", () => {
  it("makes the row moved to the top the new default model", () => {
    const result = reorderCatalogRows(rows("a", "b", "c"), "r2", "r0", "a");
    expect(result?.rows.map((row) => row.model)).toEqual(["c", "a", "b"]);
    expect(result?.defaultModel).toBe("c");
  });

  it("keeps the default when the first row stays in place", () => {
    const result = reorderCatalogRows(rows("a", "b", "c"), "r2", "r1", "a");
    expect(result?.rows.map((row) => row.model)).toEqual(["a", "c", "b"]);
    expect(result?.defaultModel).toBeUndefined();
  });

  it("skips a blank row moved to the top, like removing a row does", () => {
    const result = reorderCatalogRows(rows("a", "b", ""), "r2", "r0", "a");
    expect(result?.rows.map((row) => row.model)).toEqual(["", "a", "b"]);
    expect(result?.defaultModel).toBeUndefined();
    const moved = reorderCatalogRows(rows("a", "", "c"), "r0", "r2", "a");
    expect(moved?.rows.map((row) => row.model)).toEqual(["", "c", "a"]);
    expect(moved?.defaultModel).toBe("c");
  });

  it("leaves the default alone when the first row does not stand for it", () => {
    const result = reorderCatalogRows(rows("a", "b"), "r1", "r0", null);
    expect(result?.rows.map((row) => row.model)).toEqual(["b", "a"]);
    expect(result?.defaultModel).toBeUndefined();
  });

  it("returns null for a drop on itself or an unknown row", () => {
    expect(reorderCatalogRows(rows("a", "b"), "r0", "r0", "a")).toBeNull();
    expect(reorderCatalogRows(rows("a", "b"), "r0", "x", "a")).toBeNull();
  });
});

describe("Codex model list drag handles", () => {
  beforeEach(() => {
    // jsdom 没有布局：按在父元素里的位置给每个元素一个竖排的矩形，键盘拖动才找得到下一行。
    vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(
      function (this: Element) {
        const siblings = this.parentElement
          ? Array.from(this.parentElement.children)
          : [];
        const top = Math.max(siblings.indexOf(this), 0) * 50;
        return {
          x: 0,
          y: top,
          top,
          left: 0,
          right: 600,
          bottom: top + 40,
          width: 600,
          height: 40,
          toJSON: () => ({}),
        } as DOMRect;
      },
    );
  });
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("hides the handle while there is only one row", () => {
    render(
      <Harness {...makeProps({ catalogModels: [{ model: "model-1" }] })} />,
    );
    expect(screen.getByRole("button", { name: DRAG_HANDLE })).toBeDisabled();
  });

  it("moves a row to the top with the keyboard and makes it the default", async () => {
    const props = makeProps({
      catalogModels: [{ model: "model-1" }, { model: "model-2" }],
    });
    render(<Harness {...props} />);
    const handles = screen.getAllByRole("button", {
      name: DRAG_HANDLE,
    });
    expect(handles).toHaveLength(2);

    const second = handles[1];
    second.focus();
    // KeyboardSensor 在下一个 tick 才开始听方向键，量位置也是异步的：每一步之后等一下。
    const press = async (code: string, key: string) => {
      await act(async () => {
        fireEvent.keyDown(second, { code, key });
        await new Promise((resolve) => setTimeout(resolve, 20));
      });
    };
    await press("Space", " ");
    await press("ArrowUp", "ArrowUp");
    await press("Space", " ");

    expect(props.onModelChange).toHaveBeenCalledWith("model-2");
    await waitFor(() =>
      expect(props.onCatalogModelsChange).toHaveBeenLastCalledWith([
        expect.objectContaining({ model: "model-2" }),
        expect.objectContaining({ model: "model-1" }),
      ]),
    );
  });
});
