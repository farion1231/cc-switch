import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { http, HttpResponse } from "msw";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { ProviderForm } from "@/components/providers/forms/ProviderForm";
import { server } from "../msw/server";
import { createTestQueryClient } from "../utils/testQueryClient";

// Only the CodeMirror editor is replaced, by a plain text box. The form, its
// fields, the hooks and the submit path are the real ones.
vi.mock("@/components/JsonEditor", () => ({
  default: ({
    value,
    onChange,
  }: {
    value: string;
    onChange: (value: string) => void;
  }) => (
    <textarea
      aria-label="config-json"
      value={value}
      onChange={(event) => onChange(event.target.value)}
    />
  ),
}));

const pastedModels = [
  { id: "model-a", name: "Model A" },
  { id: "model-b", name: "Model B" },
  { id: "model-c", name: "Model C" },
];

const apps = [
  {
    appId: "openclaw" as const,
    urlKey: "baseUrl",
    protocolKey: "api",
    protocolField: "openclaw-api",
    unlistedProtocol: "openai-codex-responses",
    saved: {
      baseUrl: "https://old.example/v1",
      apiKey: "old-key",
      api: "openai-completions",
      models: [{ id: "old-model", name: "Old model" }],
    },
    pasted: {
      baseUrl: "https://new.example/v1",
      apiKey: "new-key",
      api: "anthropic-messages",
      models: pastedModels,
    },
  },
  {
    appId: "hermes" as const,
    urlKey: "base_url",
    protocolKey: "api_mode",
    protocolField: "hermes-api-mode",
    unlistedProtocol: "codex_app_server",
    saved: {
      name: "fixture-provider",
      base_url: "https://old.example/v1",
      api_key: "old-key",
      api_mode: "chat_completions",
      models: [{ id: "old-model", name: "Old model" }],
    },
    pasted: {
      name: "fixture-provider",
      base_url: "https://new.example/v1",
      api_key: "new-key",
      api_mode: "anthropic_messages",
      models: pastedModels,
      rate_limit_delay: 0.25,
    },
  },
];

beforeEach(() => {
  server.use(
    http.post("http://tauri.local/get_hermes_live_provider_ids", () =>
      HttpResponse.json([]),
    ),
  );
});

