import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderWithQueryClient } from "../utils/testQueryClient";

const mocks = vi.hoisted(() => ({
  readAgentModels: vi.fn(),
  writeAgentModels: vi.fn(),
  readLocalFile: vi.fn(),
}));

vi.mock("@/lib/api/omo", () => ({
  omoApi: { readLocalFile: mocks.readLocalFile },
  omoNativeApi: {
    readAgentModels: mocks.readAgentModels,
    writeAgentModels: mocks.writeAgentModels,
  },
}));

vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));

import {
  OMO_NATIVE_AGENTS,
  OMO_NATIVE_CATEGORIES,
  OmoNativeAgentModelsCard,
} from "@/components/providers/OmoNativeAgentModelsCard";

const CONFIG_PATH = "/Users/me/.omo/omo.jsonc";

function renderCard() {
  return renderWithQueryClient(<OmoNativeAgentModelsCard />);
}

describe("OmoNativeAgentModelsCard", () => {
  beforeEach(() => {
    vi.clearAllMocks();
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
    mocks.readLocalFile.mockResolvedValue({ agents: {}, categories: {} });
  });

  it("offers a model field for every agent and category the standalone CLI knows", async () => {
    renderCard();

    expect(await screen.findByText(CONFIG_PATH)).toBeInTheDocument();
    for (const key of OMO_NATIVE_AGENTS) {
      expect(screen.getByLabelText(key)).toBeInTheDocument();
    }
    for (const key of OMO_NATIVE_CATEGORIES) {
      expect(screen.getByLabelText(key)).toBeInTheDocument();
    }
    expect(screen.queryByLabelText("sisyphus")).toBeNull();
  });

  it("saves only the rows that name a model", async () => {
    const user = userEvent.setup();
    renderCard();

    const explore = await screen.findByLabelText("explore");
    await user.type(explore, "my-provider/deepseek-v4");
    await user.click(screen.getByRole("button", { name: "common.save" }));

    await waitFor(() =>
      expect(mocks.writeAgentModels).toHaveBeenCalledWith(
        { explore: { model: "my-provider/deepseek-v4" } },
        {},
      ),
    );
  });

  it("maps the OpenCode plugin config onto the standalone agent and category names", async () => {
    const user = userEvent.setup();
    mocks.readLocalFile.mockResolvedValue({
      agents: {
        explore: { model: "p/explore" },
        sisyphus: { model: "p/sisyphus" },
      },
      categories: {
        deep: { model: "p/deep" },
        quick: { model: "p/quick" },
      },
    });
    renderCard();

    await user.click(
      await screen.findByRole("button", { name: "omo.copyFromPlugin" }),
    );

    await waitFor(() =>
      expect((screen.getByLabelText("explore") as HTMLInputElement).value).toBe(
        "p/explore",
      ),
    );
    expect((screen.getByLabelText("deep-high") as HTMLInputElement).value).toBe(
      "p/deep",
    );
    expect((screen.getByLabelText("deep-low") as HTMLInputElement).value).toBe(
      "p/deep",
    );
    expect((screen.getByLabelText("quick") as HTMLInputElement).value).toBe(
      "p/quick",
    );
    expect((screen.getByLabelText("librarian") as HTMLInputElement).value).toBe(
      "",
    );
  });
});
