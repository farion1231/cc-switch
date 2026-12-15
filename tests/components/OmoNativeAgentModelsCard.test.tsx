import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  createTestQueryClient,
  renderWithQueryClient,
} from "../utils/testQueryClient";

const mocks = vi.hoisted(() => ({
  readAgentModels: vi.fn(),
  writeAgentModels: vi.fn(),
}));
vi.mock("@/lib/api/omo", () => ({
  omoNativeApi: {
    readAgentModels: mocks.readAgentModels,
    writeAgentModels: mocks.writeAgentModels,
  },
}));
vi.mock("@/lib/query/queries", () => ({
  useProvidersQuery: (appId: string) => ({
    data: {
      providers:
        appId === "omo-native"
          ? {
              "native-provider": {
                name: "native-provider",
                settingsConfig: {
                  models: [{ id: "native-flash" }, { id: "native-opus" }],
                },
              },
            }
          : {
              "opencode-provider": {
                name: "opencode-provider",
                settingsConfig: { models: [{ id: "opencode-only" }] },
              },
            },
    },
  }),
}));
vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));
vi.mock("@/lib/query/omo", () => ({
  useReadOmoLocalFile: () => ({ mutateAsync: vi.fn(), isPending: false }),
  useReadOmoSlimLocalFile: () => ({ mutateAsync: vi.fn(), isPending: false }),
}));

import {
  OMO_NATIVE_AGENTS,
  OMO_NATIVE_CATEGORIES,
  OmoNativeAgentModelsCard,
} from "@/components/providers/OmoNativeAgentModelsCard";

const CONFIG_PATH = "/Users/me/.omo/omo.jsonc";

async function renderEditor() {
  const user = userEvent.setup();
  renderWithQueryClient(<OmoNativeAgentModelsCard />);
  await screen.findByText(CONFIG_PATH);
  return user;
}

