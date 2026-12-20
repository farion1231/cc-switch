import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@/components/shell/AppGlyph", () => ({ AppGlyph: () => null }));
vi.mock("@/lib/toast", () => ({ toast: { error: vi.fn() } }));

it("launches by stable id and unlinks without deleting the profile", async () => {
  const userAgent = vi
    .spyOn(navigator, "userAgent", "get")
    .mockReturnValue("Windows");
  try {
    const { ProfileConfig, ProfileLinks } = await import(
      "@/components/DesktopProfiles"
    );
    const profile = {
      id: "stable",
      name: "Research",
      root: "C:/Profiles/Research",
    };
    vi.mocked(invoke).mockImplementation(async (cmd) =>
      cmd === "desktop_profiles" ? [profile] : undefined,
    );
    render(
      <QueryClientProvider client={new QueryClient()}>
        <ProfileConfig />
        <ProfileLinks collapsed={false} />
      </QueryClientProvider>,
    );
    fireEvent.click(await screen.findByRole("button", { name: "Research" }));
    expect(invoke).toHaveBeenCalledWith("launch_desktop_profile", {
      id: "stable",
    });
    fireEvent.click(screen.getByRole("button", { name: /Manage|Gestionar/ }));
    fireEvent.click(screen.getByRole("button", { name: /Unlink|Desvincular/ }));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("save_desktop_profile", {
        ...profile,
        remove: true,
      }),
    );
  } finally {
    userAgent.mockRestore();
  }
});
