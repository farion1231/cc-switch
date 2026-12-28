import type { ReactNode } from "react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { DragEndEvent } from "@dnd-kit/core";
import {
  AuthSectionsControl,
  type AuthSectionsControlProps,
} from "@/components/settings/auth/AuthSectionsControl";
import {
  reorderAuthSections,
  resolveAuthSections,
  toggleAuthSectionHidden,
} from "@/components/settings/auth/authSectionOrder";
import { APP_IDS } from "@/config/appSpecs";
import type { Settings } from "@/types";

const mocks = vi.hoisted(() => ({
  getSettings: vi.fn(),
  saveSettings: vi.fn(),
  toastError: vi.fn(),
  lastOnDragEnd: null as ((event: DragEndEvent) => void) | null,
}));

vi.mock("@dnd-kit/core", async () => {
  const actual =
    await vi.importActual<typeof import("@dnd-kit/core")>("@dnd-kit/core");
  return {
    ...actual,
    DndContext: ({
      children,
      onDragEnd,
    }: {
      children: ReactNode;
      onDragEnd?: (event: DragEndEvent) => void;
    }) => {
      mocks.lastOnDragEnd = onDragEnd ?? null;
      return <>{children}</>;
    },
  };
});

vi.mock("@/lib/api", () => ({
  settingsApi: {
    get: (...args: unknown[]) => mocks.getSettings(...args),
    save: (...args: unknown[]) => mocks.saveSettings(...args),
  },
}));

vi.mock("@/lib/api/settings", () => ({
  settingsApi: {
    get: (...args: unknown[]) => mocks.getSettings(...args),
    save: (...args: unknown[]) => mocks.saveSettings(...args),
  },
}));

vi.mock("@/lib/toast", () => ({
  toast: {
    error: (...args: unknown[]) => mocks.toastError(...args),
  },
}));

vi.mock("@/lib/authBinding", () => ({
  canSwitchAgyAccount: () => true,
}));

function onlyVisibleApps(
  ...shown: (typeof APP_IDS)[number][]
): Settings["visibleApps"] {
  const shownSet = new Set(shown);
  return Object.fromEntries(
    APP_IDS.map((app) => [app, shownSet.has(app)]),
  ) as Settings["visibleApps"];
}

function renderControl(
  initialSettings: Settings,
  props: AuthSectionsControlProps = {},
) {
  let persistedSettings: Settings = { ...initialSettings };
  const queryClient = new QueryClient({
    defaultOptions: {
      queries: { retry: false },
    },
  });
  queryClient.setQueryData(["settings"], persistedSettings);
  mocks.getSettings.mockImplementation(async () => persistedSettings);
  mocks.saveSettings.mockImplementation(async (next: Settings) => {
    persistedSettings = { ...next };
  });

  const utils = render(
    <QueryClientProvider client={queryClient}>
      <AuthSectionsControl {...props} />
    </QueryClientProvider>,
  );

  return { ...utils, queryClient };
}