describe("OmoNativeAgentModelsCard", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    HTMLElement.prototype.scrollIntoView = vi.fn();
    mocks.readAgentModels.mockResolvedValue({
      agents: {},
      categories: {},
      path: CONFIG_PATH,
    });
    mocks.writeAgentModels.mockImplementation(
      async (agents: unknown, categories: unknown) => ({
        agents,
        categories,
        path: CONFIG_PATH,
      }),
    );
  });

  it("renders all seven native agent rows and nine category rows inline", async () => {
    await renderEditor();
    const boxes = screen.getAllByRole("combobox");
    expect(boxes).toHaveLength(16);
    for (const meta of Object.values(OMO_NATIVE_AGENTS))
      expect(screen.getByText(meta.name)).toBeInTheDocument();
    for (const key of Object.keys(OMO_NATIVE_CATEGORIES))
      expect(screen.getByText(key)).toBeInTheDocument();
    expect(screen.getByText("Other Fields (JSON)")).toBeInTheDocument();
    expect(screen.getByText("provider.configJson")).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "common.cancel" }),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "common.save" }),
    ).toBeInTheDocument();
  });

  it("provides model options only from the native provider catalog", async () => {
    const user = await renderEditor();
    await user.click(screen.getAllByRole("combobox")[0]);
    expect(
      await screen.findByText("native-provider / native-flash"),
    ).toBeInTheDocument();
    expect(
      screen.getByText("native-provider / native-opus"),
    ).toBeInTheDocument();
    expect(
      screen.queryByText("opencode-provider / opencode-only"),
    ).not.toBeInTheDocument();
  });

  it("saves only filled rows through the native command", async () => {
    const user = await renderEditor();
    await user.click(screen.getAllByRole("combobox")[0]);
    await user.click(await screen.findByText("native-provider / native-flash"));
    await user.click(screen.getByRole("button", { name: "common.save" }));
    await waitFor(() =>
      expect(mocks.writeAgentModels).toHaveBeenCalledWith(
        { explore: { model: "native-provider/native-flash" } },
        {},
      ),
    );
  });

  it("cancels by restoring the values loaded from native config", async () => {
    mocks.readAgentModels.mockResolvedValue({
      agents: { explore: { model: "native-provider/native-opus" } },
      categories: {},
      path: CONFIG_PATH,
    });
    const user = await renderEditor();
    await user.click(screen.getAllByRole("combobox")[0]);
    await user.click(await screen.findByText("native-provider / native-flash"));
    await user.click(screen.getByRole("button", { name: "common.cancel" }));
    await user.click(screen.getAllByRole("combobox")[0]);
    expect(
      (await screen.findAllByText("native-provider / native-opus")).length,
    ).toBeGreaterThan(0);
    await user.keyboard("{Escape}");
    await user.click(screen.getByRole("button", { name: "common.save" }));
    await waitFor(() =>
      expect(mocks.writeAgentModels).toHaveBeenCalledWith(
        { explore: { model: "native-provider/native-opus" } },
        {},
      ),
    );
  });

  it("keeps the saved model after closing and reopening the editor", async () => {
    const client = createTestQueryClient();
    let stored: {
      agents: Record<string, unknown>;
      categories: Record<string, unknown>;
      path: string;
    } = {
      agents: { explore: { model: "native-provider/native-opus" } },
      categories: {},
      path: CONFIG_PATH,
    };
    mocks.readAgentModels.mockImplementation(async () =>
      JSON.parse(JSON.stringify(stored)),
    );
    mocks.writeAgentModels.mockImplementation(
      async (
        agents: Record<string, unknown>,
        categories: Record<string, unknown>,
      ) => {
        stored = { agents, categories, path: CONFIG_PATH };
        return JSON.parse(JSON.stringify(stored));
      },
    );
    const user = userEvent.setup();
    const first = render(
      <QueryClientProvider client={client}>
        <OmoNativeAgentModelsCard />
      </QueryClientProvider>,
    );
    await screen.findByText(CONFIG_PATH);
    await user.click(screen.getAllByRole("combobox")[0]);
    await user.click(await screen.findByText("native-provider / native-flash"));
    await user.click(screen.getByRole("button", { name: "common.save" }));
    await waitFor(() =>
      expect(mocks.writeAgentModels).toHaveBeenCalledWith(
        { explore: { model: "native-provider/native-flash" } },
        {},
      ),
    );

    first.unmount();
    render(
      <QueryClientProvider client={client}>
        <OmoNativeAgentModelsCard />
      </QueryClientProvider>,
    );
    await screen.findByText(CONFIG_PATH);
    await waitFor(() =>
      expect(screen.getAllByRole("combobox")[0]).toHaveTextContent(
        "native-provider / native-flash",
      ),
    );
    expect(mocks.readAgentModels).toHaveBeenCalledTimes(1);
  });

  it("persists drafts before the enclosing provider form submits", async () => {
    const client = createTestQueryClient();
    let stored: {
      agents: Record<string, unknown>;
      categories: Record<string, unknown>;
      path: string;
    } = {
      agents: { explore: { model: "native-provider/native-opus" } },
      categories: {},
      path: CONFIG_PATH,
    };
    mocks.readAgentModels.mockImplementation(async () =>
      JSON.parse(JSON.stringify(stored)),
    );
    mocks.writeAgentModels.mockImplementation(
      async (
        agents: Record<string, unknown>,
        categories: Record<string, unknown>,
      ) => {
        stored = { agents, categories, path: CONFIG_PATH };
        return JSON.parse(JSON.stringify(stored));
      },
    );
    let storedAtSubmit: typeof stored | null = null;
    const onSubmit = vi.fn(() => {
      storedAtSubmit = JSON.parse(JSON.stringify(stored));
    });
    const user = userEvent.setup();
    const first = render(
      <QueryClientProvider client={client}>
        <form
          onSubmit={(event) => {
            event.preventDefault();
            onSubmit();
          }}
        >
          <OmoNativeAgentModelsCard />
          <button type="submit">panel-save</button>
        </form>
      </QueryClientProvider>,
    );
    await screen.findByText(CONFIG_PATH);
    await user.click(screen.getAllByRole("combobox")[0]);
    await user.click(await screen.findByText("native-provider / native-flash"));
    await user.click(screen.getByRole("button", { name: "panel-save" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));

    expect(mocks.writeAgentModels).toHaveBeenCalledWith(
      { explore: { model: "native-provider/native-flash" } },
      {},
    );
    expect(storedAtSubmit).toEqual({
      agents: { explore: { model: "native-provider/native-flash" } },
      categories: {},
      path: CONFIG_PATH,
    });

    first.unmount();
    render(
      <QueryClientProvider client={client}>
        <OmoNativeAgentModelsCard />
      </QueryClientProvider>,
    );
    await screen.findByText(CONFIG_PATH);
    await waitFor(() =>
      expect(screen.getAllByRole("combobox")[0]).toHaveTextContent(
        "native-provider / native-flash",
      ),
    );
  });
});
