import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { http, HttpResponse } from "msw";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  ProviderForm,
  type ProviderFormProps,
} from "@/components/providers/forms/ProviderForm";
import { server } from "../msw/server";
import { expectSaveBlocked } from "../utils/saveBlocked";
import { createTestQueryClient } from "../utils/testQueryClient";

const toastError = vi.hoisted(() => vi.fn());
vi.mock("sonner", () => ({ toast: { error: toastError, success: vi.fn() } }));

vi.mock("@/components/JsonEditor", () => ({
  default: ({
    id,
    value,
    onChange,
  }: {
    id?: string;
    value: string;
    onChange?: (value: string) => void;
  }) => (
    <textarea
      id={id}
      value={value}
      onChange={(event) => onChange?.(event.target.value)}
    />
  ),
}));

const setLiveProviderIds = (appId: string, ids: string[]) =>
  server.use(
    http.post(`http://tauri.local/get_${appId}_live_provider_ids`, () =>
      HttpResponse.json(ids),
    ),
  );

const SAVE_ANYWAY = "providerForm.softValidation.saveAnyway";

async function mount(
  appId: ProviderFormProps["appId"],
  initialData?: ProviderFormProps["initialData"],
  providerId = "relay",
) {
  const submit = vi.fn();
  const client = createTestQueryClient();
  render(
    <QueryClientProvider client={client}>
      <ProviderForm
        appId={appId}
        providerId={initialData ? providerId : undefined}
        initialData={initialData}
        submitLabel="save-provider"
        onSubmit={submit}
        onCancel={vi.fn()}
      />
    </QueryClientProvider>,
  );
  await waitFor(() => expect(client.isFetching()).toBe(0));
  return {
    submit,
    save: screen.getByRole("button", { name: "save-provider" }),
  };
}

const type = (id: string, value: string) =>
  fireEvent.change(document.getElementById(id)!, { target: { value } });
const errorOf = (field: string) =>
  document.getElementById(`${field}-error`)?.textContent;

const claudeCard = (meta = {}, name = "Relay") => ({
  name,
  settingsConfig: {
    env: {
      ANTHROPIC_AUTH_TOKEN: "test",
      ANTHROPIC_BASE_URL: "https://example.com",
    },
  },
  meta,
});

