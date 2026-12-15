import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import userEvent from "@testing-library/user-event";
import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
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
  let scrollDescriptor: PropertyDescriptor | undefined;
  beforeEach(() => {
    scrollDescriptor = Object.getOwnPropertyDescriptor(
      HTMLElement.prototype,
      "scrollIntoView",
    );
    Object.defineProperty(HTMLElement.prototype, "scrollIntoView", {
      configurable: true,
      value: vi.fn(),
    });
    vi.mocked(fetchCodexOauthModels).mockResolvedValue([]);
    vi.mocked(invoke).mockClear();
  });
  afterEach(() => {
    discardUnsavedChanges();
    if (scrollDescriptor)
      Object.defineProperty(
        HTMLElement.prototype,
        "scrollIntoView",
        scrollDescriptor,
      );
    else Reflect.deleteProperty(HTMLElement.prototype, "scrollIntoView");
  });

  it.each([undefined, {}, { legacy: true }])(
    "handles native Codex model SDK options %j without silently dropping settings",
    async (options) => {
      const user = userEvent.setup();
      render(
        <QueryClientProvider client={createTestQueryClient()}>
          <DshCodexAccount
            initialData={{
              name: "Synthetic",
              settingsConfig: {
                models: { example: { name: "Example", options } },
              },
            }}
            onManageAccounts={vi.fn()}
            onApplied={vi.fn()}
          />
        </QueryClientProvider>,
      );
      if (options && "legacy" in options) {
        expect(
          screen.getByRole("button", { name: "common.save" }),
        ).toBeDisabled();
        await user.click(
          screen.getByRole("button", { name: "dsh.codex.removeOptions" }),
        );
        expect(hasUnsavedChanges()).toBe(true);
      }
      await waitFor(() =>
        expect(
          screen.getByRole("button", { name: "common.save" }),
        ).toBeEnabled(),
      );
      await user.click(
        screen.getByRole("button", { name: "Toggle model details" }),
      );
      expect(
        screen.getByRole("switch", { name: "pi.form.reasoning" }),
      ).toBeInTheDocument();
      expect(screen.queryByText("SDK 选项")).not.toBeInTheDocument();
      await user.click(screen.getByRole("button", { name: "common.save" }));
      await user.click(screen.getByRole("button", { name: "common.confirm" }));
      await waitFor(() =>
        expect(invoke).toHaveBeenCalledWith(
          "dsh_codex_bind",
          expect.anything(),
        ),
      );
      const payload = vi
        .mocked(invoke)
        .mock.calls.find(([cmd]) => cmd === "dsh_codex_bind")?.[1];
      expect(payload).toHaveProperty(
        "provider.settingsConfig.models.example.name",
        "Example",
      );
      expect(payload).not.toHaveProperty(
        "provider.settingsConfig.models.example.options",
      );
    },
  );

  it("saving a DSH account must not invalidate another app cache", async () => {
    const user = userEvent.setup();
    const client = createTestQueryClient();
    client.setQueryData(["providers", "codex"], { untouched: true });
    client.setQueryData(["providers", "dsh"], { mustRefresh: true });
    const applied = vi.fn();
    render(
      <QueryClientProvider client={client}>
        <DshCodexAccount
          initialData={{ name: "Synthetic", settingsConfig: { models: {} } }}
          onManageAccounts={vi.fn()}
          onApplied={applied}
        />
      </QueryClientProvider>,
    );
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "common.save" })).toBeEnabled(),
    );
    await user.click(screen.getByRole("button", { name: "common.save" }));
    await user.click(screen.getByRole("button", { name: "common.confirm" }));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("dsh_codex_bind", expect.anything()),
    );
    await waitFor(() => expect(applied).toHaveBeenCalledOnce());
    expect(client.getQueryState(["providers", "dsh"])?.isInvalidated).toBe(
      true,
    );
    await waitFor(() =>
      expect(client.getQueryState(["providers", "codex"])?.isInvalidated).toBe(
        false,
      ),
    );
  });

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

  it("persists reasoning with model edits and protects the unsaved selection", async () => {
    const user = userEvent.setup();
    render(
      <QueryClientProvider client={createTestQueryClient()}>
        <DshCodexAccount
          initialData={{
            name: "Synthetic",
            settingsConfig: {
              models: {
                example: {
                  name: "Example",
                  reasoningEfforts: { low: "low", high: "high" },
                },
              },
            },
          }}
          onManageAccounts={vi.fn()}
          onApplied={vi.fn()}
        />
      </QueryClientProvider>,
    );
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "common.save" })).toBeEnabled(),
    );
    await user.click(
      screen.getByRole("combobox", { name: "dsh.codex.reasoningLabel" }),
    );
    await user.click(
      screen.getByRole("option", { name: "pi.form.thinkingLevels.low" }),
    );
    expect(hasUnsavedChanges()).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "Add manually" }));
    expect(screen.getByRole("button", { name: "common.save" })).toBeDisabled();
    fireEvent.click(
      screen.getAllByRole("button", { name: "common.delete" }).at(-1)!,
    );
    await user.click(screen.getByRole("button", { name: "common.save" }));
    await user.click(screen.getByRole("button", { name: "common.confirm" }));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith(
        "dsh_codex_bind",
        expect.objectContaining({
          accountId: "acct-1",
          provider: expect.objectContaining({
            settingsConfig: expect.objectContaining({ reasoning: "low" }),
          }),
        }),
      ),
    );
  });

  it("blocks a persisted effort rejected by fresh model metadata", async () => {
    vi.mocked(fetchCodexOauthModels).mockResolvedValue([
      { id: "example", ownedBy: "Codex", reasoningEfforts: ["low", "high"] },
    ]);
    render(
      <QueryClientProvider client={createTestQueryClient()}>
        <DshCodexAccount
          initialData={{
            name: "Synthetic",
            settingsConfig: {
              reasoning: "off",
              models: {
                example: {
                  name: "Example",
                  reasoningEfforts: { off: null, low: "low", high: "high" },
                },
              },
            },
          }}
          onManageAccounts={vi.fn()}
          onApplied={vi.fn()}
        />
      </QueryClientProvider>,
    );
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "dsh.codex.reasoningUnavailable",
    );
    expect(screen.getByRole("button", { name: "common.save" })).toBeDisabled();
    expect(invoke).not.toHaveBeenCalledWith(
      "dsh_codex_bind",
      expect.anything(),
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

describe("DSH Codex capability save validation", () => {
  afterEach(() => discardUnsavedChanges());
  it("fills missing maps before binding a manual model with a default effort", async () => {
    vi.mocked(invoke).mockClear();
    vi.mocked(fetchCodexOauthModels).mockResolvedValue([
      {
        id: "example",
        ownedBy: null,
        reasoningEfforts: ["low", "xhigh", "max", "ultra"],
      },
    ]);
    render(
      <QueryClientProvider client={createTestQueryClient()}>
        <DshCodexAccount
          initialData={{
            name: "Manual",
            settingsConfig: {
              reasoning: "low",
              models: { example: { name: "Example" } },
            },
          }}
          onManageAccounts={vi.fn()}
          onApplied={vi.fn()}
        />
      </QueryClientProvider>,
    );
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "common.save" })).toBeEnabled(),
    );
    await userEvent.click(screen.getByRole("button", { name: "common.save" }));
    await userEvent.click(
      screen.getByRole("button", { name: "common.confirm" }),
    );
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith(
        "dsh_codex_bind",
        expect.objectContaining({
          provider: expect.objectContaining({
            settingsConfig: expect.objectContaining({
              reasoning: "low",
              models: {
                example: {
                  name: "Example",
                  reasoningEfforts: { low: "low", xhigh: "xhigh", max: "max" },
                },
              },
            }),
          }),
        }),
      ),
    );
  });
  it("blocks an incompatible map with no default effort selected", async () => {
    vi.mocked(fetchCodexOauthModels).mockResolvedValue([
      { id: "example", ownedBy: null, reasoningEfforts: ["low"] },
    ]);
    render(
      <QueryClientProvider client={createTestQueryClient()}>
        <DshCodexAccount
          initialData={{
            name: "Invalid",
            settingsConfig: {
              models: { example: { reasoningEfforts: { off: null } } },
            },
          }}
          onManageAccounts={vi.fn()}
          onApplied={vi.fn()}
        />
      </QueryClientProvider>,
    );
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "dsh.codex.reasoningMappingInvalid",
    );
    expect(screen.getByRole("button", { name: "common.save" })).toBeDisabled();
  });
  it("keeps declared valid maps usable if capability discovery fails", async () => {
    vi.mocked(fetchCodexOauthModels).mockRejectedValue(
      new Error("temporary network error"),
    );
    render(
      <QueryClientProvider client={createTestQueryClient()}>
        <DshCodexAccount
          initialData={{
            name: "Offline",
            settingsConfig: {
              reasoning: "low",
              models: { example: { reasoningEfforts: { low: "low" } } },
            },
          }}
          onManageAccounts={vi.fn()}
          onApplied={vi.fn()}
        />
      </QueryClientProvider>,
    );
    expect(
      await screen.findByText("dsh.codex.reasoningCapabilitiesUnavailable"),
    ).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "common.save" })).toBeEnabled();
  });
});

