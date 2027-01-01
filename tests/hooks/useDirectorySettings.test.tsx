import { renderHook, act, waitFor } from "@testing-library/react";
import { describe, it, expect, beforeEach, vi } from "vitest";
import { useDirectorySettings } from "@/hooks/useDirectorySettings";
import type { SettingsFormState } from "@/hooks/useSettingsForm";

const getAppConfigDirOverrideMock = vi.hoisted(() => vi.fn());
const getConfigDirMock = vi.hoisted(() => vi.fn());
const selectConfigDirectoryMock = vi.hoisted(() => vi.fn());
const setAppConfigDirOverrideMock = vi.hoisted(() => vi.fn());
const homeDirMock = vi.hoisted(() => vi.fn<() => Promise<string>>());
const joinMock = vi.hoisted(() =>
  vi.fn(async (...segments: string[]) => segments.join("/")),
);
const toastErrorMock = vi.hoisted(() => vi.fn());

vi.mock("@/lib/api", () => ({
  settingsApi: {
    getAppConfigDirOverride: getAppConfigDirOverrideMock,
    getConfigDir: getConfigDirMock,
    selectConfigDirectory: selectConfigDirectoryMock,
    setAppConfigDirOverride: setAppConfigDirOverrideMock,
  },
}));

vi.mock("@tauri-apps/api/path", () => ({
  homeDir: homeDirMock,
  join: joinMock,
}));

vi.mock("sonner", () => ({
  toast: {
    error: (...args: unknown[]) => toastErrorMock(...args),
  },
}));

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, options?: Record<string, unknown>) =>
      (options?.defaultValue as string) ?? key,
  }),
}));

const createSettings = (
  overrides: Partial<SettingsFormState> = {},
): SettingsFormState => ({
  showInTray: true,
  minimizeToTrayOnClose: true,
  enableClaudePluginIntegration: false,
  claudeConfigDir: "/claude/custom",
  codexConfigDir: "/codex/custom",
  grokConfigDir: "/grok/custom",
  language: "zh",
  ...overrides,
});

