import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { CopyProviderDialog } from "@/components/providers/CopyProviderDialog";
import * as copyApi from "@/lib/api/providerCopy";
import type { ProviderCopyDraft } from "@/lib/api/providerCopy";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import type { AppId } from "@/lib/api";
import { toast } from "@/lib/toast";
import { CLAUDE_DESKTOP_STATUS_QUERY_KEY } from "@/lib/query/queries";
import { createTestQueryClient } from "../utils/testQueryClient";

vi.mock("@/components/apps/useToolManagement", async (importOriginal) => ({
  ...(await importOriginal<
    typeof import("@/components/apps/useToolManagement")
  >()),
  useToolManagement: () => ({
    toolVersionByName: new Map([["codex", { version: "1.0" }]]),
    installReports: null,
    isLoadingTools: false,
  }),
}));

const source = {
  id: "source",
  name: "Gateway",
  settingsConfig: { models: ["source-model"] },
};
const draft: ProviderCopyDraft = {
  provider: {
    id: "new",
    name: "Gateway",
    settingsConfig: { gateway: { wireProtocol: "openai" } },
  },
};
function setup() {
  const client = createTestQueryClient();
  client.setQueryData(CLAUDE_DESKTOP_STATUS_QUERY_KEY, { installed: true });
  client.setQueryData(["config-status", "workbuddy"], { exists: true });
  client.setQueryData(["config-status", "zcode"], { exists: false });
  client.setQueryData(["agy-desktop-status"], { installed: true });
  const here = vi.fn().mockResolvedValue(true),
    show = vi.fn(),
    close = vi.fn();
  render(
    <QueryClientProvider client={client}>
      <CopyProviderDialog
        app="claude"
        appOrder={[
          "codex",
          "zcode",
          "agy",
          ...Object.keys(APP_DISPLAY_NAME).filter(
            (id) => !["codex", "zcode", "agy"].includes(id),
          ),
        ]}
        provider={source}
        onDuplicateHere={here}
        onOpenDraft={show}
        onClose={close}
      />
    </QueryClientProvider>,
  );
  return { here, show, close };
}
const choose = (id: AppId) =>
  fireEvent.click(screen.getByRole("button", { name: APP_DISPLAY_NAME[id] }));
afterEach(() => vi.restoreAllMocks());
describe("provider copy", () => {
  it("opens the selected application's prefilled add form immediately", async () => {
    const prepare = vi
      .spyOn(copyApi, "prepareProviderCopy")
      .mockResolvedValue(draft);
    const { here, show } = setup();
    fireEvent.click(screen.getByLabelText("copyProvider.other"));
    expect(prepare).not.toHaveBeenCalled();
    expect(screen.queryByText("source-model")).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "copyProvider.confirm" }),
    ).not.toBeInTheDocument();
    expect(
      screen
        .getByRole("button", { name: "Antigravity" })
        .querySelector('[data-app-glyph="agy"]'),
    ).not.toBeNull();
    choose("agy");
    await waitFor(() => expect(show).toHaveBeenCalledWith("agy", draft));
    expect(show).toHaveBeenCalledOnce();
    expect(prepare).toHaveBeenCalledWith("claude", source, "agy");
    expect(here).not.toHaveBeenCalled();
  });
  it("groups destinations like the apps page and lets an uninstalled card open its form", async () => {
    vi.spyOn(copyApi, "prepareProviderCopy").mockResolvedValue(draft);
    const { show } = setup();
    fireEvent.click(screen.getByLabelText("copyProvider.other"));
    const installed = within(
      screen.getByRole("region", { name: "appsPage.sectionInstalled" }),
    );
    const missing = within(
      screen.getByRole("region", { name: "appsPage.sectionNotInstalled" }),
    );
    // Only Antigravity Desktop is installed in this fixture.
    const ordered = installed
      .getAllByRole("button")
      .map((card) => card.getAttribute("aria-label"));
    expect(ordered.slice(0, 2)).toEqual(["Codex", "Antigravity"]);
    expect(
      installed.getByRole("button", { name: "WorkBuddy" }),
    ).toBeInTheDocument();
    expect(installed.queryByRole("button", { name: "Claude Code" })).toBeNull();
    fireEvent.click(missing.getByRole("button", { name: "ZCode" }));
    await waitFor(() => expect(show).toHaveBeenCalledWith("zcode", draft));
  });
  it("warns when the destination falls back to another protocol", async () => {
    const warning = vi.spyOn(toast, "warning").mockImplementation(() => "");
    vi.spyOn(copyApi, "prepareProviderCopy").mockResolvedValue({
      ...draft,
      fallback: { from: "anthropic", to: "openai_chat" },
    });
    const { show } = setup();
    fireEvent.click(screen.getByLabelText("copyProvider.other"));
    choose("codex");
    await waitFor(() => expect(show).toHaveBeenCalledOnce());
    expect(warning).toHaveBeenCalledWith("copyProvider.protocolFallback");
  });

  it("does not open a late draft after the user cancels", async () => {
    let finish!: (draft: ProviderCopyDraft) => void;
    vi.spyOn(copyApi, "prepareProviderCopy").mockImplementation(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    );
    const { show, close } = setup();
    fireEvent.click(screen.getByLabelText("copyProvider.other"));
    choose("codex");
    fireEvent.click(screen.getByRole("button", { name: "common.cancel" }));
    await act(async () => finish(draft));
    expect(close).toHaveBeenCalledOnce();
    expect(show).not.toHaveBeenCalled();
  });
  it("keeps the current-app copy behind its own confirmation", async () => {
    const prepare = vi.spyOn(copyApi, "prepareProviderCopy");
    const { here, close } = setup();
    expect(here).not.toHaveBeenCalled();
    fireEvent.click(
      screen.getByRole("button", { name: "copyProvider.confirm" }),
    );
    await waitFor(() => expect(close).toHaveBeenCalledOnce());
    expect(here).toHaveBeenCalledWith(source);
    expect(prepare).not.toHaveBeenCalled();
  });
});