describe("DSH catalog refresh failures", () => {
  afterEach(() => discardUnsavedChanges());
  it("keeps known per-account constraints after a later request fails", async () => {
    const client = createTestQueryClient();
    client.setQueryData(
      ["dsh-codex-model-capabilities", "acct-1"],
      [{ id: "example", ownedBy: null, reasoningEfforts: ["low"] }],
      { updatedAt: Date.now() - 120_000 },
    );
    vi.mocked(fetchCodexOauthModels).mockRejectedValue(
      new Error("temporary network error"),
    );
    render(
      <QueryClientProvider client={client}>
        <DshCodexAccount
          initialData={{
            name: "Cached",
            settingsConfig: {
              reasoning: "off",
              models: {
                example: {
                  name: "Example",
                  reasoningEfforts: { off: null, low: "low" },
                },
              },
            },
          }}
          onManageAccounts={vi.fn()}
          onApplied={vi.fn()}
        />
      </QueryClientProvider>,
    );
    expect(
      await screen.findByText("dsh.codex.reasoningCapabilitiesUnavailable"),
    ).toBeInTheDocument();
    expect(screen.getByRole("alert")).toHaveTextContent(
      "dsh.codex.reasoningUnavailable",
    );
    expect(screen.getByRole("button", { name: "common.save" })).toBeDisabled();
  });
});

