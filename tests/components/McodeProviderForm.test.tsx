import { dshCatalogDefaults } from "@/config/dshProviderPresets";
import { fetchModelsForConfig } from "@/lib/api/model-fetch";
vi.mock("@/lib/api/model-fetch", async (original) => ({
  ...(await original<typeof import("@/lib/api/model-fetch")>()),
  fetchModelsForConfig: vi.fn(),
}));
import type { ReactElement } from "react";
import { QueryClientProvider } from "@tanstack/react-query";
import {
  fireEvent,
  render as rtlRender,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { McodeProviderForm } from "@/components/providers/forms/McodeProviderForm";
import { mcodeProviderPresets } from "@/config/mcodeProviderPresets";
import { piProviderPresets } from "@/config/piProviderPresets";
import { parse as parseYaml, stringify as stringifyYaml } from "yaml";
import { setProviders } from "../msw/state";
import { createTestQueryClient } from "../utils/testQueryClient";
import { expectSaveBlocked } from "../utils/saveBlocked";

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

const original = {
  kind: "custom",
  api: "anthropic-messages",
  enabled: true,
  options: {
    baseURL: "https://api.example.com/anthropic",
    apiKey: "local-test-key",
    headers: { "X-Test": "keep" },
  },
  models: {
    model: {
      name: "Model",
      limit: { context: 200000 },
      thinking: { effort: "high" },
    },
  },
  futureSetting: { keep: true },
};

describe("McodeProviderForm", () => {
  it.each([true, false])(
    "edits native fields while preserving model options and unknown settings (explicit API: %s)",
    async (explicitApi) => {
      const submit = vi.fn();
      const settings: Record<string, unknown> = { ...original };
      if (!explicitApi) delete settings.api;
      render(
        <McodeProviderForm
          appId="mcode"
          providerId="existing"
          initialData={{ name: "Existing", settingsConfig: settings }}
          submitLabel="Save"
          onSubmit={submit}
          onCancel={() => {}}
        />,
      );
      fireEvent.change(screen.getByLabelText("provider.name"), {
        target: { value: "Renamed" },
      });
      fireEvent.click(screen.getByRole("button", { name: "Save" }));
      await waitFor(() => expect(submit).toHaveBeenCalledOnce());
      const saved = JSON.parse(submit.mock.calls[0][0].settingsConfig);
      expect(saved).toEqual({ ...settings, name: "Renamed" });
      expect(submit.mock.calls[0][0].providerKey).toBe("existing");
      expect(screen.getByLabelText("API Key")).toHaveAttribute(
        "type",
        "password",
      );
    },
  );

  it("saves the provider proxy into meta without touching settings", async () => {
    const submit = vi.fn();
    render(
      <McodeProviderForm
        appId="mcode"
        providerId="existing"
        initialData={{
          name: "Existing",
          settingsConfig: original,
          meta: { isPartner: true },
        }}
        submitLabel="Save"
        onSubmit={submit}
        onCancel={() => {}}
      />,
    );
    const proxyInput = await screen.findByPlaceholderText(
      "http://127.0.0.1:7890 / socks5://127.0.0.1:1080",
    );
    await waitFor(() => expect(proxyInput).toBeEnabled());
    fireEvent.change(proxyInput, {
      target: { value: "socks5://127.0.0.1:1080" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    expect(submit.mock.calls[0][0].meta).toEqual({
      isPartner: true,
      proxyUrl: "socks5://127.0.0.1:1080",
    });
    expect(JSON.parse(submit.mock.calls[0][0].settingsConfig)).toEqual({
      ...original,
      name: "Existing",
    });
  });

  it("keeps untouched extra option values verbatim when another option is edited", async () => {
    const submit = vi.fn();
    render(
      <McodeProviderForm
        appId="mcode"
        providerId="existing"
        initialData={{
          name: "Existing",
          settingsConfig: {
            kind: "custom",
            api: "anthropic-messages",
            enabled: true,
            options: {
              baseURL: "https://api.example.com/anthropic",
              apiKey: "local-test-key",
              name: "123",
              timeout: 100,
            },
            models: { model: { name: "Model" } },
          },
        }}
        submitLabel="Save"
        onSubmit={submit}
        onCancel={() => {}}
      />,
    );
    const valueInputs = screen.getAllByPlaceholderText("600000");
    fireEvent.change(valueInputs[valueInputs.length - 1], {
      target: { value: "200" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    const saved = JSON.parse(submit.mock.calls[0][0].settingsConfig);
    expect(saved.options).toMatchObject({ name: "123", timeout: 200 });
  });

  it("keeps both rows with their types when a rename collides with an existing key", async () => {
    const submit = vi.fn();
    render(
      <McodeProviderForm
        appId="mcode"
        providerId="existing"
        initialData={{
          name: "Existing",
          settingsConfig: {
            kind: "custom",
            api: "anthropic-messages",
            enabled: true,
            options: {
              baseURL: "https://api.example.com/mcode",
              apiKey: "local-test-key",
              target: "100",
              source: 100,
            },
            models: { model: { name: "Model" } },
          },
        }}
        submitLabel="Save"
        onSubmit={submit}
        onCancel={() => {}}
      />,
    );
    const keyInputs = screen.getAllByPlaceholderText("timeout");
    fireEvent.change(keyInputs[keyInputs.length - 1], {
      target: { value: "target" },
    });
    fireEvent.blur(keyInputs[keyInputs.length - 1]);
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    const saved = JSON.parse(submit.mock.calls[0][0].settingsConfig);
    expect(saved.options).toMatchObject({ target: "100", source: 100 });
  });

  it("keeps a rejected save open and displays the failure", async () => {
    render(
      <McodeProviderForm
        appId="mcode"
        initialData={{ name: "Existing", settingsConfig: original }}
        submitLabel="Save"
        onSubmit={async () => {
          throw new Error("configuration busy");
        }}
        onCancel={() => {}}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "configuration busy",
    );
    expect(screen.getByRole("button", { name: "Save" })).toBeEnabled();
  });

  it("clears the previous proxy when switching to the MiniMax preset", async () => {
    const user = userEvent.setup();
    const submit = vi.fn();
    render(
      <McodeProviderForm
        appId="mcode"
        submitLabel="Save"
        onSubmit={submit}
        onCancel={() => {}}
      />,
    );
    const address = () =>
      screen.getByPlaceholderText(
        "http://127.0.0.1:7890 / socks5://127.0.0.1:1080",
      );
    await waitFor(() => expect(address()).toBeEnabled());
    await user.click(address());
    await user.paste("http://demo:example@127.0.0.1:7891");
    expect(screen.getByDisplayValue("example")).toHaveAttribute(
      "type",
      "password",
    );
    fireEvent.click(screen.getByRole("button", { name: "MiniMax" }));
    expect(address()).toHaveValue("");
    expect(screen.queryByDisplayValue("example")).not.toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("API Key"), {
      target: { value: "test-key" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    expect(submit.mock.calls[0][0].providerKey).toBe("mini-max");
    expect(submit.mock.calls[0][0].meta?.proxyUrl).toBeUndefined();
  });

  it("uses the shared preset and model editors and saves native API fields", async () => {
    const submit = vi.fn();
    render(
      <McodeProviderForm
        appId="mcode"
        submitLabel="Save"
        onSubmit={submit}
        onCancel={() => {}}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: "MiniMax" }));
    fireEvent.change(screen.getByLabelText("API Key"), {
      target: { value: "test-key" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    const saved = JSON.parse(submit.mock.calls[0][0].settingsConfig);
    expect(saved.api).toBe("openai-completions");
    expect(saved.options.apiKey).toBe("test-key");
    expect(saved).not.toHaveProperty("npm");
    expect(saved.models).toHaveProperty("MiniMax-M4");
    expect(saved.models).toHaveProperty("MiniMax-M3.1-Flash");
    expect(saved.models).toHaveProperty("DeepSeek-Flash");
    expect(saved.models).not.toHaveProperty("MiniMax-M3");
    expect(submit.mock.calls[0][0].providerKey).toBe("mini-max");
  });

  it("requires a well-formed, unused provider key for new providers", async () => {
    setProviders("mcode", {
      taken: { id: "taken", name: "Taken", settingsConfig: original },
    });
    const submit = vi.fn();
    render(
      <McodeProviderForm
        appId="mcode"
        submitLabel="Save"
        onSubmit={submit}
        onCancel={() => {}}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: "MiniMax" }));
    fireEvent.change(screen.getByLabelText("API Key"), {
      target: { value: "test-key" },
    });
    const key = screen.getByLabelText(/opencode\.providerKey/);
    const save = screen.getByRole("button", { name: "Save" });
    expect(key).toHaveValue("mini-max");

    fireEvent.change(key, { target: { value: "" } });
    await expectSaveBlocked(
      save,
      submit,
      "mcode-provider-key",
      "opencode.providerKeyRequired",
    );
    fireEvent.change(key, { target: { value: "-bad-" } });
    await expectSaveBlocked(
      save,
      submit,
      "mcode-provider-key",
      "opencode.providerKeyInvalid",
    );
    fireEvent.change(key, { target: { value: "taken" } });
    expect(
      await screen.findByText("opencode.providerKeyDuplicate"),
    ).toBeInTheDocument();
    await expectSaveBlocked(save, submit, "mcode-provider-key");

    fireEvent.change(key, { target: { value: "My Key!" } });
    expect(key).toHaveValue("mykey");
    fireEvent.click(save);
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    expect(submit.mock.calls[0][0].providerKey).toBe("mykey");
  });

  it("keeps provider key composition local until the IME commits", () => {
    render(
      <McodeProviderForm
        appId="mcode"
        submitLabel="Save"
        onSubmit={vi.fn()}
        onCancel={() => {}}
      />,
    );
    const key = screen.getByLabelText(/opencode\.providerKey/);

    fireEvent.compositionStart(key);
    fireEvent.change(key, { target: { value: "Te好st" } });
    // The IME still owns the marked text; normalizing it here would replace the
    // composition range and duplicate the typed letters.
    expect(key).toHaveValue("Te好st");

    fireEvent.compositionEnd(key, { data: "Te好st" });
    expect(key).toHaveValue("test");
  });

  it("locks the provider key when editing", () => {
    render(
      <McodeProviderForm
        appId="mcode"
        providerId="existing"
        initialData={{ name: "Existing", settingsConfig: original }}
        submitLabel="Save"
        onSubmit={vi.fn()}
        onCancel={() => {}}
      />,
    );
    const key = screen.getByLabelText(/opencode\.providerKey/);
    expect(key).toHaveValue("existing");
    expect(key).toBeDisabled();
    expect(
      screen.getByText("opencode.providerKeyLockedHint"),
    ).toBeInTheDocument();
  });

  it("shows the provider as its custom_provider node in config.yaml", () => {
    render(
      <McodeProviderForm
        appId="mcode"
        providerId="existing"
        initialData={{ name: "Existing", settingsConfig: original }}
        submitLabel="Save"
        onSubmit={vi.fn()}
        onCancel={() => {}}
      />,
    );
    const text = (
      screen.getByLabelText(
        "providerForm.nativeConfig.title",
      ) as HTMLTextAreaElement
    ).value;
    expect(text.startsWith("custom_provider:\n  existing:\n")).toBe(true);
    expect(parseYaml(text)).toEqual({
      custom_provider: { existing: original },
    });
  });

  it("follows the provider key typed for a new provider", () => {
    render(
      <McodeProviderForm
        appId="mcode"
        submitLabel="Save"
        onSubmit={vi.fn()}
        onCancel={() => {}}
      />,
    );
    fireEvent.change(screen.getByLabelText(/opencode\.providerKey/), {
      target: { value: "acme" },
    });
    expect(
      parseYaml(
        (
          screen.getByLabelText(
            "providerForm.nativeConfig.title",
          ) as HTMLTextAreaElement
        ).value,
      ),
    ).toHaveProperty("custom_provider.acme");
  });

  it.each([
    [
      "broken syntax",
      "custom_provider: [",
      "providerForm.nativeConfig.invalid",
    ],
    [
      "another provider's node",
      "custom_provider:\n  other:\n    kind: custom\n",
      "providerForm.nativeConfig.scope",
    ],
    [
      "a global setting",
      `defaultModel: custom_provider:existing/model\n${stringifyYaml({ custom_provider: { existing: original } })}`,
      "providerForm.nativeConfig.scope",
    ],
    [
      "a field of the wrong type",
      "custom_provider:\n  existing:\n    options:\n      baseURL: 42\n",
      "providerForm.nativeConfig.schema",
    ],
  ])(
    "keeps a YAML draft with %s from breaking the structured fields",
    async (_, value, message) => {
      const submit = vi.fn();
      render(
        <McodeProviderForm
          appId="mcode"
          providerId="existing"
          initialData={{ name: "Existing", settingsConfig: original }}
          submitLabel="Save"
          onSubmit={submit}
          onCancel={() => {}}
        />,
      );
      const editor = screen.getByLabelText("providerForm.nativeConfig.title");
      fireEvent.change(editor, { target: { value } });
      expect(screen.getByText(message)).toBeInTheDocument();
      const save = screen.getByRole("button", { name: "Save" });
      await expectSaveBlocked(save, submit, "mcode-settings-config");
      fireEvent.change(editor, {
        target: {
          value: stringifyYaml({ custom_provider: { existing: original } }),
        },
      });
      expect(screen.queryByText(message)).not.toBeInTheDocument();
      fireEvent.click(save);
      await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    },
  );

  it.each(["mcode", "dsh"] as const)(
    "marks every field %s cannot be saved without",
    async (appId) => {
      const submit = vi.fn();
      render(
        <McodeProviderForm
          appId={appId}
          providerId="existing"
          initialData={{
            name: "Existing",
            settingsConfig: { api: "openai-completions", models: {} },
          }}
          submitLabel="Save"
          onSubmit={submit}
          onCancel={() => {}}
        />,
      );
      await expectSaveBlocked(
        screen.getByRole("button", { name: "Save" }),
        submit,
        "apiKey",
        "providerForm.validation.apiKeyRequired",
      );
      expect(
        screen.getByText("providerForm.validation.urlRequired"),
      ).toBeInTheDocument();
      expect(screen.getByText("opencode.modelsRequired")).toBeInTheDocument();
    },
  );

  it("lets DeepSeek Harness keep a native credential reference instead of a key", async () => {
    const submit = vi.fn();
    render(
      <McodeProviderForm
        appId="dsh"
        providerId="existing"
        initialData={{
          name: "Existing",
          settingsConfig: {
            ...original,
            apiKeyEnv: "MY_KEY",
            options: { ...original.options, apiKey: "" },
          },
        }}
        submitLabel="Save"
        onSubmit={submit}
        onCancel={() => {}}
      />,
    );
    expect(screen.getByLabelText("API Key")).not.toHaveAttribute(
      "aria-required",
    );
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
  });

  it("keeps the JSON editor for DeepSeek Harness", () => {
    render(
      <McodeProviderForm
        appId="dsh"
        providerId="existing"
        initialData={{ name: "Existing", settingsConfig: original }}
        submitLabel="Save"
        onSubmit={vi.fn()}
        onCancel={() => {}}
      />,
    );
    expect(
      JSON.parse(
        (screen.getByLabelText("provider.configJson") as HTMLTextAreaElement)
          .value,
      ),
    ).toEqual(original);
  });

  it("borrows the MiniMax preset without changing Pi or copying Pi compatibility fields", () => {
    const pi = piProviderPresets.find((preset) => preset.name === "MiniMax")!;
    const mcode = mcodeProviderPresets.find(
      (preset) => preset.name === "MiniMax",
    )!;
    expect(mcode.settingsConfig.options.baseURL).toBe(
      pi.settingsConfig.baseUrl,
    );
    expect(Object.keys(mcode.settingsConfig.models)).toEqual([
      "MiniMax-M4",
      "MiniMax-M3.1-Flash",
      "DeepSeek-Flash",
    ]);
    expect(mcode.settingsConfig).not.toHaveProperty("compat");
    expect(pi.settingsConfig.models).toBeInstanceOf(Array);
    expect(
      mcodeProviderPresets.every((preset) =>
        [
          "anthropic-messages",
          "openai-completions",
          "openai-responses",
        ].includes(preset.settingsConfig.api),
      ),
    ).toBe(true);
  });
});

describe("DSH catalog", () => {
  it("adds Codex without translating inherited settings into API fields", async () => {
    const submit = vi.fn();
    render(
      <McodeProviderForm
        appId="dsh"
        submitLabel="Save"
        onSubmit={submit}
        onCancel={vi.fn()}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: "OpenAI Codex" }));
    expect(screen.getByDisplayValue("openai-codex")).toBeDisabled();
    expect(
      screen.getByDisplayValue("https://chatgpt.com/codex"),
    ).toBeInTheDocument();
    expect(screen.getByDisplayValue("gpt-6.2-sol")).toBeInTheDocument();
    expect(screen.queryByLabelText("API Key")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    const values = submit.mock.calls[0][0];
    expect(values.providerKey).toBe("openai-codex");
    expect(JSON.parse(values.settingsConfig)).toMatchObject({
      kind: "dsh-catalog",
      name: "OpenAI Codex",
      profile: {},
    });
  });
  it("saves only the edited IDs and preserves a custom website on an inherited route", async () => {
    const submit = vi.fn();
    render(
      <McodeProviderForm
        appId="dsh"
        providerId="openrouter"
        initialData={{
          name: "Router",
          websiteUrl: "https://example.org/custom",
          settingsConfig: { kind: "dsh-catalog", profile: {} },
        }}
        submitLabel="Save"
        onSubmit={submit}
        onCancel={vi.fn()}
      />,
    );
    const firstPage = screen.getAllByLabelText("opencode.modelId").length;
    fireEvent.click(screen.getByText(/dsh.catalog.more/));
    expect(screen.getAllByLabelText("opencode.modelId").length).toBeGreaterThan(
      firstPage,
    );
    const save = screen.getByText("Save");
    expect(screen.queryByText("dsh.catalog.defaults")).not.toBeInTheDocument();
    expect(screen.getByText("dsh.catalog.defaultHint")).toBeInTheDocument();
    fireEvent.click(screen.getByText("providerForm.modelPicker.title"));
    fireEvent.click(screen.getByText("providerForm.modelPicker.selectNone"));
    fireEvent.click(screen.getByText("providerForm.modelPicker.apply"));
    expect(screen.getByText("dsh.catalog.emptyModels")).toBeInTheDocument();
    fireEvent.click(screen.getByText("opencode.addModel"));
    fireEvent.change(screen.getByLabelText("opencode.modelId"), {
      target: { value: "my-model" },
    });
    fireEvent.click(save);
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    expect(submit.mock.calls[0][0].websiteUrl).toBe(
      "https://example.org/custom",
    );
    expect(JSON.parse(submit.mock.calls[0][0].settingsConfig).profile).toEqual({
      models: [{ id: "my-model" }],
    });
    expect(
      screen.queryByText("dsh.catalog.emptyModels"),
    ).not.toBeInTheDocument();
    fireEvent.click(screen.getByLabelText("common.delete my-model"));
    expect(screen.getByText("dsh.catalog.emptyModels")).toBeInTheDocument();
    fireEvent.click(save);
    await waitFor(() => expect(submit).toHaveBeenCalledTimes(2));
    expect(JSON.parse(submit.mock.calls[1][0].settingsConfig).profile).toEqual(
      {},
    );
  });
  it("keeps OpenCode Go credentials and model metadata, rejects duplicates and restores defaults", async () => {
    const submit = vi.fn();
    const profile = {
      apiKeyEnv: "MY_GO",
      models: [{ id: "old", maxTokens: 4096 }],
      futureSetting: true,
    };
    render(
      <McodeProviderForm
        appId="dsh"
        providerId="opencode-go"
        initialData={{
          name: "Go",
          settingsConfig: { kind: "dsh-catalog", profile },
        }}
        submitLabel="Save"
        onSubmit={submit}
        onCancel={vi.fn()}
      />,
    );
    fireEvent.click(screen.getByText("opencode.addModel"));
    const input = screen.getAllByLabelText("opencode.modelId")[0];
    const save = screen.getByRole("button", { name: "Save" });
    fireEvent.change(input, { target: { value: "old" } });
    await expectSaveBlocked(
      save,
      submit,
      "dsh-model-1",
      "dsh.catalog.duplicate",
    );
    fireEvent.change(input, { target: { value: "new" } });
    fireEvent.click(save);
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    expect(JSON.parse(submit.mock.calls[0][0].settingsConfig).profile).toEqual({
      ...profile,
      models: [{ id: "new" }, ...profile.models],
    });
    fireEvent.click(screen.getByLabelText("common.delete new"));
    fireEvent.click(screen.getByLabelText("common.delete old"));
    fireEvent.click(save);
    await waitFor(() => expect(submit).toHaveBeenCalledTimes(2));
    expect(JSON.parse(submit.mock.calls[1][0].settingsConfig).profile).toEqual({
      apiKeyEnv: "MY_GO",
      futureSetting: true,
    });
  });
  it("keeps the native OpenAI off value when editing another tier", async () => {
    const submit = vi.fn();
    render(
      <McodeProviderForm
        appId="dsh"
        providerId="openai"
        initialData={{
          name: "OpenAI",
          settingsConfig: {
            kind: "dsh-catalog",
            profile: {},
          },
        }}
        submitLabel="Save"
        onSubmit={submit}
        onCancel={vi.fn()}
      />,
    );
    const click = (key: string) => fireEvent.click(screen.getByText(key));
    fireEvent.click(
      screen.getByLabelText("opencode.toggleModelDetails gpt-5.4"),
    );
    click("pi.form.thinkingLevelsLabel");
    fireEvent.change(screen.getByDisplayValue("xhigh"), {
      target: { value: "custom" },
    });
    click("Save");
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    expect(
      JSON.parse(submit.mock.calls[0][0].settingsConfig).profile.models.find(
        (model: { id: string }) => model.id === "gpt-5.4",
      ).reasoningEfforts,
    ).toEqual({
      off: "none",
      low: "low",
      medium: "medium",
      high: "high",
      xhigh: "custom",
    });
    submit.mockClear();
    fireEvent.change(screen.getByDisplayValue("custom"), {
      target: { value: "xhigh" },
    });
    click("pi.form.thinkingLevels.off");
    click("pi.form.thinkingLevels.off");
    click("Save");
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    expect(JSON.parse(submit.mock.calls[0][0].settingsConfig).profile).toEqual(
      {},
    );
  });
  it("filters local DSH models, cancels or applies selection, and saves typed model settings", async () => {
    const submit = vi.fn();
    render(
      <McodeProviderForm
        appId="dsh"
        providerId="anthropic"
        initialData={{
          name: "Anthropic",
          settingsConfig: {
            kind: "dsh-catalog",
            profile: {
              models: [
                { id: "custom", future: true },
                { id: "claude-fable-5" },
              ],
            },
          },
        }}
        submitLabel="Save"
        onSubmit={submit}
        onCancel={vi.fn()}
      />,
    );
    const click = (key: string) => fireEvent.click(screen.getByText(key));
    click("providerForm.modelPicker.title");
    click("providerForm.modelPicker.selectNone");
    fireEvent.click(
      within(screen.getByRole("dialog")).getByText("common.cancel"),
    );
    expect(screen.getByDisplayValue("custom")).toBeInTheDocument();
    click("providerForm.modelPicker.title");
    fireEvent.change(screen.getByLabelText("dsh.catalog.searchAvailable"), {
      target: { value: "haiku" },
    });
    expect(screen.getByText(/dsh.catalog.matches/)).toBeInTheDocument();
    click("dsh.catalog.selectMatches");
    click("providerForm.modelPicker.apply");
    expect(screen.getAllByLabelText("opencode.modelId").length).toBeGreaterThan(
      2,
    );
    expect(screen.getByPlaceholderText("Claude Fable 5")).toBeInTheDocument();
    fireEvent.click(
      screen.getByLabelText("opencode.toggleModelDetails claude-fable-5"),
    );
    fireEvent.change(screen.getByPlaceholderText("Claude Fable 5"), {
      target: { value: "Local Test" },
    });
    fireEvent.change(
      screen.getByLabelText("providerForm.tokenLimits.contextWindow"),
      { target: { value: "64K" } },
    );
    fireEvent.change(
      screen.getByLabelText("providerForm.tokenLimits.maxOutputTokens"),
      { target: { value: "8192" } },
    );
    fireEvent.click(screen.getByLabelText("pi.form.imageInput"));
    click("pi.form.thinkingLevelsLabel");
    fireEvent.change(screen.getByDisplayValue("low"), {
      target: { value: "small" },
    });
    fireEvent.click(screen.getByLabelText("pi.form.reasoning"));
    click("Save");
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    expect(
      JSON.parse(submit.mock.calls[0][0].settingsConfig).profile.models[1]
        .reasoningEfforts,
    ).toBe(false);
    submit.mockClear();
    fireEvent.click(screen.getByLabelText("pi.form.reasoning"));
    click("Save");
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    const [first, second] = JSON.parse(submit.mock.calls[0][0].settingsConfig)
      .profile.models;
    expect(first).toEqual({ id: "custom", future: true });
    expect(second).toMatchObject({
      id: "claude-fable-5",
      name: "Local Test",
      contextWindow: 64000,
      maxTokens: 8192,
      input: ["text"],
      reasoningEfforts: { low: "small" },
    });
  });
  it("validates, replaces and clears the catalog URL without pinning models or changing credentials", async () => {
    const submit = vi.fn();
    const profile = {
      baseURL: "https://old.example/v1",
      apiKeyEnv: "DSH_TEST",
      future: true,
    };
    render(
      <McodeProviderForm
        appId="dsh"
        providerId="anthropic"
        initialData={{
          name: "Claude",
          websiteUrl: "https://site.example",
          settingsConfig: {
            kind: "dsh-catalog",
            profile,
            options: { apiKey: "test-only" },
          },
        }}
        submitLabel="Save"
        onSubmit={submit}
        onCancel={vi.fn()}
      />,
    );
    const field = screen.getByDisplayValue(profile.baseURL);
    const save = screen.getByText("Save");
    fireEvent.change(field, {
      target: { value: "https://secret@bad.example" },
    });
    await expectSaveBlocked(
      save,
      submit,
      "dsh-base-url",
      "providerForm.validation.urlInvalid",
    );
    fireEvent.change(field, {
      target: { value: " https://proxy.example/v1 " },
    });
    fireEvent.click(screen.getByText("providerForm.modelPicker.title"));
    expect(screen.queryByText("dsh.catalog.api")).toBeNull();
    fireEvent.click(
      within(screen.getByRole("dialog")).getByText("common.cancel"),
    );
    fireEvent.click(save);
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    expect(submit.mock.calls[0][0].websiteUrl).toBe("https://site.example");
    expect(JSON.parse(submit.mock.calls[0][0].settingsConfig).profile).toEqual({
      ...profile,
      baseURL: "https://proxy.example/v1",
    });
    fireEvent.change(field, { target: { value: "" } });
    fireEvent.click(save);
    await waitFor(() => expect(submit).toHaveBeenCalledTimes(2));
    expect(JSON.parse(submit.mock.calls[1][0].settingsConfig).profile).toEqual({
      apiKeyEnv: "DSH_TEST",
      future: true,
    });
  });
  it("offers filtering only above 24 models and drops the filter when deleting back to 24", () => {
    const models = Array.from({ length: 25 }, (_, i) => ({ id: "test-" + i }));
    render(
      <McodeProviderForm
        appId="dsh"
        providerId="anthropic"
        initialData={{
          name: "Claude",
          settingsConfig: { kind: "dsh-catalog", profile: { models } },
        }}
        submitLabel="Save"
        onSubmit={vi.fn()}
        onCancel={vi.fn()}
      />,
    );
    const label = "dsh.catalog.filterConfigured";
    fireEvent.click(screen.getByRole("button", { name: label }));
    fireEvent.change(screen.getByRole("textbox", { name: label }), {
      target: { value: "test-24" },
    });
    fireEvent.click(screen.getByLabelText("common.delete test-24"));
    expect(screen.queryByLabelText(label)).toBeNull();
    expect(screen.getAllByLabelText("opencode.modelId")).toHaveLength(24);
    fireEvent.click(screen.getByLabelText("common.delete test-23"));
    expect(screen.queryByLabelText(label)).toBeNull();
  });
  it("keeps a corrected off-page duplicate focused and counts only hidden models", async () => {
    const models = Array.from({ length: 25 }, (_, i) => ({
      id: "model-" + (i % 24),
    }));
    const submit = vi.fn();
    render(
      <McodeProviderForm
        appId="dsh"
        providerId="anthropic"
        initialData={{
          name: "Claude",
          settingsConfig: { kind: "dsh-catalog", profile: { models } },
        }}
        submitLabel="Save"
        onSubmit={submit}
        onCancel={vi.fn()}
      />,
    );
    await expectSaveBlocked(
      screen.getByText("Save"),
      submit,
      "dsh-model-24",
      "dsh.catalog.duplicate",
    );
    const last = screen.getAllByLabelText("opencode.modelId")[24];
    expect.soft(screen.queryByText(/dsh.catalog.more/)).toBeNull();
    fireEvent.change(last, { target: { value: "model-24" } });
    expect(last).toHaveFocus();
    expect(screen.getAllByLabelText("opencode.modelId")).toHaveLength(25);
  });
  it("searches beyond the first page and inherits again when a display name is restored", async () => {
    const submit = vi.fn();
    render(
      <McodeProviderForm
        appId="dsh"
        providerId="openrouter"
        initialData={{
          name: "Router",
          settingsConfig: { kind: "dsh-catalog", profile: {} },
        }}
        submitLabel="Save"
        onSubmit={submit}
        onCancel={vi.fn()}
      />,
    );
    const label = "dsh.catalog.filterConfigured";
    const button = screen.getByRole("button", { name: label });
    expect(screen.queryByRole("textbox", { name: label })).toBeNull();
    fireEvent.click(button);
    const search = screen.getByRole("textbox", { name: label });
    expect(search).toHaveFocus();
    const [id, name] = dshCatalogDefaults("openrouter")!.models.at(-1)!;
    expect(screen.queryByDisplayValue(id)).toBeNull();
    fireEvent.change(search, { target: { value: name } });
    expect(screen.getByDisplayValue(id)).toBeInTheDocument();
    fireEvent.change(search, { target: { value: id } });
    const input = screen.getAllByLabelText("opencode.modelName").at(-1)!;
    fireEvent.change(input, { target: { value: "My model" } });
    expect(screen.getByText("presetSelector.custom")).toBeInTheDocument();
    fireEvent.change(input, { target: { value: "" } });
    fireEvent.keyDown(search, { key: "Escape" });
    expect(button).toHaveFocus();
    expect(button).toHaveAttribute("aria-expanded", "false");
    expect(search).not.toBeInTheDocument();
    fireEvent.click(button);
    expect(screen.getByRole("textbox", { name: label })).toHaveValue("");
    fireEvent.click(screen.getByText("Save"));
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    expect(JSON.parse(submit.mock.calls[0][0].settingsConfig).profile).toEqual(
      {},
    );
  });
  it("restores inheritance when a reasoning value is changed and undone", async () => {
    const submit = vi.fn();
    render(
      <McodeProviderForm
        appId="dsh"
        providerId="anthropic"
        initialData={{
          name: "Claude",
          settingsConfig: { kind: "dsh-catalog", profile: {} },
        }}
        submitLabel="Save"
        onSubmit={submit}
        onCancel={vi.fn()}
      />,
    );
    fireEvent.click(
      screen.getByLabelText("opencode.toggleModelDetails claude-fable-5"),
    );
    fireEvent.click(screen.getByText("pi.form.thinkingLevelsLabel"));
    fireEvent.change(screen.getByDisplayValue("low"), {
      target: { value: "small" },
    });
    fireEvent.change(screen.getByDisplayValue("small"), {
      target: { value: "low" },
    });
    fireEvent.click(screen.getByText("Save"));
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    expect(JSON.parse(submit.mock.calls[0][0].settingsConfig).profile).toEqual(
      {},
    );
  });
  it("inherits again after reselecting an earlier catalog model", async () => {
    const submit = vi.fn();
    render(
      <McodeProviderForm
        appId="dsh"
        providerId="anthropic"
        initialData={{
          name: "Claude",
          settingsConfig: { kind: "dsh-catalog", profile: {} },
        }}
        submitLabel="Save"
        onSubmit={submit}
        onCancel={vi.fn()}
      />,
    );
    for (let i = 0; i < 2; i++) {
      fireEvent.click(screen.getByText("providerForm.modelPicker.title"));
      fireEvent.click(screen.getByLabelText("claude-fable-5"));
      fireEvent.click(screen.getByText("providerForm.modelPicker.apply"));
    }
    fireEvent.click(screen.getByText("Save"));
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    expect(JSON.parse(submit.mock.calls[0][0].settingsConfig).profile).toEqual(
      {},
    );
  });
  it.each([
    { false: null, low: "low" },
    { false: "alias", off: null, low: "low" },
  ])(
    "preserves YAML off when toggling another level in %j",
    async (reasoningEfforts) => {
      const submit = vi.fn();
      const models = [{ id: "custom", reasoningEfforts }];
      render(
        <McodeProviderForm
          appId="dsh"
          providerId="anthropic"
          initialData={{
            name: "Claude",
            settingsConfig: { kind: "dsh-catalog", profile: { models } },
          }}
          submitLabel="Save"
          onSubmit={submit}
          onCancel={vi.fn()}
        />,
      );
      fireEvent.click(
        screen.getByLabelText("opencode.toggleModelDetails custom"),
      );
      fireEvent.click(screen.getByText("pi.form.thinkingLevelsLabel"));
      fireEvent.click(screen.getByText("pi.form.thinkingLevels.high"));
      fireEvent.click(screen.getByText("Save"));
      await waitFor(() => expect(submit).toHaveBeenCalledOnce());
      expect(
        JSON.parse(submit.mock.calls[0][0].settingsConfig).profile.models[0]
          .reasoningEfforts,
      ).toEqual({ off: null, low: "low", high: "high" });
    },
  );
  it("keeps an explicit list equal to the catalog after editing and undoing", async () => {
    const submit = vi.fn();
    const models = dshCatalogDefaults("anthropic")!.models.map(([id]) => ({
      id,
    }));
    render(
      <McodeProviderForm
        appId="dsh"
        providerId="anthropic"
        initialData={{
          name: "Claude",
          settingsConfig: { kind: "dsh-catalog", profile: { models } },
        }}
        submitLabel="Save"
        onSubmit={submit}
        onCancel={vi.fn()}
      />,
    );
    const input = screen.getAllByLabelText("opencode.modelName")[0];
    fireEvent.change(input, { target: { value: "Alias" } });
    fireEvent.change(input, { target: { value: "" } });
    fireEvent.click(screen.getByText("Save"));
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    expect(
      JSON.parse(submit.mock.calls[0][0].settingsConfig).profile.models,
    ).toEqual(models);
  });
  it("fetches only on request from the API rather than the editable website", async () => {
    vi.mocked(fetchModelsForConfig)
      .mockRejectedValueOnce(new Error("offline"))
      .mockResolvedValueOnce([{ id: "remote-only", ownedBy: null }]);
    render(
      <McodeProviderForm
        appId="dsh"
        providerId="openai"
        initialData={{
          name: "OpenAI",
          meta: { proxyUrl: "socks5://127.0.0.1:1080" },
          websiteUrl: "https://example.org",
          settingsConfig: {
            kind: "dsh-catalog",
            profile: {},
            options: { apiKey: "test-only" },
          },
        }}
        submitLabel="Save"
        onSubmit={vi.fn()}
        onCancel={vi.fn()}
      />,
    );
    expect(fetchModelsForConfig).not.toHaveBeenCalled();
    fireEvent.click(screen.getByText("providerForm.modelPicker.title"));
    expect(fetchModelsForConfig).not.toHaveBeenCalled();
    const firstId = dshCatalogDefaults("openai")!.models[0][0];
    fireEvent.click(screen.getByLabelText(firstId));
    fireEvent.click(screen.getByText("dsh.catalog.api"));
    expect(
      screen.getByText("providerForm.modelPicker.selectAll"),
    ).toBeDisabled();
    expect(
      screen.getByText("providerForm.modelPicker.selectNone"),
    ).toBeDisabled();
    expect(await screen.findByLabelText(firstId)).not.toBeChecked();
    fireEvent.click(screen.getByText("dsh.catalog.api"));
    fireEvent.click(await screen.findByLabelText("remote-only"));
    fireEvent.click(screen.getByText("dsh.catalog.directory"));
    expect(screen.getByLabelText("remote-only")).toBeChecked();
    fireEvent.click(screen.getByText("providerForm.modelPicker.apply"));
    fireEvent.click(screen.getByText(/dsh.catalog.more/));
    expect(screen.getByDisplayValue("remote-only")).toBeInTheDocument();
    expect(vi.mocked(fetchModelsForConfig).mock.calls[0][5]?.proxyUrl).toBe(
      "socks5://127.0.0.1:1080",
    );
    expect(vi.mocked(fetchModelsForConfig).mock.calls[0].slice(0, 2)).toEqual([
      "https://api.openai.com/v1",
      "test-only",
    ]);
  });
});
