import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { DshCodexAccount } from "@/components/providers/DshCodexAccount";
import { discardUnsavedChanges, hasUnsavedChanges } from "@/lib/unsavedChanges";
import { createTestQueryClient } from "../utils/testQueryClient";
import { fetchCodexOauthModels } from "@/lib/api/model-fetch";

vi.mock("@/lib/api/model-fetch", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/api/model-fetch")>()),
  fetchCodexOauthModels: vi.fn().mockResolvedValue([]),
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn().mockResolvedValue("acct-1"),
}));
vi.mock("@/components/providers/forms/CodexOAuthSection", () => ({
  CodexOAuthSection: () => null,
}));

describe("DSH Codex editable account form", () => {
  afterEach(() => discardUnsavedChanges());

  it("fetches model metadata for the selected synthetic account", async () => {
    render(
      <QueryClientProvider client={createTestQueryClient()}>
        <DshCodexAccount
          initialData={{ name: "Synthetic Codex", settingsConfig: {} }}
          onManageAccounts={vi.fn()}
          onApplied={vi.fn()}
        />
      </QueryClientProvider>,
    );
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "common.save" })).toBeEnabled(),
    );
    fireEvent.click(
      screen.getByRole("button", { name: "providerForm.fetchModels" }),
    );
    await waitFor(() =>
      expect(fetchCodexOauthModels).toHaveBeenCalledWith("acct-1"),
    );
  });

  it.each(["name", "add model", "delete model"])(
    "protects unsaved %s changes until the form unmounts",
    async (field) => {
      const view = render(
        <QueryClientProvider client={createTestQueryClient()}>
          <DshCodexAccount
            initialData={{
              name: "My Codex",
              settingsConfig: {
                models: { "custom-model": { name: "Custom" } },
              },
            }}
            onManageAccounts={vi.fn()}
            onApplied={vi.fn()}
          />
        </QueryClientProvider>,
      );
      const name = await screen.findByDisplayValue("My Codex");
      expect(hasUnsavedChanges()).toBe(false);
      if (field === "name")
        fireEvent.input(name, { target: { value: "edited" } });
      else
        fireEvent.click(
          screen.getByRole("button", {
            name: field === "add model" ? "Add manually" : "common.delete",
          }),
        );
      expect(hasUnsavedChanges()).toBe(true);
      view.unmount();
      expect(hasUnsavedChanges()).toBe(false);
    },
  );
});
