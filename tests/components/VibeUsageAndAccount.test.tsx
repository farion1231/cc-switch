import {
  act,
  render,
  fireEvent,
  screen,
  waitFor,
} from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, expect, it, vi } from "vitest";
import { invalidateVibeDirectoryCaches, vibeKeys } from "@/hooks/useVibe";
import { VibeAccountSection } from "@/components/settings/auth/VibeAccountSection";
import { getUsageProviderLabel } from "@/components/usage/providerLabel";
import { usageKeys } from "@/lib/query/usage";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key, i18n: { language: "en" } }),
}));

beforeEach(() => {
  invoke.mockReset();
  localStorage.clear();
});

it("only checks the official credential source or opens the wizard on request", async () => {
  const client = new QueryClient();
  invoke.mockResolvedValue({
    credentialSource: "os_keyring",
    supportsBrowserSignIn: true,
  });
  render(
    <QueryClientProvider client={client}>
      <VibeAccountSection />
    </QueryClientProvider>,
  );
  expect(invoke).not.toHaveBeenCalled();
  fireEvent.click(
    screen.getByRole("button", { name: "vibe.support.checkAuth" }),
  );
  expect(await screen.findByText(/vibe.support.os_keyring/)).toBeVisible();
  expect(screen.getByText(/vibe.support.browserAvailable/)).toBeVisible();
  expect(invoke).toHaveBeenCalledWith("get_vibe_account_status");
  fireEvent.click(screen.getByText("vibe.support.setup"));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("open_vibe_setup"));
});

it("keeps the login launch pending and reports its failure across a status check", async () => {
  let failLaunch!: (error: Error) => void;
  const launch = new Promise<void>((_, reject) => {
    failLaunch = reject;
  });
  invoke.mockReturnValueOnce(launch).mockResolvedValueOnce({
    credentialSource: null,
    supportsBrowserSignIn: true,
  });
  render(
    <QueryClientProvider client={new QueryClient()}>
      <VibeAccountSection />
    </QueryClientProvider>,
  );
  const setup = screen.getByRole("button", { name: "vibe.support.setup" });
  fireEvent.click(setup);
  await waitFor(() => expect(setup).toBeDisabled());
  fireEvent.click(
    screen.getByRole("button", { name: "vibe.support.checkAuth" }),
  );
  await screen.findByText(/browserAvailable/);
  expect(setup).toBeDisabled();
  failLaunch(new Error("Launch failed"));
  expect(await screen.findByRole("alert")).toHaveTextContent("Launch failed");
  expect(setup).toBeEnabled();
});

it("clears an opt-in account observation and invalidates usage queries when the directory changes", async () => {
  const client = new QueryClient();
  const invalidateSpy = vi.spyOn(client, "invalidateQueries");
  invoke
    .mockResolvedValueOnce({
      credentialSource: "os_keyring",
      supportsBrowserSignIn: true,
    })
    .mockResolvedValueOnce({
      credentialSource: null,
      supportsBrowserSignIn: false,
    });
  render(
    <QueryClientProvider client={client}>
      <VibeAccountSection />
    </QueryClientProvider>,
  );
  fireEvent.click(
    screen.getByRole("button", { name: "vibe.support.checkAuth" }),
  );
  await screen.findByText(/browserAvailable/);
  await act(() => invalidateVibeDirectoryCaches(client));
  expect(client.getQueryData(vibeKeys.officialAccount)).toBeUndefined();
  expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: usageKeys.all });
  await waitFor(() => expect(screen.queryByText(/os_keyring/)).toBeNull());
  expect(invoke).toHaveBeenCalledTimes(1);
  fireEvent.click(
    screen.getByRole("button", { name: "vibe.support.checkAuth" }),
  );
  expect(await screen.findByText(/browserUnavailable/)).toBeVisible();
});

it.each([
  ["vibe.support.checkAuth", "get_vibe_account_status"],
  ["vibe.support.setup", "open_vibe_setup"],
])(
  "retries the selected native operation after %s fails",
  async (label, command) => {
    const client = new QueryClient();
    invoke.mockRejectedValueOnce("Vibe unavailable").mockResolvedValue({
      credentialSource: null,
      supportsBrowserSignIn: false,
    });
    render(
      <QueryClientProvider client={client}>
        <VibeAccountSection />
      </QueryClientProvider>,
    );
    fireEvent.click(screen.getByRole("button", { name: label }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Vibe unavailable",
    );
    fireEvent.click(screen.getByRole("button", { name: "authCenter.retry" }));
    await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
    expect(invoke.mock.calls.map(([name]) => name)).toEqual([command, command]);
  },
);

it("formats the Mistral Vibe session fallback provider label cleanly", () => {
  const t = vi.fn((key: string, opts?: Record<string, unknown>) =>
    opts?.app ? `${key}:${String(opts.app)}` : key,
  );
  const res = getUsageProviderLabel("Mistral Vibe (Session)", t as never);
  expect(res.label).toBe("usage.sessionProvider.label:Mistral Vibe");
  expect(res.shortLabel).toBe("usage.sessionProvider.short");
  expect(res.hint).toBe("usage.sessionProvider.hint");
});
