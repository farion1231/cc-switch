import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ExistingProviderPickerDialog } from "@/components/providers/ExistingProviderPickerDialog";
import * as copyApi from "@/lib/api/providerCopy";
import type { ProviderCopyDraft } from "@/lib/api/providerCopy";
import { settingsApi } from "@/lib/api/settings";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import type { AppId } from "@/lib/api";
import type { Provider, Settings } from "@/types";
import { createTestQueryClient } from "../utils/testQueryClient";

const gateway: Provider = {
  id: "gateway",
  name: "Gateway",
  settingsConfig: {
    env: { ANTHROPIC_BASE_URL: "https://gw.example.com" },
    extra: { keep: true },
  },
  meta: { custom_endpoints: {} },
};
const official: Provider = {
  id: "official",
  name: "Official Login",
  category: "official",
  settingsConfig: {},
};
const codexCard: Provider = {
  id: "relay",
  name: "Relay",
  settingsConfig: { config: "" },
};
const draft: ProviderCopyDraft = {
  provider: { id: "copy-1", name: "Relay", settingsConfig: { env: {} } },
};

const order: AppId[] = [
  "codex",
  "claude",
  ...(Object.keys(APP_DISPLAY_NAME) as AppId[]).filter(
    (id) => id !== "codex" && id !== "claude",
  ),
];

function setup() {
  const client = createTestQueryClient();
  const settings = {
    appOrder: order,
    visibleApps: { gemini: false },
  } as unknown as Settings;
  vi.spyOn(settingsApi, "get").mockResolvedValue(settings);
  client.setQueryData(["settings"], settings);
  client.setQueryData(["providers", "claude"], {
    providers: { gateway, official },
    currentProviderId: "gateway",
  });
  client.setQueryData(["providers", "codex"], {
    providers: { relay: codexCard },
    currentProviderId: "relay",
  });
  client.setQueryData(["providers", "opencode"], {
    providers: {},
    currentProviderId: "",
  });
  const open = vi.fn(),
    close = vi.fn();
  render(
    <QueryClientProvider client={client}>
      <ExistingProviderPickerDialog
        app="claude"
        onOpenDraft={open}
        onClose={close}
      />
    </QueryClientProvider>,
  );
  return { open, close };
}

const appBar = () =>
  screen.getByRole("group", { name: "providerPreset.fromExistingAppsLabel" });

afterEach(() => vi.restoreAllMocks());

describe("ExistingProviderPickerDialog", () => {
  it("orders the app bar like the sidebar and starts on the current app", () => {
    setup();
    // 按钮里图标的 SVG 标题也算进 textContent，只比文字结尾
    const labels = Array.from(appBar().querySelectorAll("button")).map(
      (button) => button.textContent ?? "",
    );
    expect(labels[0]).toMatch(/Codex$/);
    expect(labels[1]).toMatch(/Claude Code$/);
    expect(labels.some((label) => label.endsWith("Gemini CLI"))).toBe(false);
    expect(labels).toHaveLength(order.length - 1);
    expect(
      screen.getByRole("button", { name: "Claude Code", pressed: true }),
    ).toBeInTheDocument();
  });

  it("converts a card of the current app the same way and hides login cards", async () => {
    const prepare = vi
      .spyOn(copyApi, "prepareProviderCopy")
      .mockResolvedValue(draft);
    const { open } = setup();
    expect(screen.queryByRole("button", { name: "Official Login" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Gateway" }));
    await waitFor(() => expect(open).toHaveBeenCalledWith(draft));
    expect(prepare).toHaveBeenCalledWith("claude", gateway, "claude");
  });

  it("converts a card of another app with the copy-to-app logic", async () => {
    const prepare = vi
      .spyOn(copyApi, "prepareProviderCopy")
      .mockResolvedValue(draft);
    const { open } = setup();
    fireEvent.click(screen.getByRole("button", { name: "Codex" }));
    fireEvent.click(await screen.findByRole("button", { name: "Relay" }));
    await waitFor(() => expect(open).toHaveBeenCalledWith(draft));
    expect(prepare).toHaveBeenCalledWith("codex", codexCard, "claude");
  });

  it("shows an empty state for an app without providers", async () => {
    setup();
    fireEvent.click(screen.getByRole("button", { name: "OpenCode" }));
    expect(
      await screen.findByText("providerPreset.fromExistingEmpty"),
    ).toBeInTheDocument();
  });
});