describe("authSectionOrder helpers", () => {
  it("toggles section visibility and omits empty hidden list", () => {
    expect(toggleAuthSectionHidden(undefined, "github_copilot", false)).toEqual(
      ["github_copilot"],
    );
    expect(
      toggleAuthSectionHidden(
        ["github_copilot", "unknown"],
        "xai_oauth",
        false,
      ),
    ).toEqual(["github_copilot", "xai_oauth"]);
    expect(
      toggleAuthSectionHidden(["github_copilot"], "github_copilot", true),
    ).toBeUndefined();
  });

  it("reorders sections while preserving unavailable saved IDs in their slots", () => {
    expect(
      reorderAuthSections(
        ["claude_official", "github_copilot", "codex_oauth"],
        "codex_oauth",
        "claude_official",
        ["kimi_oauth", "unknown_id"],
      ),
    ).toEqual([
      "kimi_oauth",
      "codex_oauth",
      "claude_official",
      "github_copilot",
    ]);

    expect(
      reorderAuthSections(
        ["claude_official", "codex_oauth"],
        "claude_official",
        "claude_official",
      ),
    ).toBeNull();

    expect(
      reorderAuthSections(
        ["claude_official", "codex_oauth"],
        "kimi_oauth",
        "claude_official",
      ),
    ).toBeNull();
  });

  it("keeps an unavailable section in its saved slot across off -> reorder -> on", () => {
    // 1. Kimi is dragged to the top while Claude, ChatGPT and Kimi are enabled.
    const initial = resolveAuthSections({
      visibleApps: onlyVisibleApps("claude", "codex", "kimi"),
    }).orderedEligible.map((s) => s.target);
    const afterDragKimiTop = reorderAuthSections(
      initial,
      "kimi_oauth",
      initial[0],
    );
    expect(afterDragKimiTop?.[0]).toBe("kimi_oauth");

    // 2. Turn Kimi off on the Apps page, then swap Claude and ChatGPT.
    const withoutKimi = resolveAuthSections({
      visibleApps: onlyVisibleApps("claude", "codex"),
      authSectionOrder: afterDragKimiTop ?? undefined,
    }).orderedEligible.map((s) => s.target);
    expect(withoutKimi).not.toContain("kimi_oauth");

    const afterSwap = reorderAuthSections(
      withoutKimi,
      "codex_oauth",
      "claude_official",
      afterDragKimiTop ?? undefined,
    );
    expect(afterSwap).not.toBeNull();

    // 3. Turn Kimi back on: Kimi stays at the top instead of moving to the end.
    const restored = resolveAuthSections({
      visibleApps: onlyVisibleApps("claude", "codex", "kimi"),
      authSectionOrder: afterSwap ?? undefined,
    }).orderedEligible.map((s) => s.target);
    expect(restored[0]).toBe("kimi_oauth");
    expect(restored.indexOf("codex_oauth")).toBeLessThan(
      restored.indexOf("claude_official"),
    );
  });

  it("drops sections whose apps are all disabled, even with a saved order", () => {
    const { orderedEligible, visibleSections } = resolveAuthSections({
      managedApps: ["kimi"],
      authSectionOrder: ["qoder_oauth", "kimi_oauth", "claude_official"],
    });
    expect(orderedEligible.map((s) => s.target)).toEqual(["kimi_oauth"]);
    expect(visibleSections).toEqual(orderedEligible);
  });

  it("resolves orderedEligible and visibleSections consistently", () => {
    const { orderedEligible, visibleSections } = resolveAuthSections({
      visibleApps: onlyVisibleApps("claude", "codex"),
      authSectionOrder: ["codex_oauth", "claude_official"],
      hiddenAuthSections: ["github_copilot"],
    });
    expect(orderedEligible.map((s) => s.target)).toEqual([
      "codex_oauth",
      "claude_official",
      "github_copilot",
      "xai_oauth",
    ]);
    expect(visibleSections.map((s) => s.target)).toEqual([
      "codex_oauth",
      "claude_official",
      "xai_oauth",
    ]);
  });
});

