import { QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import PromptFormPanel from "@/components/prompts/PromptFormPanel";
import PromptPanel from "@/components/prompts/PromptPanel";
import type { PromptScope } from "@/components/prompts/PromptPageFrame";
import {
  promptsApi,
  type AppId,
  type SharedPrompt,
  type SharedPromptIssue,
} from "@/lib/api";
import { createTestQueryClient } from "../utils/testQueryClient";

const toastMocks = vi.hoisted(() => ({ success: vi.fn(), error: vi.fn() }));

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, options?: Record<string, unknown>) =>
      options ? `${key}:${Object.values(options).join("|")}` : key,
    i18n: { language: "en" },
  }),
}));

vi.mock("sonner", () => ({
  toast: Object.assign(vi.fn(), { ...toastMocks, dismiss: vi.fn() }),
}));

vi.mock("@/hooks/useTauriEvent", () => ({ useTauriEvent: vi.fn() }));

const APPS: AppId[] = ["claude", "codex", "opencode"];

let stored: SharedPrompt[];
let issues: SharedPromptIssue[];

const createShared = (overrides: Partial<SharedPrompt> = {}): SharedPrompt => ({
  id: "base",
  name: "Base rules",
  content: "# Base\nBe brief.",
  position: "end",
  apps: ["claude"],
  ...overrides,
});

const renderPanel = (appId: PromptScope = "shared") => {
  const onAppChange = vi.fn();
  render(
    <QueryClientProvider client={createTestQueryClient()}>
      <PromptPanel appId={appId} apps={APPS} onAppChange={onAppChange} />
    </QueryClientProvider>,
  );
  return { onAppChange, user: userEvent.setup() };
};

const cell = (state: "on" | "off", name: string, app: string) =>
  screen.findByRole("button", {
    name: `appMatrix.cell.${state}:${name}|${app}`,
  });

beforeEach(() => {
  vi.restoreAllMocks();
  toastMocks.success.mockReset();
  toastMocks.error.mockReset();
  stored = [createShared()];
  issues = [];
  vi.spyOn(promptsApi, "getSharedPrompts").mockImplementation(async () =>
    structuredClone(stored),
  );
  vi.spyOn(promptsApi, "getSharedPromptIssues").mockImplementation(async () =>
    structuredClone(issues),
  );
  vi.spyOn(promptsApi, "upsertSharedPrompt").mockImplementation(
    async (prompt) => {
      const index = stored.findIndex(({ id }) => id === prompt.id);
      if (index < 0) stored.push(prompt);
      else stored[index] = prompt;
    },
  );
  vi.spyOn(promptsApi, "deleteSharedPrompt").mockImplementation(async (id) => {
    stored = stored.filter((prompt) => prompt.id !== id);
  });
  vi.spyOn(promptsApi, "keepSharedPromptEdit").mockResolvedValue();
  vi.spyOn(promptsApi, "discardSharedPromptEdit").mockResolvedValue();
  vi.spyOn(promptsApi, "openFolder").mockResolvedValue();
});

