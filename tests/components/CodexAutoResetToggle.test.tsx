import { QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { CodexAutoResetToggle } from "@/components/settings/auth/CodexAutoResetToggle";
import { subscriptionApi } from "@/lib/api/subscription";
import { createTestQueryClient } from "../utils/testQueryClient";

const settings = vi.hoisted(() => ({ officialQuotaManualOnly: false }));
vi.mock("@/lib/query/settings", () => ({
  useSettingsQuery: () => ({ data: settings }),
}));

function mount(ids: string[], manualOnly = false) {
  settings.officialQuotaManualOnly = manualOnly;
  vi.spyOn(subscriptionApi, "getCodexAutoReset").mockImplementation(
    async () => [...ids],
  );
  const save = vi
    .spyOn(subscriptionApi, "setCodexAutoReset")
    .mockImplementation(async (id, enabled) => {
      if (enabled) ids.push(id);
      else ids.splice(ids.indexOf(id), 1);
    });
  render(
    <QueryClientProvider client={createTestQueryClient()}>
      <CodexAutoResetToggle accountId="a" login="one" />
      <CodexAutoResetToggle accountId="b" login="two" />
    </QueryClientProvider>,
  );
  return save;
}

describe("Codex reset credits", () => {
  it("defaults off and enables just the selected account", async () => {
    const save = mount([]);
    const one = screen.getByRole("switch", { name: /one$/ });
    await waitFor(() => expect(one).toBeEnabled());
    expect(one).not.toBeChecked();
    await userEvent.click(one);
    await waitFor(() => expect(one).toBeChecked());
    expect(save).toHaveBeenCalledWith("a", true);
    expect(screen.getByRole("switch", { name: /two$/ })).not.toBeChecked();
  });

  it("allows opting out while automatic quota checks are paused", async () => {
    const save = mount(["b"], true);
    const two = screen.getByRole("switch", { name: /two$/ });
    await waitFor(() => expect(two).toBeChecked());
    expect(screen.getByRole("switch", { name: /one$/ })).toBeDisabled();
    await userEvent.click(two);
    await waitFor(() => expect(two).not.toBeChecked());
    expect(save).toHaveBeenCalledWith("b", false);
  });
});