describe("shared provider form validation", () => {
  beforeEach(() => {
    toastError.mockClear();
    setLiveProviderIds("hermes", []);
    setLiveProviderIds("zcode", []);
  });

  it.each(["claude", "codex", "gemini", "agy"] as const)(
    "requires a name for %s before asking about soft issues",
    async (appId) => {
      const { submit, save } = await mount(appId);
      expect(errorOf("name")).toBeUndefined();
      await expectSaveBlocked(
        save,
        submit,
        "name",
        "providerForm.fillSupplierName",
      );
      expect(screen.queryByText(SAVE_ANYWAY)).not.toBeInTheDocument();
      expect(toastError).not.toHaveBeenCalled();

      fireEvent.change(document.querySelector('[name="name"]')!, {
        target: { value: "Relay" },
      });
      await waitFor(() => expect(errorOf("name")).toBeUndefined());
    },
  );

  it("lists every missing field at once for additive apps", async () => {
    const { submit, save } = await mount("opencode");
    await expectSaveBlocked(
      save,
      submit,
      "opencode-key",
      "opencode.providerKeyRequired",
    );
    expect(errorOf("name")).toBe("providerForm.fillSupplierName");
    expect(errorOf("opencode-add-model")).toBe("opencode.modelsRequired");
  });

  it.each(["opencode", "openclaw", "hermes", "zcode"] as const)(
    "shows a duplicate %s key while typing",
    async (appId) => {
      setLiveProviderIds(appId, ["taken"]);
      await mount(appId);
      type(`${appId}-key`, "taken");
      await waitFor(() =>
        expect(errorOf(`${appId}-key`)).toBe("opencode.providerKeyDuplicate"),
      );
    },
  );

  it.each([
    ["openclaw", { api: "openai-completions", models: [] }],
    ["hermes", { name: "relay", models: [] }],
  ] as const)(
    "asks before saving a %s card without an endpoint",
    async (appId, settingsConfig) => {
      const { submit, save } = await mount(appId, {
        name: "Relay",
        settingsConfig: { ...settingsConfig },
      });
      fireEvent.click(save);
      fireEvent.click(await screen.findByRole("button", { name: SAVE_ANYWAY }));
      await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    },
  );

  it.each([
    [
      "openclaw",
      { baseUrl: "https://example.com/v1", api: "openai-completions" },
    ],
    ["hermes", { name: "relay", base_url: "https://example.com/v1" }],
  ] as const)("blocks duplicate %s model ids", async (appId, settings) => {
    const { submit, save } = await mount(appId, {
      name: "Relay",
      settingsConfig: {
        ...settings,
        models: [
          { id: "same", name: "A" },
          { id: "same", name: "B" },
        ],
      },
    });
    await expectSaveBlocked(
      save,
      submit,
      `${appId}-model-1-id`,
      "providerForm.validation.modelIdDuplicate",
    );
  });

  it("blocks duplicate Antigravity IDs without dropping the edited row's options", async () => {
    const { submit, save } = await mount("agy", {
      name: "Relay",
      category: "custom",
      settingsConfig: {
        env: { GEMINI_API_KEY: "fixture" },
        gateway: {
          models: ["gemini-a", "gemini-b"],
          modelOptions: { "gemini-b": { displayName: "Second" } },
        },
      },
    });
    const second = screen.getByDisplayValue("gemini-b");
    fireEvent.change(second, { target: { value: " gemini-a " } });
    expect(second).toHaveAccessibleDescription(
      "providerForm.validation.modelIdDuplicate",
    );
    await expectSaveBlocked(
      save,
      submit,
      second.id,
      "providerForm.validation.modelIdDuplicate",
    );

    fireEvent.change(second, { target: { value: "gemini-c" } });
    expect(second).not.toHaveAttribute("aria-invalid");
    fireEvent.click(save);
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    expect(
      JSON.parse(submit.mock.calls[0][0].settingsConfig).gateway,
    ).toMatchObject({
      models: ["gemini-a", "gemini-c"],
      modelOptions: { "gemini-c": { displayName: "Second" } },
    });
  });

  describe.each([
    [
      "opencode",
      {
        npm: "@ai-sdk/openai-compatible",
        options: { baseURL: "https://example.com/v1", apiKey: "k" },
      },
    ],
    [
      "zcode",
      {
        kind: "openai-compatible",
        options: { baseURL: "https://example.com/v1", apiKey: "k" },
      },
    ],
  ] as const)("renaming a %s model", (appId, settings) => {
    const mountModels = () =>
      mount(appId, {
        name: "Relay",
        settingsConfig: {
          ...settings,
          models: { one: { name: "One" }, two: { name: "Two" } },
        },
      });
    const rename = (value: string) => {
      const input = document.getElementById(`${appId}-two-id`)!;
      fireEvent.focus(input);
      type(`${appId}-two-id`, value);
      fireEvent.blur(input);
    };
    const savedModels = async (submit: ReturnType<typeof vi.fn>) => {
      await waitFor(() => expect(submit).toHaveBeenCalledOnce());
      return Object.keys(
        JSON.parse(submit.mock.calls[0][0].settingsConfig).models,
      );
    };

    it.each([
      ["one", "providerForm.validation.modelIdDuplicate"],
      ["", "providerForm.validation.modelIdRequired"],
    ])("keeps the unusable ID %j and blocks saving", async (id, message) => {
      const { submit, save } = await mountModels();
      rename(id);
      expect(document.getElementById(`${appId}-two-id`)).toHaveValue(id);
      await expectSaveBlocked(save, submit, `${appId}-two-id`, message);
    });

    it("applies the kept ID once the model using it is removed", async () => {
      const { submit, save } = await mountModels();
      rename("one");
      const row = document
        .getElementById(`${appId}-one-id`)!
        .closest(".space-y-2")!;
      fireEvent.click([...row.querySelectorAll("button")].at(-1)!);
      fireEvent.click(save);
      expect(await savedModels(submit)).toEqual(["one"]);
    });

    it("commits on Enter instead of submitting the old ID", async () => {
      const { submit, save } = await mountModels();
      const input = document.getElementById(`${appId}-two-id`)!;
      act(() => input.focus());
      type(`${appId}-two-id`, "three");
      expect(fireEvent.keyDown(input, { key: "Enter" })).toBe(false);
      fireEvent.click(save);
      expect(await savedModels(submit)).toEqual(["one", "three"]);
    });
  });

  it("opens the advanced section on a broken request override", async () => {
    const { submit, save } = await mount(
      "claude",
      claudeCard({ billingMultiplier: "bad" }),
    );
    await expectSaveBlocked(save, submit, "claude-billing-multiplier");
    expect(toastError).not.toHaveBeenCalled();
  });

  it("blocks broken Codex auth JSON instead of dropping the edit", async () => {
    const { submit, save } = await mount("codex", {
      name: "Relay",
      settingsConfig: { auth: { OPENAI_API_KEY: "test" }, config: "" },
    });
    type("codexAuth", "{broken");
    await expectSaveBlocked(save, submit, "codexAuth");
  });

  it("blocks broken settings JSON together with the missing name", async () => {
    const { submit, save } = await mount("claude", claudeCard({}, ""));
    type("settingsConfig", "{broken");
    await expectSaveBlocked(
      save,
      submit,
      "name",
      "providerForm.fillSupplierName",
    );
  });
});