describe.each(apps)("$appId form and Config JSON", (app) => {
  const mount = async (
    saved: Record<string, unknown> = app.saved,
    shownId = "old-model",
  ) => {
    const onSubmit = vi.fn();
    const client = createTestQueryClient();
    render(
      <QueryClientProvider client={client}>
        <ProviderForm
          appId={app.appId}
          providerId="fixture-provider"
          initialData={{ name: "Fixture", settingsConfig: saved }}
          submitLabel="save-provider"
          onSubmit={onSubmit}
          onCancel={vi.fn()}
        />
      </QueryClientProvider>,
    );
    await screen.findByDisplayValue(shownId);
    // Saving is refused until the form knows which provider keys are in use.
    await waitFor(() => expect(client.isFetching()).toBe(0));
    return onSubmit;
  };
  const editor = () =>
    screen.getByLabelText("config-json") as HTMLTextAreaElement;
  const typeJson = (value: unknown) =>
    fireEvent.change(editor(), {
      target: {
        value: typeof value === "string" ? value : JSON.stringify(value),
      },
    });
  const save = async (onSubmit: ReturnType<typeof vi.fn>) => {
    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    return JSON.parse(onSubmit.mock.calls[0][0].settingsConfig);
  };

  it("keeps every pasted model when one of them is then renamed in the form", async () => {
    const onSubmit = await mount();
    typeJson(app.pasted);
    fireEvent.change(screen.getByDisplayValue("Model B"), {
      target: { value: "Renamed" },
    });

    expect(await save(onSubmit)).toEqual({
      ...app.pasted,
      models: [
        pastedModels[0],
        { ...pastedModels[1], name: "Renamed" },
        pastedModels[2],
      ],
    });
  });

  it("shows everything that was pasted", async () => {
    await mount();
    const protocol = () =>
      document.getElementById(app.protocolField)?.textContent;
    const savedProtocol = protocol();
    typeJson(app.pasted);

    expect(protocol()).toBeTruthy();
    expect(protocol()).not.toBe(savedProtocol);
    if (app.appId === "hermes") {
      const delay = screen.getByDisplayValue("0.25");
      fireEvent.change(delay, { target: { value: "0.75" } });
      expect(JSON.parse(editor().value).rate_limit_delay).toBe(0.75);
    }
    expect(screen.getByDisplayValue("https://new.example/v1")).toBeVisible();
    expect(screen.getByDisplayValue("new-key")).toBeVisible();
    for (const { id } of pastedModels)
      expect(screen.getByDisplayValue(id)).toBeVisible();
    expect(screen.queryByDisplayValue("old-model")).toBeNull();
  });

  it("keeps a pasted protocol that the list does not offer", async () => {
    const onSubmit = await mount();
    const pasted = { ...app.pasted, [app.protocolKey]: app.unlistedProtocol };
    typeJson(pasted);

    expect(await save(onSubmit)).toEqual(pasted);
  });

  it("empties the ID and name of a row when the JSON no longer has them", async () => {
    await mount();
    typeJson({ ...app.pasted, models: [{}] });

    expect(screen.queryByDisplayValue("old-model")).toBeNull();
    expect(screen.queryByDisplayValue("Old model")).toBeNull();
  });

  it("empties the fields with the JSON box", async () => {
    await mount();
    typeJson("");

    for (const old of ["https://old.example/v1", "old-key", "old-model"])
      expect(screen.queryByDisplayValue(old)).toBeNull();
  });

  it("follows saved settings that arrive after the form opened", async () => {
    const onSubmit = vi.fn();
    const client = createTestQueryClient();
    const form = (settingsConfig: Record<string, unknown>) => (
      <QueryClientProvider client={client}>
        <ProviderForm
          appId={app.appId}
          providerId="fixture-provider"
          initialData={{ name: "Fixture", settingsConfig }}
          submitLabel="save-provider"
          onSubmit={onSubmit}
          onCancel={vi.fn()}
        />
      </QueryClientProvider>
    );
    const { rerender } = render(form(app.saved));
    await screen.findByDisplayValue("old-model");
    rerender(form(app.pasted));
    fireEvent.change(await screen.findByDisplayValue("Model B"), {
      target: { value: "Renamed" },
    });

    expect((await save(onSubmit)).models).toEqual([
      pastedModels[0],
      { ...pastedModels[1], name: "Renamed" },
      pastedModels[2],
    ]);
  });

  it("keeps the fields while the JSON is incomplete", async () => {
    await mount();
    typeJson(JSON.stringify(app.pasted).slice(0, -1));

    expect(screen.getByDisplayValue("https://old.example/v1")).toBeVisible();
    expect(screen.getByDisplayValue("old-model")).toBeVisible();
  });

  it("skips list entries that are not models", async () => {
    await mount();
    typeJson({ ...app.pasted, models: [null, "text", ...pastedModels] });

    expect(screen.getByDisplayValue("model-a")).toBeVisible();
    expect(screen.queryByDisplayValue("old-model")).toBeNull();
  });

  it("saves a numeric model ID as the text its row shows", async () => {
    const onSubmit = await mount();
    const five = { id: 5, name: "Five", context_length: 200000 };
    typeJson({ ...app.pasted, models: [null, five, ...pastedModels] });
    fireEvent.click(screen.getAllByLabelText("展开或收起模型详情")[0]);

    expect(screen.getByDisplayValue("5")).toBeVisible();
    expect(await save(onSubmit)).toEqual({
      ...app.pasted,
      models: [null, { ...five, id: "5" }, ...pastedModels],
    });
  });

  it("saves models that are not a list as pasted", async () => {
    const onSubmit = await mount();
    const pasted = { ...app.pasted, models: { "model-a": {} } };
    typeJson(pasted);

    expect(await save(onSubmit)).toEqual(pasted);
  });

  it("opens a provider that was saved with a numeric model ID", async () => {
    const five = { id: 5, name: "Five" };
    const onSubmit = await mount({ ...app.saved, models: [five] }, "5");

    expect((await save(onSubmit)).models).toEqual([{ ...five, id: "5" }]);
  });

  it("does not undo a trailing slash typed in the address field", async () => {
    await mount();
    fireEvent.change(screen.getByDisplayValue("https://old.example/v1"), {
      target: { value: "https://typed.example/" },
    });

    expect(screen.getByDisplayValue("https://typed.example/")).toBeVisible();
    expect(JSON.parse(editor().value)[app.urlKey]).toBe(
      "https://typed.example",
    );
  });
});

it("opens an OpenClaw model whose input types are not a list", async () => {
  render(
    <QueryClientProvider client={createTestQueryClient()}>
      <ProviderForm
        appId="openclaw"
        providerId="fixture-provider"
        initialData={{ name: "Fixture", settingsConfig: apps[0].saved }}
        submitLabel="save-provider"
        onSubmit={vi.fn()}
        onCancel={vi.fn()}
      />
    </QueryClientProvider>,
  );
  await screen.findByDisplayValue("old-model");
  fireEvent.change(screen.getByLabelText("config-json"), {
    target: {
      value: JSON.stringify({
        ...apps[0].pasted,
        models: [{ id: "model-a", name: "Model A", input: {} }],
      }),
    },
  });
  fireEvent.click(screen.getByLabelText("展开或收起模型详情"));

  expect(screen.getByLabelText("openclaw.inputTypeText")).toBeChecked();
});