describe("AuthSectionsControl", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.lastOnDragEnd = null;
  });

  it("renders nothing when no auth sections are eligible", () => {
    const { container } = renderControl({
      visibleApps: onlyVisibleApps(),
    } as Settings);
    expect(container.firstChild).toBeNull();
  });

  it("toggles a section off and saves hiddenAuthSections", async () => {
    const { queryClient } = renderControl({
      visibleApps: onlyVisibleApps("claude", "codex", "agy"),
    } as Settings);

    fireEvent.click(screen.getByRole("button", { name: /Customize/i }));
    const copilotSwitch = screen.getByRole("switch", {
      name: "Show GitHub Copilot",
    });
    expect(copilotSwitch).toHaveAttribute("aria-checked", "true");

    fireEvent.click(copilotSwitch);

    await waitFor(() => {
      expect(mocks.saveSettings).toHaveBeenCalledWith(
        expect.objectContaining({
          hiddenAuthSections: ["github_copilot"],
        }),
      );
    });
    expect(
      queryClient.getQueryData<Settings>(["settings"])?.hiddenAuthSections,
    ).toEqual(["github_copilot"]);
    expect(screen.getByText("4/5")).toBeInTheDocument();
  });

  it("reorders sections via drag-and-drop and supports Reset", async () => {
    const settings = {
      visibleApps: onlyVisibleApps("claude", "codex", "agy"),
    } as Settings;
    renderControl(settings);

    fireEvent.click(screen.getByRole("button", { name: /Customize/i }));
    expect(mocks.lastOnDragEnd).toBeTypeOf("function");

    act(() => {
      mocks.lastOnDragEnd?.({
        active: { id: "agy_oauth" },
        over: { id: "claude_official" },
      } as DragEndEvent);
    });

    await waitFor(() => {
      expect(mocks.saveSettings).toHaveBeenCalledWith(
        expect.objectContaining({
          authSectionOrder: [
            "agy_oauth",
            "claude_official",
            "github_copilot",
            "codex_oauth",
            "xai_oauth",
          ],
        }),
      );
    });

    const resetBtn = await screen.findByRole("button", { name: /Reset/i });
    fireEvent.click(resetBtn);

    await waitFor(() => {
      expect(mocks.saveSettings).toHaveBeenLastCalledWith(
        expect.objectContaining({
          hiddenAuthSections: undefined,
          authSectionOrder: undefined,
        }),
      );
    });
  });

  it("rolls back optimistic cache and toasts on save failure", async () => {
    const initial = {
      visibleApps: onlyVisibleApps("claude", "codex"),
    } as Settings;
    const { queryClient } = renderControl(initial);
    mocks.saveSettings.mockRejectedValueOnce(new Error("disk full"));

    fireEvent.click(screen.getByRole("button", { name: /Customize/i }));
    fireEvent.click(
      screen.getByRole("switch", { name: "Show GitHub Copilot" }),
    );

    await waitFor(() => {
      expect(mocks.toastError).toHaveBeenCalled();
    });
    expect(
      queryClient.getQueryData<Settings>(["settings"])?.hiddenAuthSections,
    ).toBeUndefined();
  });

  it("keeps optimistic state and persists all rapid consecutive toggles", async () => {
    const { queryClient } = renderControl({
      visibleApps: onlyVisibleApps("claude", "codex", "agy"),
    } as Settings);

    let persisted: Settings = {
      visibleApps: onlyVisibleApps("claude", "codex", "agy"),
    } as Settings;
    mocks.getSettings.mockImplementation(async () => persisted);

    const deferredSaves: Array<{
      next: Settings;
      resolve: () => void;
    }> = [];
    mocks.saveSettings.mockImplementation(
      (next: Settings) =>
        new Promise<void>((resolve) => {
          deferredSaves.push({
            next,
            resolve: () => {
              persisted = next;
              resolve();
            },
          });
        }),
    );

    fireEvent.click(screen.getByRole("button", { name: /Customize/i }));

    fireEvent.click(
      screen.getByRole("switch", { name: "Show GitHub Copilot" }),
    );
    fireEvent.click(screen.getByRole("switch", { name: "Show ChatGPT" }));
    fireEvent.click(screen.getByRole("switch", { name: "Show xAI" }));

    expect(
      queryClient.getQueryData<Settings>(["settings"])?.hiddenAuthSections,
    ).toEqual(["github_copilot", "codex_oauth", "xai_oauth"]);

    await waitFor(() => {
      expect(deferredSaves).toHaveLength(1);
    });
    expect(deferredSaves[0].next.hiddenAuthSections).toEqual([
      "github_copilot",
    ]);

    await act(async () => {
      deferredSaves[0].resolve();
    });

    // Intermediate completion must NOT revert queued toggles in cache
    expect(
      queryClient.getQueryData<Settings>(["settings"])?.hiddenAuthSections,
    ).toEqual(["github_copilot", "codex_oauth", "xai_oauth"]);

    await waitFor(() => {
      expect(deferredSaves).toHaveLength(2);
    });
    expect(deferredSaves[1].next.hiddenAuthSections).toEqual([
      "github_copilot",
      "codex_oauth",
    ]);

    await act(async () => {
      deferredSaves[1].resolve();
    });

    await waitFor(() => {
      expect(deferredSaves).toHaveLength(3);
    });
    expect(deferredSaves[2].next.hiddenAuthSections).toEqual([
      "github_copilot",
      "codex_oauth",
      "xai_oauth",
    ]);

    await act(async () => {
      deferredSaves[2].resolve();
    });

    await waitFor(() => {
      expect(mocks.saveSettings).toHaveBeenCalledTimes(3);
    });
    expect(persisted.hiddenAuthSections).toEqual([
      "github_copilot",
      "codex_oauth",
      "xai_oauth",
    ]);
    await waitFor(() => {
      expect(
        queryClient.getQueryData<Settings>(["settings"])?.hiddenAuthSections,
      ).toEqual(["github_copilot", "codex_oauth", "xai_oauth"]);
    });
  });

  it("does not resurrect a failed earlier toggle when a queued toggle saves", async () => {
    const { queryClient } = renderControl({
      visibleApps: onlyVisibleApps("claude", "codex"),
    } as Settings);

    let rejectFirst!: (err: Error) => void;
    let resolveSecond!: () => void;
    let persisted: Settings = {
      visibleApps: onlyVisibleApps("claude", "codex"),
    } as Settings;

    mocks.getSettings.mockImplementation(async () => persisted);
    mocks.saveSettings
      .mockImplementationOnce(
        () =>
          new Promise<void>((_resolve, reject) => {
            rejectFirst = reject;
          }),
      )
      .mockImplementationOnce(
        (next: Settings) =>
          new Promise<void>((resolve) => {
            persisted = next;
            resolveSecond = resolve;
          }),
      );

    fireEvent.click(screen.getByRole("button", { name: /Customize/i }));
    fireEvent.click(
      screen.getByRole("switch", { name: "Show GitHub Copilot" }),
    );
    fireEvent.click(screen.getByRole("switch", { name: "Show ChatGPT" }));

    await waitFor(() => {
      expect(mocks.saveSettings).toHaveBeenCalledTimes(1);
    });

    await act(async () => {
      rejectFirst(new Error("first failed"));
    });

    await waitFor(() => {
      expect(mocks.toastError).toHaveBeenCalledTimes(1);
      expect(mocks.saveSettings).toHaveBeenCalledTimes(2);
    });

    // Second save must read disk state (where copilot was NOT saved) and only hide codex_oauth
    expect(mocks.saveSettings).toHaveBeenLastCalledWith(
      expect.objectContaining({
        hiddenAuthSections: ["codex_oauth"],
      }),
    );

    await act(async () => {
      resolveSecond();
    });

    await waitFor(() => {
      expect(
        queryClient.getQueryData<Settings>(["settings"])?.hiddenAuthSections,
      ).toEqual(["codex_oauth"]);
    });
  });

  it("notifies onHideSection only when hiding a section", async () => {
    const onHideSection = vi.fn();
    renderControl(
      {
        visibleApps: onlyVisibleApps("claude", "codex"),
        hiddenAuthSections: ["codex_oauth"],
      } as Settings,
      { onHideSection },
    );

    fireEvent.click(screen.getByRole("button", { name: /Customize/i }));

    fireEvent.click(
      screen.getByRole("switch", { name: "Show GitHub Copilot" }),
    );
    expect(onHideSection).toHaveBeenCalledTimes(1);
    expect(onHideSection).toHaveBeenCalledWith("github_copilot");

    fireEvent.click(screen.getByRole("switch", { name: "Show ChatGPT" }));
    expect(onHideSection).toHaveBeenCalledTimes(1);
  });

  it("uses WorkBuddy AI / WorkBuddy edition display name", () => {
    const { unmount } = renderControl({
      visibleApps: onlyVisibleApps("workbuddy"),
      workbuddyEdition: "global",
    } as Settings);
    fireEvent.click(screen.getByRole("button", { name: /Customize/i }));
    expect(
      screen.getByRole("switch", { name: "Show WorkBuddy AI" }),
    ).toBeInTheDocument();
    unmount();

    renderControl({
      visibleApps: onlyVisibleApps("workbuddy"),
      workbuddyEdition: "cn",
    } as Settings);
    fireEvent.click(screen.getByRole("button", { name: /Customize/i }));
    expect(
      screen.getByRole("switch", { name: "Show WorkBuddy" }),
    ).toBeInTheDocument();
  });
});