describe("known non-reasoning model controls", () => {
  afterEach(() => discardUnsavedChanges());
  it.each([
    { reasoningEfforts: false },
    { reasoning: false, reasoningEfforts: { low: "low" } },
  ])(
    "keeps the switch and saved declaration off for disabled state %j",
    async (disabled) => {
      vi.mocked(invoke).mockClear();
      vi.mocked(fetchCodexOauthModels).mockResolvedValue([
        { id: "example", ownedBy: null, reasoningEfforts: [] },
      ]);
      render(
        <QueryClientProvider client={createTestQueryClient()}>
          <DshCodexAccount
            initialData={{
              name: "Plain",
              settingsConfig: {
                models: { example: { name: "Example", ...disabled } },
              },
            }}
            onManageAccounts={vi.fn()}
            onApplied={vi.fn()}
          />
        </QueryClientProvider>,
      );
      await waitFor(() =>
        expect(
          screen.getByRole("button", { name: "common.save" }),
        ).toBeEnabled(),
      );
      await userEvent.click(
        screen.getByRole("button", { name: "Toggle model details" }),
      );
      const toggle = screen.getByRole("switch", { name: "pi.form.reasoning" });
      expect(toggle).not.toBeChecked();
      await userEvent.click(toggle);
      expect(toggle).not.toBeChecked();
      await userEvent.click(
        screen.getByRole("button", { name: "common.save" }),
      );
      await userEvent.click(
        screen.getByRole("button", { name: "common.confirm" }),
      );
      await waitFor(() =>
        expect(invoke).toHaveBeenCalledWith(
          "dsh_codex_bind",
          expect.objectContaining({
            provider: expect.objectContaining({
              settingsConfig: expect.objectContaining({
                models: {
                  example: expect.objectContaining({
                    reasoning: false,
                    reasoningEfforts: false,
                  }),
                },
              }),
            }),
          }),
        ),
      );
    },
  );
});