describe("useDirectorySettings", () => {
  const onUpdateSettings = vi.fn();

  beforeEach(() => {
    vi.clearAllMocks();

    homeDirMock.mockResolvedValue("/home/mock");
    joinMock.mockImplementation(async (...segments: string[]) =>
      segments.join("/"),
    );

    getAppConfigDirOverrideMock.mockResolvedValue(null);
    getConfigDirMock.mockImplementation(async (app: string) => {
      if (app === "claude") return "/remote/claude";
      if (app === "claude-desktop") return "/remote/claude-desktop";
      if (app === "codex") return "/remote/codex";
      if (app === "gemini") return "/remote/gemini";
      if (app === "grokbuild") return "/remote/grok";
      if (app === "opencode") return "/remote/opencode";
      if (app === "openclaw") return "/remote/openclaw";
      if (app === "pi") return "/remote/pi";
      if (app === "mcode") return "/remote/mcode";
      if (app === "kimi") return "/remote/kimi";
      if (app === "omp") return "/remote/omp";
      if (app === "dsh") return "/remote/dsh";
      if (app === "agy") return "/remote/agy";
      if (app === "copilot") return "/remote/copilot";
      if (app === "workbuddy") return "/remote/workbuddy";
      if (app === "codebuddy") return "/remote/codebuddy";
      if (app === "zcode") return "/remote/zcode";
      if (app === "qoder") return "/remote/qoder";
      if (app === "stepcode") return "/remote/stepcode";
      if (app === "commandcode") return "/remote/commandcode";
      return "/remote/hermes";
    });
    selectConfigDirectoryMock.mockReset();
  });

  it("initializes directories using overrides and remote defaults", async () => {
    getAppConfigDirOverrideMock.mockResolvedValue("  /override/app  ");

    const { result } = renderHook(() =>
      useDirectorySettings({ settings: createSettings(), onUpdateSettings }),
    );

    await waitFor(() => expect(result.current.isLoading).toBe(false));

    expect(result.current.appConfigDir).toBe("/override/app");
    expect(result.current.resolvedDirs).toEqual({
      appConfig: "/override/app",
      claude: "/remote/claude",
      "claude-desktop": "/remote/claude-desktop",
      codex: "/remote/codex",
      gemini: "/remote/gemini",
      grokbuild: "/remote/grok",
      opencode: "/remote/opencode",
      openclaw: "/remote/openclaw",
      hermes: "/remote/hermes",
      pi: "/remote/pi",
      mcode: "/remote/mcode",
      kimi: "/remote/kimi",
      omp: "/remote/omp",
      dsh: "/remote/dsh",
      agy: "/remote/agy",
      copilot: "/remote/copilot",
      workbuddy: "/remote/workbuddy",
      codebuddy: "/remote/codebuddy",
      zcode: "/remote/zcode",
      qoder: "/remote/qoder",
      stepcode: "/remote/stepcode",
      commandcode: "/remote/commandcode",
    });
  });

  it.each([
    ["claude", "claudeConfigDir"],
    ["claude-desktop", "claudeDesktopConfigDir"],
    ["codex", "codexConfigDir"],
    ["gemini", "geminiConfigDir"],
    ["grokbuild", "grokConfigDir"],
    ["opencode", "opencodeConfigDir"],
    ["openclaw", "openclawConfigDir"],
    ["hermes", "hermesConfigDir"],
    ["pi", "piConfigDir"],
    ["mcode", "mcodeConfigDir"],
    ["kimi", "kimiConfigDir"],
    ["dsh", "dshConfigDir"],
    ["agy", "agyConfigDir"],
    ["omp", "ompConfigDir"],
    ["copilot", "copilotConfigDir"],
    ["workbuddy", "workbuddyConfigDir"],
    ["codebuddy", "codebuddyConfigDir"],
    ["zcode", "zcodeConfigDir"],
    ["qoder", "qoderCnConfigDir"],
    ["stepcode", "stepcodeConfigDir"],
    ["commandcode", "commandcodeConfigDir"],
  ] as const)(
    "syncs the %s display when form drafts are discarded",
    async (app, field) => {
      const initialSettings = createSettings({ [field]: undefined });
      const { result, rerender } = renderHook(
        ({ settings }) => useDirectorySettings({ settings, onUpdateSettings }),
        { initialProps: { settings: initialSettings } },
      );
      await waitFor(() => expect(result.current.isLoading).toBe(false));
      const backendDirectory = result.current.resolvedDirs[app];
      rerender({
        settings: { ...initialSettings, skipClaudeOnboarding: true },
      });
      expect(result.current.resolvedDirs[app]).toBe(backendDirectory);

      act(() => result.current.updateAppConfigDir("/unsaved/app"));
      rerender({
        settings: { ...initialSettings, [field]: "/unsaved/config" },
      });
      expect(result.current.resolvedDirs[app]).toBe("/unsaved/config");

      rerender({ settings: initialSettings });
      await waitFor(() =>
        expect(result.current.resolvedDirs[app]).toBe(backendDirectory),
      );
      expect(result.current.appConfigDir).toBe("/unsaved/app");
      expect(result.current.resolvedDirs.appConfig).toBe("/unsaved/app");

      rerender({ settings: { ...initialSettings, [field]: "/saved/config" } });
      expect(result.current.resolvedDirs[app]).toBe("/saved/config");
    },
  );

  it.each(["edit", "reset", "resetAll"] as const)(
    "ignores an older backend resolution after a newer %s",
    async (action) => {
      const initialSettings = createSettings({ claudeConfigDir: undefined });
      const { result, rerender } = renderHook(
        ({ settings }) => useDirectorySettings({ settings, onUpdateSettings }),
        { initialProps: { settings: initialSettings } },
      );
      await waitFor(() => expect(result.current.isLoading).toBe(false));
      rerender({
        settings: { ...initialSettings, claudeConfigDir: "/discarded" },
      });
      let finishResolution!: (directory: string) => void;
      getConfigDirMock.mockImplementationOnce(
        () =>
          new Promise<string>((resolve) => {
            finishResolution = resolve;
          }),
      );
      rerender({ settings: initialSettings });

      if (action === "resetAll") {
        act(() =>
          result.current.resetAllDirectories({ claude: "/reset/claude" }),
        );
      } else {
        act(() => result.current.updateDirectory("claude", "/newer/draft"));
        rerender({
          settings: { ...initialSettings, claudeConfigDir: "/newer/draft" },
        });
        if (action === "reset") {
          await act(() => result.current.resetDirectory("claude"));
          rerender({ settings: initialSettings });
        }
      }
      await act(async () => finishResolution("/older/backend"));
      expect(result.current.resolvedDirs.claude).toBe(
        action === "edit"
          ? "/newer/draft"
          : action === "reset"
            ? "/home/mock/.claude"
            : "/reset/claude",
      );
    },
  );

  it("finishes a backend resolution across unrelated settings and directory edits", async () => {
    const initialSettings = createSettings({ claudeConfigDir: undefined });
    const { result, rerender } = renderHook(
      ({ settings }) => useDirectorySettings({ settings, onUpdateSettings }),
      { initialProps: { settings: initialSettings } },
    );
    await waitFor(() => expect(result.current.isLoading).toBe(false));
    rerender({
      settings: { ...initialSettings, claudeConfigDir: "/discarded" },
    });
    let finishResolution!: (directory: string) => void;
    getConfigDirMock.mockImplementationOnce(
      () =>
        new Promise<string>((resolve) => {
          finishResolution = resolve;
        }),
    );
    rerender({ settings: initialSettings });
    rerender({ settings: { ...initialSettings, skipClaudeOnboarding: true } });
    act(() => result.current.updateDirectory("codex", "/newer/codex"));
    rerender({
      settings: {
        ...initialSettings,
        skipClaudeOnboarding: true,
        codexConfigDir: "/newer/codex",
      },
    });
    await act(async () => finishResolution("/backend/default"));
    expect(result.current.resolvedDirs.claude).toBe("/backend/default");
    expect(result.current.resolvedDirs.codex).toBe("/newer/codex");
  });

  it("does not resolve a local reset against the persisted custom directory", async () => {
    const initialSettings = createSettings();
    const { result, rerender } = renderHook(
      ({ settings }) => useDirectorySettings({ settings, onUpdateSettings }),
      { initialProps: { settings: initialSettings } },
    );
    await waitFor(() => expect(result.current.isLoading).toBe(false));
    getConfigDirMock.mockClear();
    await act(() => result.current.resetDirectory("claude"));
    rerender({ settings: { ...initialSettings, claudeConfigDir: undefined } });
    expect(result.current.resolvedDirs.claude).toBe("/home/mock/.claude");
    expect(getConfigDirMock).not.toHaveBeenCalled();
  });

  it("updates claude directory when browsing succeeds", async () => {
    selectConfigDirectoryMock.mockResolvedValue("/picked/claude");

    const { result } = renderHook(() =>
      useDirectorySettings({
        settings: createSettings({ claudeConfigDir: undefined }),
        onUpdateSettings,
      }),
    );

    await waitFor(() => expect(result.current.isLoading).toBe(false));

    await act(async () => {
      await result.current.browseDirectory("claude");
    });

    expect(selectConfigDirectoryMock).toHaveBeenCalledWith("/remote/claude");
    expect(onUpdateSettings).toHaveBeenCalledWith({
      claudeConfigDir: "/picked/claude",
    });
    expect(result.current.resolvedDirs.claude).toBe("/picked/claude");
  });

  it("reports error when directory selection fails", async () => {
    selectConfigDirectoryMock.mockResolvedValue(null);

    const { result } = renderHook(() =>
      useDirectorySettings({ settings: createSettings(), onUpdateSettings }),
    );
    await waitFor(() => expect(result.current.isLoading).toBe(false));

    await act(async () => {
      await result.current.browseDirectory("codex");
    });

    expect(result.current.resolvedDirs.codex).toBe("/remote/codex");
    expect(onUpdateSettings).not.toHaveBeenCalledWith({
      codexConfigDir: expect.anything(),
    });
    expect(selectConfigDirectoryMock).toHaveBeenCalled();

    selectConfigDirectoryMock.mockRejectedValue(new Error("dialog failed"));
    toastErrorMock.mockClear();

    await act(async () => {
      await result.current.browseDirectory("codex");
    });

    expect(toastErrorMock).toHaveBeenCalled();
  });

  it("warns when directory selection promise rejects", async () => {
    selectConfigDirectoryMock.mockRejectedValue(new Error("dialog failed"));

    const { result } = renderHook(() =>
      useDirectorySettings({ settings: createSettings(), onUpdateSettings }),
    );
    await waitFor(() => expect(result.current.isLoading).toBe(false));

    await act(async () => {
      await result.current.browseDirectory("codex");
    });

    expect(toastErrorMock).toHaveBeenCalled();
    expect(onUpdateSettings).not.toHaveBeenCalledWith({
      codexConfigDir: expect.anything(),
    });
  });

  it("moves the saved baseline when a new app config dir is committed", async () => {
    getAppConfigDirOverrideMock.mockResolvedValue("/override/app");
    const { result } = renderHook(() =>
      useDirectorySettings({
        settings: createSettings(),
        onUpdateSettings: vi.fn(),
      }),
    );
    await waitFor(() =>
      expect(result.current.initialAppConfigDir).toBe("/override/app"),
    );

    act(() => result.current.commitAppConfigDir("/saved/app"));
    expect(result.current.initialAppConfigDir).toBe("/saved/app");

    // 重置回的也是新基准
    act(() => result.current.updateAppConfigDir("/typed/app"));
    act(() => result.current.resetAllDirectories());
    expect(result.current.appConfigDir).toBe("/saved/app");
  });

  it("updates app config directory via browseAppConfigDir", async () => {
    selectConfigDirectoryMock.mockResolvedValue("  /new/app  ");

    const { result } = renderHook(() =>
      useDirectorySettings({
        settings: createSettings(),
        onUpdateSettings,
      }),
    );
    await waitFor(() => expect(result.current.isLoading).toBe(false));

    await act(async () => {
      await result.current.browseAppConfigDir();
    });

    expect(result.current.appConfigDir).toBe("/new/app");
    expect(selectConfigDirectoryMock).toHaveBeenCalledWith(
      "/home/mock/.cc-switch",
    );
  });

  it.each([
    ["claude", "claudeConfigDir", "/home/mock/.claude"],
    [
      "claude-desktop",
      "claudeDesktopConfigDir",
      "/home/mock/.config/Claude-3p/configLibrary",
    ],
    ["codex", "codexConfigDir", "/home/mock/.codex"],
    ["gemini", "geminiConfigDir", "/home/mock/.gemini"],
    ["grokbuild", "grokConfigDir", "/home/mock/.grok"],
    ["opencode", "opencodeConfigDir", "/home/mock/.config/opencode"],
    ["openclaw", "openclawConfigDir", "/home/mock/.openclaw"],
    ["hermes", "hermesConfigDir", "/home/mock/.hermes"],
    ["pi", "piConfigDir", "/home/mock/.pi/agent"],
    ["mcode", "mcodeConfigDir", "/home/mock/.minimax"],
    ["kimi", "kimiConfigDir", "/home/mock/.kimi-code"],
    ["dsh", "dshConfigDir", "/home/mock/.dsh"],
    ["agy", "agyConfigDir", "/home/mock/.gemini"],
    ["omp", "ompConfigDir", "/home/mock/.omp/agent"],
    ["copilot", "copilotConfigDir", "/home/mock/.copilot"],
    ["workbuddy", "workbuddyConfigDir", "/home/mock/.workbuddy"],
    ["codebuddy", "codebuddyConfigDir", "/home/mock/.codebuddy"],
    ["zcode", "zcodeConfigDir", "/home/mock/.zcode"],
    ["qoder", "qoderCnConfigDir", "/home/mock/.qoder-cn"],
    ["stepcode", "stepcodeConfigDir", "/home/mock/.stepcode"],
    ["commandcode", "commandcodeConfigDir", "/home/mock/.commandcode"],
  ] as const)(
    "resets the %s directory to its default under home",
    async (app, field, expected) => {
      const { result } = renderHook(() =>
        useDirectorySettings({
          settings: createSettings({ [field]: "/custom/dir" }),
          onUpdateSettings,
        }),
      );
      await waitFor(() => expect(result.current.isLoading).toBe(false));

      await act(async () => {
        await result.current.resetDirectory(app);
      });

      expect(onUpdateSettings).toHaveBeenCalledWith({ [field]: undefined });
      expect(result.current.resolvedDirs[app]).toBe(expected);
    },
  );

  it("isolates Qoder overrides per edition across edition switches and resets", async () => {
    getConfigDirMock.mockImplementation(async (app: string) => {
      if (app === "qoder") return "/remote/qoder-global";
      return `/remote/${app}`;
    });
    const initialSettings = createSettings({
      qoderEdition: "global",
      qoderConfigDir: "/custom/qoder-global",
      qoderCnConfigDir: undefined,
    });
    const { result, rerender } = renderHook(
      ({ settings }) => useDirectorySettings({ settings, onUpdateSettings }),
      { initialProps: { settings: initialSettings } },
    );
    await waitFor(() => expect(result.current.isLoading).toBe(false));
    expect(result.current.resolvedDirs.qoder).toBe("/remote/qoder-global");

    getConfigDirMock.mockImplementation(async (app: string) => {
      if (app === "qoder") return "/remote/qoder-cn";
      return `/remote/${app}`;
    });
    rerender({
      settings: { ...initialSettings, qoderEdition: "cn" },
    });
    await waitFor(() =>
      expect(result.current.resolvedDirs.qoder).toBe("/remote/qoder-cn"),
    );

    act(() => {
      result.current.updateDirectory("qoder", "/custom/qoder-cn");
    });
    expect(onUpdateSettings).toHaveBeenCalledWith({
      qoderCnConfigDir: "/custom/qoder-cn",
    });

    rerender({
      settings: {
        ...initialSettings,
        qoderEdition: "global",
        qoderConfigDir: "/custom/qoder-global",
        qoderCnConfigDir: "/custom/qoder-cn",
      },
    });
    await waitFor(() =>
      expect(result.current.resolvedDirs.qoder).toBe("/custom/qoder-global"),
    );

    await act(async () => {
      await result.current.resetDirectory("qoder");
    });
    expect(onUpdateSettings).toHaveBeenCalledWith({
      qoderConfigDir: undefined,
    });
    expect(result.current.resolvedDirs.qoder).toBe("/home/mock/.qoder");
  });

  it.each(["edition", "language"] as const)(
    "resolves the selected Qoder directory before a %s change is saved",
    async (change) => {
      // The backend still has the international edition selected while save_settings
      // is pending. Only an explicit edition can resolve the new directory.
      getConfigDirMock.mockImplementation(
        async (app: string, edition?: "global" | "cn") =>
          app === "qoder"
            ? edition === "cn"
              ? "/native/qoder-cn"
              : "/native/qoder-global"
            : `/remote/${app}`,
      );
      const initial = createSettings({
        language: "en",
        qoderEdition: change === "edition" ? "global" : undefined,
      });
      const { result, rerender } = renderHook(
        ({ settings }) => useDirectorySettings({ settings, onUpdateSettings }),
        { initialProps: { settings: initial } },
      );
      await waitFor(() => expect(result.current.isLoading).toBe(false));
      expect(result.current.resolvedDirs.qoder).toBe("/native/qoder-global");

      rerender({
        settings: {
          ...initial,
          ...(change === "edition"
            ? { qoderEdition: "cn" as const }
            : { language: "zh" as const }),
        },
      });
      await waitFor(() =>
        expect(result.current.resolvedDirs.qoder).toBe("/native/qoder-cn"),
      );
      await act(async () => result.current.browseDirectory("qoder"));
      expect(selectConfigDirectoryMock).toHaveBeenCalledWith(
        "/native/qoder-cn",
      );
    },
  );

  it("edits and resets only the selected Qoder edition and rejects stale directory reads", async () => {
    const initial = createSettings({
      qoderEdition: "global",
      qoderConfigDir: "/custom/global",
      qoderCnConfigDir: "/custom/cn",
    });
    const { result, rerender } = renderHook(
      ({ settings }) => useDirectorySettings({ settings, onUpdateSettings }),
      { initialProps: { settings: initial } },
    );
    await waitFor(() => expect(result.current.isLoading).toBe(false));
    rerender({ settings: { ...initial, qoderEdition: "cn" } });
    await waitFor(() =>
      expect(result.current.resolvedDirs.qoder).toBe("/custom/cn"),
    );
    act(() => result.current.updateDirectory("qoder", "/edited/cn"));
    expect(onUpdateSettings).toHaveBeenLastCalledWith({
      qoderCnConfigDir: "/edited/cn",
    });
    await act(async () => result.current.resetDirectory("qoder"));
    expect(onUpdateSettings).toHaveBeenLastCalledWith({
      qoderCnConfigDir: undefined,
    });
    expect(result.current.resolvedDirs.qoder).toBe("/home/mock/.qoder-cn");
    rerender({ settings: initial });
    await waitFor(() =>
      expect(result.current.resolvedDirs.qoder).toBe("/custom/global"),
    );

    let resolveCn!: (path: string) => void;
    getConfigDirMock.mockImplementationOnce(
      () =>
        new Promise<string>((resolve) => {
          resolveCn = resolve;
        }),
    );
    rerender({
      settings: { ...initial, qoderEdition: "cn", qoderCnConfigDir: undefined },
    });
    await waitFor(() =>
      expect(getConfigDirMock).toHaveBeenLastCalledWith("qoder", "cn"),
    );
    rerender({ settings: initial });
    await waitFor(() =>
      expect(result.current.resolvedDirs.qoder).toBe("/custom/global"),
    );
    await act(async () => resolveCn("/env/cn"));
    expect(result.current.resolvedDirs.qoder).toBe("/custom/global");
  });

  it("isolates WorkBuddy overrides per edition across edition switches, resets, and stale reads", async () => {
    getConfigDirMock.mockImplementation(
      async (
        app: string,
        _qoderEdition?: "global" | "cn",
        wbEdition?: "global" | "cn",
      ) =>
        app === "workbuddy"
          ? wbEdition === "global"
            ? "/native/workbuddy-ai"
            : "/native/workbuddy"
          : `/remote/${app}`,
    );
    const initial = createSettings({
      workbuddyEdition: "cn",
      workbuddyConfigDir: "/custom/wb-cn",
      workbuddyAiConfigDir: "/custom/wb-ai",
    });
    const { result, rerender } = renderHook(
      ({ settings }) => useDirectorySettings({ settings, onUpdateSettings }),
      { initialProps: { settings: initial } },
    );
    await waitFor(() => expect(result.current.isLoading).toBe(false));
    rerender({ settings: { ...initial, workbuddyEdition: "global" } });
    await waitFor(() =>
      expect(result.current.resolvedDirs.workbuddy).toBe("/custom/wb-ai"),
    );
    act(() => result.current.updateDirectory("workbuddy", "/edited/wb-ai"));
    expect(onUpdateSettings).toHaveBeenLastCalledWith({
      workbuddyAiConfigDir: "/edited/wb-ai",
    });
    await act(async () => result.current.resetDirectory("workbuddy"));
    expect(onUpdateSettings).toHaveBeenLastCalledWith({
      workbuddyAiConfigDir: undefined,
    });
    expect(result.current.resolvedDirs.workbuddy).toBe(
      "/home/mock/.workbuddy-ai",
    );
    rerender({ settings: initial });
    await waitFor(() =>
      expect(result.current.resolvedDirs.workbuddy).toBe("/custom/wb-cn"),
    );

    let resolveAi!: (path: string) => void;
    getConfigDirMock.mockImplementationOnce(
      () =>
        new Promise<string>((resolve) => {
          resolveAi = resolve;
        }),
    );
    rerender({
      settings: {
        ...initial,
        workbuddyEdition: "global",
        workbuddyAiConfigDir: undefined,
      },
    });
    await waitFor(() =>
      expect(getConfigDirMock).toHaveBeenLastCalledWith(
        "workbuddy",
        undefined,
        "global",
      ),
    );
    rerender({ settings: initial });
    await waitFor(() =>
      expect(result.current.resolvedDirs.workbuddy).toBe("/custom/wb-cn"),
    );
    await act(async () => resolveAi("/env/wb-ai"));
    expect(result.current.resolvedDirs.workbuddy).toBe("/custom/wb-cn");
  });

  it("resets the app config directory to its default under home", async () => {
    const { result } = renderHook(() =>
      useDirectorySettings({ settings: createSettings(), onUpdateSettings }),
    );
    await waitFor(() => expect(result.current.isLoading).toBe(false));

    await act(async () => {
      await result.current.resetAppConfigDir();
    });

    expect(result.current.resolvedDirs.appConfig).toBe("/home/mock/.cc-switch");
  });

  it("updates openclaw directory when browsing succeeds", async () => {
    selectConfigDirectoryMock.mockResolvedValue("/picked/openclaw");

    const { result } = renderHook(() =>
      useDirectorySettings({
        settings: createSettings({ openclawConfigDir: undefined }),
        onUpdateSettings,
      }),
    );

    await waitFor(() => expect(result.current.isLoading).toBe(false));

    await act(async () => {
      await result.current.browseDirectory("openclaw");
    });

    expect(selectConfigDirectoryMock).toHaveBeenCalledWith("/remote/openclaw");
    expect(onUpdateSettings).toHaveBeenCalledWith({
      openclawConfigDir: "/picked/openclaw",
    });
    expect(result.current.resolvedDirs.openclaw).toBe("/picked/openclaw");
  });

  it("resetAllDirectories applies provided resolved values", async () => {
    const { result } = renderHook(() =>
      useDirectorySettings({ settings: createSettings(), onUpdateSettings }),
    );
    await waitFor(() => expect(result.current.isLoading).toBe(false));

    act(() => {
      result.current.resetAllDirectories({
        claude: "/server/claude",
        codex: "/server/codex",
        gemini: "/server/gemini",
        grokbuild: "/server/grok",
        opencode: "/server/opencode",
        openclaw: "/server/openclaw",
      });
    });

    expect(result.current.resolvedDirs.claude).toBe("/server/claude");
    expect(result.current.resolvedDirs.codex).toBe("/server/codex");
    expect(result.current.resolvedDirs.gemini).toBe("/server/gemini");
    expect(result.current.resolvedDirs.grokbuild).toBe("/server/grok");
    expect(result.current.resolvedDirs.opencode).toBe("/server/opencode");
    expect(result.current.resolvedDirs.openclaw).toBe("/server/openclaw");
  });

  it("skips all path and directory IPCs when disabled and avoids path join calls when enabled", async () => {
    const disabled = renderHook(() =>
      useDirectorySettings({
        settings: createSettings(),
        onUpdateSettings,
        enabled: false,
      }),
    );
    await waitFor(() => expect(disabled.result.current.isLoading).toBe(false));
    expect(homeDirMock).not.toHaveBeenCalled();
    expect(joinMock).not.toHaveBeenCalled();
    expect(getConfigDirMock).not.toHaveBeenCalled();
    expect(getAppConfigDirOverrideMock).not.toHaveBeenCalled();

    const enabled = renderHook(() =>
      useDirectorySettings({
        settings: createSettings(),
        onUpdateSettings,
        enabled: true,
      }),
    );
    await waitFor(() => expect(enabled.result.current.isLoading).toBe(false));
    expect(homeDirMock).toHaveBeenCalledTimes(1);
    expect(joinMock).not.toHaveBeenCalled();
    expect(getAppConfigDirOverrideMock).toHaveBeenCalledTimes(1);
  });
});
