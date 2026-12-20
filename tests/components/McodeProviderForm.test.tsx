import type { ReactElement } from "react";
import { QueryClientProvider } from "@tanstack/react-query";
import {
  fireEvent,
  render as rtlRender,
  screen,
  waitFor,
} from "@testing-library/react";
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
    const input = screen.getByLabelText("dsh.catalog.models");
    const save = screen.getByRole("button", { name: "Save" });
    fireEvent.change(input, { target: { value: "old\nold" } });
    await expectSaveBlocked(
      save,
      submit,
      "dsh-models",
      "dsh.catalog.duplicate",
    );
    fireEvent.change(input, { target: { value: "old\nnew" } });
    fireEvent.click(save);
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    expect(JSON.parse(submit.mock.calls[0][0].settingsConfig).profile).toEqual({
      ...profile,
      models: [...profile.models, { id: "new" }],
    });
    fireEvent.change(input, { target: { value: "" } });
    fireEvent.click(save);
    await waitFor(() => expect(submit).toHaveBeenCalledTimes(2));
    expect(JSON.parse(submit.mock.calls[1][0].settingsConfig).profile).toEqual({
      apiKeyEnv: "MY_GO",
      futureSetting: true,
    });
  });
});