describe("SharedPromptPanel", () => {
  it("ticks and clears one app without touching the others", async () => {
    const { user } = renderPanel();

    await user.click(await cell("off", "Base rules", "Codex"));
    await cell("on", "Base rules", "Codex");
    expect(stored[0].apps).toEqual(["claude", "codex"]);

    await user.click(await cell("on", "Base rules", "Claude Code"));
    await cell("off", "Base rules", "Claude Code");
    expect(stored).toEqual([createShared({ apps: ["codex"] })]);
  });

  it("ticks every unticked prompt from the column header", async () => {
    stored.push(createShared({ id: "tone", name: "Tone", apps: [] }));
    const { user } = renderPanel();

    await user.click(
      await screen.findByRole("button", { name: /columnAria:Claude Code/ }),
    );
    await user.click(
      screen.getByRole("button", { name: "appMatrix.pop.enableRest:1" }),
    );
    await cell("on", "Tone", "Claude Code");
    expect(promptsApi.upsertSharedPrompt).toHaveBeenCalledTimes(1);
    expect(stored[1].apps).toEqual(["claude"]);
  });

  it.each([
    { position: "start", clicks: [] },
    { position: "end", clicks: ["prompts.shared.end"] },
  ])("adds a prompt at the $position and no ticked app", async (place) => {
    stored = [];
    const { user } = renderPanel();
    await screen.findByText("prompts.shared.emptyTitle");

    await user.click(
      screen.getAllByRole("button", { name: "prompts.shared.add" })[0],
    );
    await user.type(screen.getByLabelText(/^prompts.name/), "  Intro  ");
    for (const name of place.clicks) {
      await user.click(screen.getByRole("button", { name }));
    }
    fireEvent.change(screen.getByLabelText("prompts.content"), {
      target: { value: "Read this first.\n" },
    });
    await user.click(screen.getByRole("button", { name: "prompts.addSubmit" }));

    await cell("off", "Intro", "Claude Code");
    expect(stored).toEqual([
      {
        id: expect.stringMatching(/^shared-\d+$/),
        name: "Intro",
        content: "Read this first.",
        position: place.position,
        apps: [],
      },
    ]);
    expect(screen.queryByLabelText("prompts.content")).not.toBeInTheDocument();
  });

  it("refuses blank text and a name that is already used", async () => {
    const { user } = renderPanel();
    await cell("on", "Base rules", "Claude Code");
    await user.click(
      screen.getByRole("button", { name: "prompts.shared.add" }),
    );
    const save = screen.getByRole("button", { name: "prompts.addSubmit" });

    await user.type(screen.getByLabelText(/^prompts.name/), "Base rules");
    await user.click(save);
    expect(screen.getByText("prompts.shared.nameTaken")).toBeInTheDocument();
    expect(
      screen.getByText("prompts.shared.contentRequired"),
    ).toBeInTheDocument();
    expect(promptsApi.upsertSharedPrompt).not.toHaveBeenCalled();
  });

  it("refuses braces in the name and a shared prompt inside the text", async () => {
    const { user } = renderPanel();
    await cell("on", "Base rules", "Claude Code");
    await user.click(
      screen.getByRole("button", { name: "prompts.shared.add" }),
    );
    fireEvent.change(screen.getByLabelText(/^prompts.name/), {
      target: { value: "a}b" },
    });
    fireEvent.change(screen.getByLabelText("prompts.content"), {
      target: { value: "See {{shared:Base rules}}" },
    });
    await user.click(screen.getByRole("button", { name: "prompts.addSubmit" }));

    expect(screen.getByText("prompts.shared.nameInvalid")).toBeInTheDocument();
    expect(
      screen.getByText("prompts.shared.contentNested"),
    ).toBeInTheDocument();
    expect(promptsApi.upsertSharedPrompt).not.toHaveBeenCalled();
  });

  it("shows the marker to write for the typed name", async () => {
    const { user } = renderPanel();
    await user.click(
      await screen.findByRole("button", {
        name: "prompts.editAria:Base rules",
      }),
    );
    expect(
      screen.getByText("prompts.shared.tokenHint:{{shared:Base rules}}"),
    ).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText(/^prompts.name/), {
      target: { value: "House rules " },
    });
    expect(
      screen.getByText("prompts.shared.tokenHint:{{shared:House rules}}"),
    ).toBeInTheDocument();
  });

  it("names the start or end next to the apps that set another place", async () => {
    stored = [createShared({ apps: ["codex"], inlineApps: ["codex"] })];
    renderPanel();
    const detail = await screen.findByText(/prompts.shared.inlineUse:Codex/);
    expect(detail).toHaveTextContent("prompts.shared.end");
  });

  it("ticks and clears an app whose own text sets the place", async () => {
    stored = [createShared({ apps: [], inlineApps: ["codex"] })];
    const { user } = renderPanel();
    await user.click(await cell("off", "Base rules", "Codex"));
    await user.click(await cell("on", "Base rules", "Codex"));
    await cell("off", "Base rules", "Codex");
    expect(stored[0].apps).toEqual([]);
  });

  it("does not delete a prompt that an app's own text still names", async () => {
    stored = [createShared({ apps: [], inlineApps: ["codex"] })];
    const { user } = renderPanel();
    await screen.findByText(/prompts.shared.inlineUse:Codex/);
    expect(screen.getByText("mcpPage.notEnabled")).toBeInTheDocument();

    await user.click(
      screen.getByRole("button", {
        name: "prompts.shared.deleteAria:Base rules",
      }),
    );
    expect(promptsApi.deleteSharedPrompt).not.toHaveBeenCalled();
  });

  it("keeps the form open with the typed text when saving fails", async () => {
    vi.mocked(promptsApi.upsertSharedPrompt).mockRejectedValue("disk full");
    const { user } = renderPanel();
    await user.click(
      await screen.findByRole("button", {
        name: "prompts.editAria:Base rules",
      }),
    );
    const content = screen.getByLabelText("prompts.content");
    fireEvent.change(content, { target: { value: "Changed" } });
    await user.click(
      screen.getByRole("button", { name: "prompts.shared.saveAndUpdate:1" }),
    );

    await waitFor(() =>
      expect(toastMocks.error).toHaveBeenCalledWith(
        "prompts.saveFailed",
        expect.objectContaining({ description: "disk full" }),
      ),
    );
    expect(screen.getByLabelText("prompts.content")).toHaveValue("Changed");
  });

  it("still shows a hidden app that is ticked, so it can be cleared", async () => {
    stored = [createShared({ apps: ["gemini"] })];
    const { user } = renderPanel();

    await user.click(await cell("on", "Base rules", "Gemini CLI"));
    await waitFor(() => expect(stored[0].apps).toEqual([]));
  });

  it("finds an outside edit when the window gets the focus back", async () => {
    renderPanel();
    await cell("on", "Base rules", "Claude Code");
    issues = [{ kind: "edited", app: "codex", id: "base", name: "Base rules" }];

    fireEvent.focus(window);
    await screen.findByText("prompts.shared.editedTitle:Base rules|Codex");
  });

  it("deletes only a prompt that no app uses", async () => {
    stored.push(createShared({ id: "tone", name: "Tone", apps: [] }));
    const { user } = renderPanel();

    await user.click(
      await screen.findByRole("button", {
        name: "prompts.shared.deleteAria:Base rules",
      }),
    );
    expect(promptsApi.deleteSharedPrompt).not.toHaveBeenCalled();

    await user.click(
      screen.getByRole("button", { name: "prompts.shared.deleteAria:Tone" }),
    );
    await waitFor(() =>
      expect(screen.queryByText("Tone")).not.toBeInTheDocument(),
    );
    expect(stored.map(({ id }) => id)).toEqual(["base"]);
  });

  it("asks what to do with an outside edit", async () => {
    issues = [{ kind: "edited", app: "codex", id: "base", name: "Base rules" }];
    const { user } = renderPanel();

    await screen.findByText("prompts.shared.editedTitle:Base rules|Codex");
    await user.click(
      screen.getByRole("button", { name: "provider.editConflict.keepTheirs" }),
    );
    expect(promptsApi.keepSharedPromptEdit).toHaveBeenCalledWith(
      "codex",
      "base",
    );
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "prompts.shared.restore" }),
      ).toBeEnabled(),
    );
    await user.click(
      screen.getByRole("button", { name: "prompts.shared.restore" }),
    );
    expect(promptsApi.discardSharedPromptEdit).toHaveBeenCalledWith(
      "codex",
      "base",
    );
  });
});

