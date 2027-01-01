import { QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { http, HttpResponse } from "msw";
import { afterAll, beforeAll, expect, it, vi } from "vitest";
import { ProviderForm } from "@/components/providers/forms/ProviderForm";
import { server } from "../msw/server";
import { setSettings } from "../msw/state";
import { createTestQueryClient } from "../utils/testQueryClient";

vi.mock("@/components/JsonEditor", () => ({ default: () => null }));
vi.mock("@/components/providers/forms/hooks/useOmoModelSource", () => ({
  useOmoModelSource: () => ({
    omoModelOptions: [
      "first",
      "second",
      "edited",
      "pinned",
      "custom-model",
    ].map((value) => ({ value, label: value })),
    omoModelVariantsMap: { first: ["low", "medium"] },
  }),
}));

const originalScroll = Element.prototype.scrollIntoView;
beforeAll(() => {
  Element.prototype.scrollIntoView = vi.fn();
});
afterAll(() => {
  Element.prototype.scrollIntoView = originalScroll;
});

function renderForm(settingsConfig: Record<string, unknown>) {
  setSettings({ commonConfigConfirmed: true });
  const client = createTestQueryClient();
  const onSubmit = vi.fn();
  render(
    <QueryClientProvider client={client}>
      <ProviderForm
        appId="opencode"
        providerId="omo-slim-test"
        initialData={{ name: "Slim", category: "omo-slim", settingsConfig }}
        submitLabel="save-provider"
        onSubmit={onSubmit}
        onCancel={vi.fn()}
      />
    </QueryClientProvider>,
  );
  return async () => {
    await waitFor(() => expect(client.isFetching()).toBe(0));
    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalled());
    return JSON.parse(onSubmit.mock.lastCall?.[0].settingsConfig);
  };
}

const otherFields = {
  preset: "openai",
  presets: {
    openai: {
      designer: { model: "first", variant: "medium" },
      agents: { model: "custom-model" },
    },
    base: { custom: { model: "custom-model" }, oracle: { model: "ignored" } },
    go: {
      extends: "base",
      marketplace: { agents: ["package"] },
      agents: {
        designer: { model: "second", future_field: 1 },
      },
    },
  },
};

it("imports, switches and edits presets without turning displayed models into overrides", async () => {
  const agents = { oracle: { model: "pinned" } };
  server.use(
    http.post("http://tauri.local/read_omo_slim_local_file", () =>
      HttpResponse.json({ filePath: "slim.json", otherFields, agents }),
    ),
  );
  const save = renderForm({});
  fireEvent.click(screen.getByRole("button", { name: "Import Local" }));
  expect(await screen.findByText("first")).toBeInTheDocument();
  // A custom agent literally named "agents" is not a wrapper.
  expect(screen.getByText("agents")).toBeInTheDocument();
  const other = document.getElementById("omo-other-fields")!;
  fireEvent.change(other, { target: { value: "{" } });
  const next = { ...otherFields, preset: "go" };
  fireEvent.change(other, { target: { value: JSON.stringify(next) } });
  expect(screen.queryByText("first")).not.toBeInTheDocument();
  expect(screen.getByText("second")).toBeInTheDocument();
  expect(screen.getByText("pinned")).toBeInTheDocument();
  expect(screen.getByText("custom-model")).toBeInTheDocument();
  expect(screen.queryByText("agents")).not.toBeInTheDocument();
  expect(screen.queryByText("marketplace")).not.toBeInTheDocument();
  const edited = structuredClone(next);
  edited.presets.go.agents.designer.model = "edited";
  fireEvent.change(other, { target: { value: JSON.stringify(edited) } });
  expect(screen.getByText("edited")).toBeInTheDocument();
  expect(await save()).toEqual({ agents, otherFields: edited });
});

it("shows inherited variants after clearing an override or changing models", async () => {
  const save = renderForm({
    otherFields,
    agents: { designer: { variant: "low" } },
  });
  for (const variant of ["low", "medium"]) {
    fireEvent.keyDown(screen.getByTitle(variant), { key: "Enter" });
    fireEvent.click(await screen.findByRole("option", { name: "(Default)" }));
    expect(await screen.findByTitle("medium")).toBeInTheDocument();
  }

  fireEvent.click(screen.getByText("first"));
  fireEvent.click(await screen.findByRole("option", { name: "second" }));
  expect(
    await screen.findByTitle("medium (current value, unavailable)"),
  ).toBeInTheDocument();
  expect(await save()).toEqual({
    otherFields,
    agents: { designer: { model: "second" } },
  });
});

it("restores the inherited model when clearing a root override", async () => {
  const save = renderForm({
    otherFields,
    agents: { designer: { model: "second", temperature: 0.2 } },
  });
  fireEvent.click(
    screen.getByText("second").parentElement!.querySelector(".lucide-x")!,
  );
  expect(screen.getByText("first")).toBeInTheDocument();
  expect(screen.getByTitle("medium")).toBeInTheDocument();
  expect(await save()).toEqual({
    otherFields,
    agents: { designer: { temperature: 0.2 } },
  });
});

it("falls back to root agents for missing presets, missing parents and cycles", () => {
  const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
  try {
    renderForm({ agents: { oracle: { model: "pinned" } } });
    for (const presets of [
      { other: { designer: { model: "first" } } },
      { a: { extends: "missing", designer: { model: "first" } } },
      {
        a: { extends: "b", designer: { model: "first" } },
        b: { extends: "a" },
      },
    ]) {
      fireEvent.change(document.getElementById("omo-other-fields")!, {
        target: { value: JSON.stringify({ preset: "a", presets }) },
      });
      expect(screen.getByText("pinned")).toBeInTheDocument();
      expect(screen.queryByText("first")).not.toBeInTheDocument();
      expect(warn).toHaveBeenCalledWith(
        expect.stringContaining("[OMO Slim]"),
        expect.any(String),
      );
      warn.mockClear();
    }
  } finally {
    warn.mockRestore();
  }
});
