import {
  act,
  fireEvent,
  renderHook,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { EditorView } from "codemirror";
import {
  afterAll,
  beforeAll,
  beforeEach,
  describe,
  expect,
  it,
  vi,
} from "vitest";
import { http, HttpResponse } from "msw";
import { ProviderForm } from "@/components/providers/forms/ProviderForm";
import { useOmoDraftState } from "@/components/providers/forms/hooks/useOmoDraftState";
import { renderWithQueryClient } from "../utils/testQueryClient";
import { server } from "../msw/server";

const toastError = vi.hoisted(() => vi.fn());
vi.mock("sonner", () => ({ toast: { error: toastError, success: vi.fn() } }));

function renderProfile(
  category: "omo" | "omo-slim",
  settingsConfig: Record<string, unknown>,
) {
  const onSubmit = vi.fn();
  const { container, unmount } = renderWithQueryClient(
    <ProviderForm
      appId="opencode"
      providerId="fixture"
      initialData={{ name: "Fixture", category, settingsConfig }}
      onSubmit={onSubmit}
      onCancel={vi.fn()}
      submitLabel="Save profile"
    />,
  );
  const editor = EditorView.findFromDOM(
    container.querySelector(".cm-editor")!,
  )!;
  const replaceJson = (text: string) =>
    act(() =>
      editor.dispatch({
        changes: { from: 0, to: editor.state.doc.length, insert: text },
      }),
    );
  const save = () =>
    fireEvent.click(screen.getByRole("button", { name: "Save profile" }));
  return { editor, replaceJson, onSubmit, save, unmount };
}

describe("editing the complete OMO profile JSON", () => {
  beforeAll(() => {
    // CodeMirror measures the caret through Range, which has no layout in jsdom.
    const createRange = document.createRange.bind(document);
    vi.spyOn(document, "createRange").mockImplementation(() => {
      const range = createRange();
      range.getClientRects = () => document.body.getClientRects();
      range.getBoundingClientRect = () => document.body.getBoundingClientRect();
      return range;
    });
  });
  afterAll(() => vi.mocked(document.createRange).mockRestore());
  beforeEach(() => {
    server.use(
      http.post("http://tauri.local/get_opencode_models", () =>
        HttpResponse.json([]),
      ),
    );
  });
  it.each(["omo", "omo-slim"] as const)(
    "saves and reopens edits to a %s profile",
    async (category) => {
      const form = renderProfile(category, {
        agents: { oracle: { model: "fixture/original" } },
        otherFields: { removeMe: true },
      });
      const agents = { oracle: { model: "fixture/edited", temperature: 0.2 } };
      const categories = { quick: { model: "fixture/quick" } };
      const fallback = { models: ["fixture/fallback"] };
      const profile = { agents, categories, fallback };
      form.replaceJson(JSON.stringify(profile));
      form.save();
      await waitFor(() => expect(form.onSubmit).toHaveBeenCalledTimes(1));
      const saved = JSON.parse(form.onSubmit.mock.calls[0][0].settingsConfig);
      expect(saved).toEqual(
        category === "omo"
          ? { agents, categories, otherFields: { fallback } }
          : { agents, otherFields: { categories, fallback } },
      );
      form.unmount();
      const reopened = renderProfile(category, saved);
      expect(JSON.parse(reopened.editor.state.doc.toString())).toEqual(profile);
    },
  );

  it("keeps an open advanced field in sync when alternating between the two editors", async () => {
    const form = renderProfile("omo", {
      agents: { oracle: { model: "fixture/initial", temperature: 0.1 } },
    });
    const row = within(
      screen.getByText("Oracle").closest<HTMLElement>(".border-b")!,
    );
    fireEvent.click(row.getByRole("button", { name: "Advanced" }));
    const advanced = row.getByRole("textbox");
    form.replaceJson(
      '{"agents":{"oracle":{"model":"fixture/new","temperature":0.5}},"extra":true}',
    );
    expect(JSON.parse((advanced as HTMLTextAreaElement).value)).toEqual({
      temperature: 0.5,
    });
    fireEvent.change(advanced, { target: { value: '{"temperature":0.7}' } });
    fireEvent.blur(advanced);
    const agents = { oracle: { model: "fixture/new", temperature: 0.7 } };
    expect(JSON.parse(form.editor.state.doc.toString())).toEqual({
      agents,
      extra: true,
    });
    form.save();
    await waitFor(() => expect(form.onSubmit).toHaveBeenCalledTimes(1));
    expect(JSON.parse(form.onSubmit.mock.calls[0][0].settingsConfig)).toEqual({
      agents,
      otherFields: { extra: true },
    });
  });

  it("keeps an incomplete draft and blocks saving until it is corrected", async () => {
    const form = renderProfile("omo", {});
    for (const raw of ['{"agents":', "[]", '{"agents":[]}']) {
      toastError.mockClear();
      form.replaceJson(raw);
      form.save();
      await waitFor(() => expect(toastError).toHaveBeenCalled());
      expect(form.onSubmit).not.toHaveBeenCalled();
      expect(form.editor.state.doc.toString()).toBe(raw);
    }
    form.replaceJson("{}");
    form.save();
    await waitFor(() => expect(form.onSubmit).toHaveBeenCalledTimes(1));
    expect(JSON.parse(form.onSubmit.mock.calls[0][0].settingsConfig)).toEqual(
      {},
    );
  });

  it.each([
    ["omo", '{"fallback":{"enabled":true},}'],
    ["omo-slim", "[]"],
  ] as const)(
    "protects incomplete Other Fields in a %s profile",
    async (category, invalid) => {
      const otherFields = {
        fallback: { enabled: true },
        disabled_agents: ["oracle"],
      };
      const form = renderProfile(category, { otherFields });
      fireEvent.click(
        screen.getByRole("button", { name: /Other Fields \(JSON\)/ }),
      );
      const input = screen.getByPlaceholderText('{ "custom_key": "value" }');
      fireEvent.change(input, { target: { value: invalid } });
      expect(screen.getByLabelText("provider.configJson")).toHaveAttribute(
        "contenteditable",
        "false",
      );
      expect(
        screen.queryByRole("button", { name: "格式化" }),
      ).not.toBeInTheDocument();
      expect(screen.getByRole("alert")).toHaveTextContent(
        category === "omo" ? "omo.invalidJson" : "omo.jsonMustBeObject",
      );
      expect(input).toBeEnabled();
      form.save();
      await waitFor(() => expect(toastError).toHaveBeenCalled());
      expect(form.onSubmit).not.toHaveBeenCalled();
      expect(input).toHaveValue(invalid);

      fireEvent.change(input, {
        target: { value: JSON.stringify(otherFields) },
      });
      expect(screen.getByLabelText("provider.configJson")).toHaveAttribute(
        "contenteditable",
        "true",
      );
      fireEvent.click(screen.getByRole("button", { name: "格式化" }));
      form.save();
      await waitFor(() => expect(form.onSubmit).toHaveBeenCalledTimes(1));
      expect(JSON.parse(form.onSubmit.mock.calls[0][0].settingsConfig)).toEqual(
        { otherFields },
      );
    },
  );

  it("ignores a full JSON callback queued while Other Fields becomes invalid", () => {
    const { result } = renderHook(() =>
      useOmoDraftState({
        initialOmoSettings: {
          otherFields: {
            fallback: { enabled: true },
            disabled_agents: ["oracle"],
          },
        },
        category: "omo",
      }),
    );
    const invalid =
      '{"fallback":{"enabled":true},"disabled_agents":["oracle"],}';
    act(() => {
      result.current.setOmoOtherFieldsStr(invalid);
      result.current.changeJson("{}");
    });
    expect(result.current.omoOtherFieldsStr).toBe(invalid);
  });
});