describe("shared prompts on an app's page", () => {
  beforeEach(() => {
    vi.spyOn(promptsApi, "getPrompts").mockResolvedValue({
      own: { id: "own", name: "Own", content: "Own text", enabled: true },
    });
    vi.spyOn(promptsApi, "getCurrentFileContent").mockResolvedValue("Own text");
    vi.spyOn(promptsApi, "upsertPrompt").mockResolvedValue();
  });

  it("shows only the issues of that app", async () => {
    issues = [
      { kind: "damaged", app: "claude" },
      { kind: "damaged", app: "codex" },
    ];
    renderPanel("claude");
    await screen.findByText("prompts.shared.damagedTitle:Claude Code");
    expect(
      screen.queryByText("prompts.shared.damagedTitle:Codex"),
    ).not.toBeInTheDocument();
  });

  it("says why an app's prompt could not be written", async () => {
    vi.mocked(promptsApi.upsertPrompt).mockRejectedValue("markers damaged");
    const { user } = renderPanel("claude");
    const disable = await screen.findByRole("button", {
      name: "prompts.disableAria:Own",
    });
    await waitFor(() => expect(disable).toBeEnabled());
    await user.click(disable);
    await waitFor(() =>
      expect(toastMocks.error).toHaveBeenCalledWith(
        "prompts.disableFailed",
        expect.objectContaining({ description: "markers damaged" }),
      ),
    );
  });

  it("opens the shared list from the app picker", async () => {
    const { user, onAppChange } = renderPanel("claude");
    await user.click(
      await screen.findByRole("button", { name: /^prompts.appLabel/ }),
    );
    await user.click(
      await screen.findByRole("button", { name: /^prompts.shared.title/ }),
    );
    expect(onAppChange).toHaveBeenCalledWith("shared");
  });

  it("does not claim the file is empty while shared text stays in it", async () => {
    const { user } = renderPanel("claude");
    const disable = await screen.findByRole("button", {
      name: "prompts.disableAria:Own",
    });
    await waitFor(() => expect(disable).toBeEnabled());
    await user.click(disable);
    await waitFor(() =>
      expect(toastMocks.success).toHaveBeenCalledWith(
        expect.stringMatching(/^prompts.shared.disabledToast:Own/),
        expect.anything(),
      ),
    );
  });

  it("names the shared prompts around the text box", () => {
    render(
      <PromptFormPanel
        appId="claude"
        sharedPrompts={[
          createShared({ id: "1", name: "Intro", position: "start" }),
          createShared({ id: "2", name: "Base" }),
          createShared({ id: "3", name: "Tone" }),
          createShared({ id: "4", name: "Codex only", apps: ["codex"] }),
        ]}
        onSave={vi.fn()}
        onClose={vi.fn()}
      />,
    );
    const start = screen.getByText("prompts.shared.startHint:Intro");
    const end = screen.getByText(/^prompts.shared.endHint:Base.*Tone$/);
    const content = screen.getByLabelText("prompts.content");
    const following = Node.DOCUMENT_POSITION_FOLLOWING;
    expect(start.compareDocumentPosition(content)).toBe(following);
    expect(content.compareDocumentPosition(end)).toBe(following);
    expect(screen.queryByText(/Codex only/)).not.toBeInTheDocument();
  });

  it("follows the markers typed into the text", () => {
    render(
      <PromptFormPanel
        appId="claude"
        sharedPrompts={[
          createShared({ id: "1", name: "Base" }),
          createShared({ id: "2", name: "Tone" }),
          createShared({ id: "3", name: "Codex only", apps: ["codex"] }),
        ]}
        onSave={vi.fn()}
        onClose={vi.fn()}
      />,
    );
    expect(screen.queryByText(/inlineHint/)).not.toBeInTheDocument();

    fireEvent.change(screen.getByLabelText("prompts.content"), {
      target: {
        value:
          "{{shared:Base}} then {{shared:Codex only}} and {{shared:Missing}}",
      },
    });
    expect(
      screen.getByText("prompts.shared.inlineHint:Base"),
    ).toBeInTheDocument();
    expect(
      screen.getByText("prompts.shared.offHint:Codex only"),
    ).toBeInTheDocument();
    expect(screen.getByText("prompts.shared.endHint:Tone")).toBeInTheDocument();
    expect(
      screen.getByText("prompts.shared.unknownHint:Missing"),
    ).toBeInTheDocument();
  });
});
