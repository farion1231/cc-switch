import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { ClaudeSettingsIsolationSwitch } from "@/components/settings/ClaudeSettingsIsolationSwitch";

const { invoke, toastError } = vi.hoisted(() => ({
  invoke: vi.fn(),
  toastError: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@/lib/toast", () => ({ toast: { error: toastError } }));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

let isolated: boolean;
let refusal: Error | undefined;

async function renderSwitch() {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  render(
    <QueryClientProvider client={queryClient}>
      <ClaudeSettingsIsolationSwitch />
    </QueryClientProvider>,
  );
  await waitFor(() => expect(screen.getByRole("switch")).toBeEnabled());
  return screen.getByRole("switch");
}

describe("ClaudeSettingsIsolationSwitch", () => {
  beforeEach(() => {
    isolated = false;
    refusal = undefined;
    toastError.mockReset();
    invoke.mockReset();
    invoke.mockImplementation(
      async (command: string, args?: { enabled: boolean }) => {
        if (command === "get_claude_settings_isolation") return isolated;
        if (refusal) throw refusal;
        isolated = args!.enabled;
      },
    );
  });

  it("starts off and turns on", async () => {
    const isolationSwitch = await renderSwitch();
    expect(isolationSwitch).not.toBeChecked();
    fireEvent.click(isolationSwitch);
    await waitFor(() => expect(isolationSwitch).toBeChecked());
    expect(invoke).toHaveBeenCalledWith("set_claude_settings_isolation", {
      enabled: true,
    });
  });

  it("stays off and shows the reason when the change is refused", async () => {
    refusal = new Error("Direct mode only");
    const isolationSwitch = await renderSwitch();
    fireEvent.click(isolationSwitch);
    await waitFor(() =>
      expect(toastError).toHaveBeenCalledWith(
        "notifications.claudeSettingsIsolationFailed",
        { description: "Direct mode only" },
      ),
    );
    expect(isolationSwitch).not.toBeChecked();
  });
});
