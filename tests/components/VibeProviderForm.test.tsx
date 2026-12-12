import type { ReactElement } from "react";
import { QueryClientProvider } from "@tanstack/react-query";
import {
  fireEvent,
  render as rtlRender,
  screen,
  waitFor,
} from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { VibeProviderForm } from "@/components/providers/forms/VibeProviderForm";
import { createTestQueryClient } from "../utils/testQueryClient";

vi.mock("@/components/providers/forms/ProviderPresetSelector", () => ({
  ProviderPresetSelector: ({
    presetEntries,
    onPresetChange,
  }: {
    presetEntries: { id: string; preset: { name: string } }[];
    onPresetChange: (id: string) => void;
  }) => (
    <div>
      {presetEntries.map((entry) => (
        <button
          key={entry.id}
          type="button"
          onClick={() => onPresetChange(entry.id)}
        >
          {entry.preset.name}
        </button>
      ))}
    </div>
  ),
}));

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

const customSettings = {
  provider: {
    name: "openrouter",
    api_base: "https://openrouter.ai/api/v1",
    api_style: "openai",
    backend: "generic",
    api_key_env_var: "OPENROUTER_API_KEY",
    request_timeout: 60,
  },
  models: [
    {
      name: "mistralai/mistral-medium-3.5",
      alias: "relay-fast",
      provider: "openrouter",
      context_window: 262144,
    },
  ],
  defaultModel: "relay-fast",
  apiKey: "sk-secret",
  advanced: { keep: true },
};

describe("VibeProviderForm", () => {
  it("keeps advanced fields, the key and aliases when a custom card is edited", async () => {
    const submit = vi.fn();
    render(
      <VibeProviderForm
        appId="vibe"
        providerId="openrouter"
        initialData={{ name: "OpenRouter", settingsConfig: customSettings }}
        submitLabel="Save"
        onSubmit={submit}
        onCancel={() => {}}
      />,
    );

    // 标识就是配置里的 provider.name：添加之后不能再改
    expect(screen.getByLabelText(/opencode\.providerKey/)).toHaveValue(
      "openrouter",
    );
    expect(screen.getByLabelText(/opencode\.providerKey/)).toBeDisabled();

    fireEvent.change(screen.getByLabelText("opencode.modelId"), {
      target: { value: "mistralai/mistral-large" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    const values = submit.mock.calls[0][0];
    expect(values.providerKey).toBe("openrouter");
    expect(values.presetCategory).toBe("custom");

    const saved = JSON.parse(values.settingsConfig);
    expect(saved.provider).toEqual({
      ...customSettings.provider,
      name: "openrouter",
    });
    // 高级字段和模型上认不出来的字段都原样留着
    expect(saved.advanced).toEqual({ keep: true });
    expect(saved.models).toEqual([
      {
        name: "mistralai/mistral-large",
        alias: "relay-fast",
        provider: "openrouter",
        context_window: 262144,
      },
    ]);
    expect(saved.defaultModel).toBe("relay-fast");
    expect(saved.apiKey).toBe("sk-secret");
  });

  it("keeps a custom card locked to its ID and rejects malformed credential fields in JSON", () => {
    render(
      <VibeProviderForm
        appId="vibe"
        providerId="openrouter"
        initialData={{ name: "OpenRouter", settingsConfig: customSettings }}
        submitLabel="Save"
        onSubmit={vi.fn()}
        onCancel={() => {}}
      />,
    );
    const json = screen.getByLabelText("provider.configJson");
    const save = screen.getByRole("button", { name: "Save" });
    fireEvent.change(json, {
      target: {
        value: JSON.stringify({
          ...customSettings,
          provider: { ...customSettings.provider, name: "other" },
        }),
      },
    });
    expect(save).toBeDisabled();
    expect(screen.getByRole("alert")).toHaveTextContent(
      "vibe.form.restoreProviderName",
    );
    expect(screen.getByLabelText(/opencode\.providerKey/)).toHaveValue(
      "openrouter",
    );
    for (const change of [
      { provider: { ...customSettings.provider, api_key_env_var: 1 } },
      { apiKey: {} },
    ]) {
      fireEvent.change(json, {
        target: { value: JSON.stringify({ ...customSettings, ...change }) },
      });
      expect(save).toBeDisabled();
      expect(screen.getByRole("alert")).toHaveTextContent(
        "jsonEditor.invalidJson",
      );
    }
    fireEvent.change(json, {
      target: { value: JSON.stringify(customSettings) },
    });
    expect(save).toBeEnabled();
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("saves only the default model alias for the official card", async () => {
    const submit = vi.fn();
    render(
      <VibeProviderForm
        appId="vibe"
        providerId="mistral"
        initialData={{
          name: "Mistral Vibe",
          category: "official",
          // 库里的旧数据可能带着自定义字段和 Key：官方卡保存时只留别名
          settingsConfig: {
            defaultModel: "mistral-medium-3.5",
            provider: { name: "mistral", api_base: "https://api.mistral.ai" },
            models: [
              {
                name: "mistral-medium-3.5",
                alias: "mistral-medium-3.5",
                provider: "mistral",
              },
            ],
            apiKey: "sk-leak",
          },
        }}
        submitLabel="Save"
        onSubmit={submit}
        onCancel={() => {}}
      />,
    );

    // 官方卡走 Vibe 自己的登录：没有地址、Key 和模型表
    expect(
      screen.queryByLabelText(/providerForm\.apiEndpoint/),
    ).not.toBeInTheDocument();
    expect(screen.queryByLabelText("API Key")).not.toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("vibe.form.defaultModel"), {
      target: { value: "mistral-large" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    const values = submit.mock.calls[0][0];
    expect(values.providerKey).toBe("mistral");
    expect(values.presetCategory).toBe("official");
    expect(JSON.parse(values.settingsConfig)).toEqual({
      defaultModel: "mistral-large",
    });
  });

  it("fills a new card from the OpenRouter preset", async () => {
    const submit = vi.fn();
    render(
      <VibeProviderForm
        appId="vibe"
        submitLabel="Save"
        onSubmit={submit}
        onCancel={() => {}}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "OpenRouter" }));

    expect(screen.getByLabelText(/opencode\.providerKey/)).toHaveValue(
      "openrouter",
    );
    expect(screen.getByLabelText(/providerForm\.apiEndpoint/)).toHaveValue(
      "https://openrouter.ai/api/v1",
    );

    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    const values = submit.mock.calls[0][0];
    expect(values.providerKey).toBe("openrouter");
    expect(values.presetCategory).toBe("aggregator");
    const saved = JSON.parse(values.settingsConfig);
    expect(saved.provider).toMatchObject({
      name: "openrouter",
      api_base: "https://openrouter.ai/api/v1",
      api_style: "openai",
      backend: "generic",
    });
    expect(saved.models).toEqual([
      {
        name: "mistralai/mistral-medium-3.5",
        alias: "openrouter-medium",
        provider: "openrouter",
      },
    ]);
    expect(saved.defaultModel).toBe("openrouter-medium");
  });
});
