import { renderHook, act } from "@testing-library/react";
import { describe, it, expect, beforeEach, vi } from "vitest";
import { useSettings } from "@/hooks/useSettings";
import type { Settings } from "@/types";

const mutateAsyncMock = vi.fn();
const useSettingsQueryMock = vi.fn();
const setAppConfigDirOverrideMock = vi.fn();
const setAutoLaunchMock = vi.fn();
const applyClaudePluginConfigMock = vi.fn();
const applyClaudeOnboardingSkipMock = vi.fn();
const clearClaudeOnboardingSkipMock = vi.fn();
const syncCurrentProvidersLiveMock = vi.fn();
const updateTrayMenuMock = vi.fn();
const getCurrentMock = vi.fn();
const getAllMock = vi.fn();
const getQueryDataMock = vi.fn();
const invalidateQueriesMock = vi.fn(async (_arg?: unknown) => {});
const invalidatePiDirectoryCachesMock = vi.fn();
const toastErrorMock = vi.fn();
const toastSuccessMock = vi.fn();

let settingsFormMock: any;
let directorySettingsMock: any;
let metadataMock: any;
let serverSettings: Settings;

vi.mock("sonner", () => ({
  toast: {
    error: (...args: unknown[]) => toastErrorMock(...args),
    success: (...args: unknown[]) => toastSuccessMock(...args),
  },
}));

vi.mock("@/hooks/useSettingsForm", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/hooks/useSettingsForm")>()),
  useSettingsForm: () => settingsFormMock,
}));

vi.mock("@/hooks/useDirectorySettings", () => ({
  useDirectorySettings: () => directorySettingsMock,
}));

vi.mock("@/hooks/useSettingsMetadata", () => ({
  useSettingsMetadata: () => metadataMock,
}));

vi.mock("@/lib/query", () => ({
  invalidatePiDirectoryCaches: (...args: unknown[]) =>
    invalidatePiDirectoryCachesMock(...args),
  useSettingsQuery: (...args: unknown[]) => useSettingsQueryMock(...args),
  useSaveSettingsMutation: () => ({
    mutateAsync: mutateAsyncMock,
    isPending: false,
  }),
}));

vi.mock("@tanstack/react-query", async () => {
  const actual = await vi.importActual<typeof import("@tanstack/react-query")>(
    "@tanstack/react-query",
  );
  return {
    ...actual,
    useQueryClient: () => ({
      getQueryData: (...args: unknown[]) => getQueryDataMock(...args),
      invalidateQueries: (arg: unknown) => invalidateQueriesMock(arg),
    }),
  };
});

vi.mock("@/lib/api", () => ({
  settingsApi: {
    setAppConfigDirOverride: (...args: unknown[]) =>
      setAppConfigDirOverrideMock(...args),
    setAutoLaunch: (...args: unknown[]) => setAutoLaunchMock(...args),
    applyClaudePluginConfig: (...args: unknown[]) =>
      applyClaudePluginConfigMock(...args),
    applyClaudeOnboardingSkip: (...args: unknown[]) =>
      applyClaudeOnboardingSkipMock(...args),
    clearClaudeOnboardingSkip: (...args: unknown[]) =>
      clearClaudeOnboardingSkipMock(...args),
    syncCurrentProvidersLive: (...args: unknown[]) =>
      syncCurrentProvidersLiveMock(...args),
  },
  providersApi: {
    updateTrayMenu: (...args: unknown[]) => updateTrayMenuMock(...args),
    getCurrent: (...args: unknown[]) => getCurrentMock(...args),
    getAll: (...args: unknown[]) => getAllMock(...args),
  },
}));

const createSettingsFormMock = (overrides: Record<string, unknown> = {}) => ({
  settings: {
    showInTray: true,
    minimizeToTrayOnClose: true,
    enableClaudePluginIntegration: false,
    skipClaudeOnboarding: true,
    claudeConfigDir: "/claude",
    codexConfigDir: "/codex",
    geminiConfigDir: "/gemini",
    opencodeConfigDir: "/opencode",
    openclawConfigDir: "/openclaw",
    hermesConfigDir: "/hermes",
    piConfigDir: "/pi",
    language: "zh",
  },
  isLoading: false,
  initialLanguage: "zh",
  readPersistedLanguage: vi.fn(() => "zh"),
  updateSettings: vi.fn(),
  resetSettings: vi.fn(),
  syncLanguage: vi.fn(),
  ...overrides,
});

const createDirectorySettingsMock = (
  overrides: Record<string, unknown> = {},
) => ({
  appConfigDir: undefined,
  resolvedDirs: {
    appConfig: "/home/mock/.cc-switch",
    claude: "/default/claude",
    codex: "/default/codex",
    gemini: "/default/gemini",
    opencode: "/default/opencode",
    openclaw: "/default/openclaw",
    hermes: "/default/hermes",
    pi: "/default/pi",
  },
  isLoading: false,
  initialAppConfigDir: undefined,
  commitAppConfigDir: vi.fn(),
  updateDirectory: vi.fn(),
  updateAppConfigDir: vi.fn(),
  browseDirectory: vi.fn(),
  browseAppConfigDir: vi.fn(),
  resetDirectory: vi.fn(),
  resetAppConfigDir: vi.fn(),
  resetAllDirectories: vi.fn(),
  ...overrides,
});

const createMetadataMock = (overrides: Record<string, unknown> = {}) => ({
  isPortable: false,
  requiresRestart: false,
  isLoading: false,
  acknowledgeRestart: vi.fn(),
  setRequiresRestart: vi.fn(),
  ...overrides,
});

describe("useSettings hook", () => {
  beforeEach(() => {
    mutateAsyncMock.mockReset();
    useSettingsQueryMock.mockReset();
    setAppConfigDirOverrideMock.mockReset();
    setAutoLaunchMock.mockReset();
    applyClaudePluginConfigMock.mockReset();
    applyClaudeOnboardingSkipMock.mockReset();
    clearClaudeOnboardingSkipMock.mockReset();
    syncCurrentProvidersLiveMock.mockReset();
    invalidatePiDirectoryCachesMock.mockReset();
    getCurrentMock.mockReset();
    getAllMock.mockReset();
    getQueryDataMock.mockReset();
    toastErrorMock.mockReset();
    toastSuccessMock.mockReset();
    window.localStorage.clear();

    serverSettings = {
      showInTray: true,
      minimizeToTrayOnClose: true,
      enableClaudePluginIntegration: false,
      skipClaudeOnboarding: true,
      claudeConfigDir: "/server/claude",
      codexConfigDir: "/server/codex",
      geminiConfigDir: "/server/gemini",
      opencodeConfigDir: "/server/opencode",
      openclawConfigDir: "/server/openclaw",
      hermesConfigDir: "/server/hermes",
      piConfigDir: "/server/pi",
      language: "zh",
    };

    useSettingsQueryMock.mockReturnValue({
      data: serverSettings,
      isLoading: false,
    });

    settingsFormMock = createSettingsFormMock({
      settings: {
        ...serverSettings,
        language: "zh",
      },
    });
    directorySettingsMock = createDirectorySettingsMock();
    metadataMock = createMetadataMock();

    mutateAsyncMock.mockResolvedValue(true);
    setAppConfigDirOverrideMock.mockResolvedValue(true);
    setAutoLaunchMock.mockResolvedValue(true);
    applyClaudePluginConfigMock.mockResolvedValue(true);
    applyClaudeOnboardingSkipMock.mockResolvedValue(true);
    clearClaudeOnboardingSkipMock.mockResolvedValue(true);
    syncCurrentProvidersLiveMock.mockResolvedValue({ ok: true });
    getCurrentMock.mockResolvedValue(null);
    getAllMock.mockResolvedValue({});
    // 默认将 queryClient 缓存对齐到 serverSettings，既有断言的 "prev === data" 语义保持不变
    getQueryDataMock.mockImplementation(() => serverSettings);
  });

  it("auto-saves and applies Claude onboarding skip when toggled on", async () => {
    serverSettings = {
      ...serverSettings,
      skipClaudeOnboarding: false,
    };
    useSettingsQueryMock.mockReturnValue({
      data: serverSettings,
      isLoading: false,
    });

    settingsFormMock = createSettingsFormMock({
      settings: {
        ...serverSettings,
        language: "zh",
        skipClaudeOnboarding: false,
      },
    });

    const { result } = renderHook(() => useSettings());

    await act(async () => {
      await result.current.autoSaveSettings({ skipClaudeOnboarding: true });
    });

    expect(applyClaudeOnboardingSkipMock).toHaveBeenCalledTimes(1);
    expect(toastErrorMock).not.toHaveBeenCalled();
  });

  it("auto-saves and clears Claude onboarding skip when toggled off", async () => {
    serverSettings = {
      ...serverSettings,
      skipClaudeOnboarding: true,
    };
    useSettingsQueryMock.mockReturnValue({
      data: serverSettings,
      isLoading: false,
    });

    settingsFormMock = createSettingsFormMock({
      settings: {
        ...serverSettings,
        language: "zh",
        skipClaudeOnboarding: true,
      },
    });

    const { result } = renderHook(() => useSettings());

    await act(async () => {
      await result.current.autoSaveSettings({ skipClaudeOnboarding: false });
    });

    expect(clearClaudeOnboardingSkipMock).toHaveBeenCalledTimes(1);
    expect(toastErrorMock).not.toHaveBeenCalled();
  });

  it("saves settings and flags restart when app config directory changes", async () => {
    serverSettings = {
      ...serverSettings,
      enableClaudePluginIntegration: false,
      claudeConfigDir: "/server/claude",
      codexConfigDir: undefined,
      geminiConfigDir: "/server/gemini",
      opencodeConfigDir: "/server/opencode",
      openclawConfigDir: "/server/openclaw",
      language: "en",
    };
    useSettingsQueryMock.mockReturnValue({
      data: serverSettings,
      isLoading: false,
    });

    settingsFormMock = createSettingsFormMock({
      settings: {
        ...serverSettings,
        claudeConfigDir: "  /custom/claude  ",
        codexConfigDir: "   ",
        openclawConfigDir: "  /custom/openclaw  ",
        language: "en",
        enableClaudePluginIntegration: true, // 状态从 false 变为 true
      },
      initialLanguage: "en",
    });

    directorySettingsMock = createDirectorySettingsMock({
      appConfigDir: "  /override/app  ",
      initialAppConfigDir: "/previous/app",
    });

    const { result } = renderHook(() => useSettings());

    let saveResult: { requiresRestart: boolean } | null = null;
    await act(async () => {
      saveResult = await result.current.saveSettings();
    });

    expect(saveResult).toEqual({ requiresRestart: true });
    // 存完把基准值换成刚存的，保存按钮和下一次「需要重启」只跟新改动走
    expect(directorySettingsMock.commitAppConfigDir).toHaveBeenCalledWith(
      "/override/app",
    );
    expect(mutateAsyncMock).toHaveBeenCalledTimes(1);
    const payload = mutateAsyncMock.mock.calls[0][0] as Settings;
    expect(payload.claudeConfigDir).toBe("/custom/claude");
    expect(payload.codexConfigDir).toBeUndefined();
    expect(payload.openclawConfigDir).toBe("/custom/openclaw");
    expect(payload.language).toBe("en");
    expect(setAppConfigDirOverrideMock).toHaveBeenCalledWith("/override/app");
    // 状态改变，应该调用 API
    expect(applyClaudePluginConfigMock).toHaveBeenCalledWith({
      official: false,
    });
    expect(metadataMock.setRequiresRestart).toHaveBeenCalledWith(true);
    expect(window.localStorage.getItem("language")).toBe("en");
    expect(toastErrorMock).not.toHaveBeenCalled();
    // 插件同步已包含 syncCurrentProvidersLiveSafe，目录变更不再重复调用
    expect(syncCurrentProvidersLiveMock).toHaveBeenCalledTimes(1);
  });

  it("saves settings without restart when directory unchanged", async () => {
    // 确保服务器和本地状态一致，不触发 API 调用
    serverSettings = {
      ...serverSettings,
      enableClaudePluginIntegration: false,
      launchOnStartup: false,
    };
    useSettingsQueryMock.mockReturnValue({
      data: serverSettings,
      isLoading: false,
    });

    settingsFormMock = createSettingsFormMock({
      settings: {
        ...serverSettings,
        enableClaudePluginIntegration: false, // 状态未变
        launchOnStartup: false, // 状态未变
        language: "zh",
      },
      initialLanguage: "zh",
    });

    directorySettingsMock = createDirectorySettingsMock({
      appConfigDir: undefined,
      initialAppConfigDir: undefined,
    });

    const { result } = renderHook(() => useSettings());

    let saveResult: { requiresRestart: boolean } | null = null;
    await act(async () => {
      saveResult = await result.current.saveSettings();
    });

    expect(saveResult).toEqual({ requiresRestart: false });
    expect(setAppConfigDirOverrideMock).toHaveBeenCalledWith(null);
    // 状态未改变，不应调用 API
    expect(applyClaudePluginConfigMock).not.toHaveBeenCalled();
    expect(metadataMock.setRequiresRestart).toHaveBeenCalledWith(false);
    // 目录未变化，不应触发同步
    expect(syncCurrentProvidersLiveMock).not.toHaveBeenCalled();
  });

  it.each([
    ["claudeConfigDir", 1],
    ["claudeDesktopConfigDir", 1],
    ["codexConfigDir", 1],
    ["geminiConfigDir", 1],
    ["grokConfigDir", 1],
    ["opencodeConfigDir", 1],
    ["openclawConfigDir", 1],
    ["hermesConfigDir", 1],
    ["piConfigDir", 0],
    ["mcodeConfigDir", 0],
    ["kimiConfigDir", 0],
    ["dshConfigDir", 0],
    ["agyConfigDir", 1],
    ["ompConfigDir", 0],
    ["copilotConfigDir", 0],
    ["workbuddyConfigDir", 0],
    ["workbuddyAiConfigDir", 0],
    ["codebuddyConfigDir", 0],
    ["zcodeConfigDir", 1],
    ["qoderConfigDir", 0],
    ["qoderCnConfigDir", 0],
    ["stepcodeConfigDir", 0],
  ] as const)(
    "saves a changed %s and projects providers %i time(s)",
    async (field, syncCalls) => {
      settingsFormMock = createSettingsFormMock({
        settings: { ...serverSettings, [field]: "  /custom/dir  " },
      });

      const { result } = renderHook(() => useSettings());

      await act(async () => {
        await result.current.saveSettings(undefined, { silent: true });
      });

      const payload = mutateAsyncMock.mock.calls[0][0] as Settings;
      expect(payload[field]).toBe("/custom/dir");
      expect(syncCurrentProvidersLiveMock).toHaveBeenCalledTimes(syncCalls);
    },
  );

  it("invalidates app-specific query caches when newly added directories change", async () => {
    invalidateQueriesMock.mockClear();
    settingsFormMock = createSettingsFormMock({
      settings: {
        ...serverSettings,
        claudeDesktopConfigDir: "/custom/desktop",
        mcodeConfigDir: "/custom/mcode",
        kimiConfigDir: "/custom/kimi",
        agyConfigDir: "/custom/agy",
        grokConfigDir: "/custom/grok",
        copilotConfigDir: "/custom/copilot",
        workbuddyConfigDir: "/custom/workbuddy",
        codebuddyConfigDir: "/custom/codebuddy",
        qoderConfigDir: "/custom/qoder",
        stepcodeConfigDir: "/custom/stepcode",
      },
    });

    const { result } = renderHook(() => useSettings());

    await act(async () => {
      await result.current.saveSettings(undefined, { silent: true });
    });

    const invalidatedKeys = invalidateQueriesMock.mock.calls.map(
      ([arg]) => (arg as { queryKey: unknown[] }).queryKey,
    );
    expect(invalidatedKeys).toEqual(
      expect.arrayContaining([
        ["providers", "claude-desktop"],
        ["claudeDesktopStatus"],
        ["providers", "mcode"],
        ["plugins", "mcode", "installed"],
        ["providers", "kimi"],
        ["providers", "agy"],
        ["plugins", "agy", "installed"],
        ["agy-desktop-status"],
        ["grokbuild-desktop-status"],
        ["providers", "copilot"],
        ["copilot", "cli-signed-in-account"],
        ["providers", "workbuddy"],
        ["workbuddy", "modelOwners"],
        ["config-status", "workbuddy"],
        ["managed-auth-status", "workbuddy_account"],
        ["workbuddy-account-live"],
        ["workbuddy-account-quota"],
        ["prompts"],
        ["providers", "codebuddy"],
        ["providers", "qoder"],
        ["qoder"],
        ["managed-auth-status", "stepcode_oauth"],
        ["stepcodeAccountLive"],
        ["config-status", "stepcode"],
        ["skills", "installed"],
        ["sessions"],
      ]),
    );
    expect(invalidatePiDirectoryCachesMock).toHaveBeenCalledWith(
      expect.anything(),
      "stepcode",
    );
  });

  it("invalidates Qoder caches when qoderCnConfigDir changes", async () => {
    invalidateQueriesMock.mockClear();
    settingsFormMock = createSettingsFormMock({
      settings: {
        ...serverSettings,
        qoderCnConfigDir: "/custom/qoder-cn",
      },
    });

    const { result } = renderHook(() => useSettings());

    await act(async () => {
      await result.current.saveSettings(undefined, { silent: true });
    });

    const invalidatedKeys = invalidateQueriesMock.mock.calls.map(
      ([arg]) => (arg as { queryKey: unknown[] }).queryKey,
    );
    expect(invalidatedKeys).toEqual(
      expect.arrayContaining([
        ["providers", "qoder"],
        ["qoder"],
        ["skills", "installed"],
        ["sessions"],
      ]),
    );
  });

  it("invalidates WorkBuddy caches when workbuddyAiConfigDir changes", async () => {
    invalidateQueriesMock.mockClear();
    settingsFormMock = createSettingsFormMock({
      settings: {
        ...serverSettings,
        workbuddyAiConfigDir: "/custom/workbuddy-ai",
      },
    });

    const { result } = renderHook(() => useSettings());

    await act(async () => {
      await result.current.saveSettings(undefined, { silent: true });
    });

    const invalidatedKeys = invalidateQueriesMock.mock.calls.map(
      ([arg]) => (arg as { queryKey: unknown[] }).queryKey,
    );
    expect(invalidatedKeys).toEqual(
      expect.arrayContaining([
        ["providers", "workbuddy"],
        ["workbuddy", "modelOwners"],
        ["config-status", "workbuddy"],
        ["managed-auth-status", "workbuddy_account"],
        ["workbuddy-account-live"],
        ["workbuddy-account-quota"],
        ["prompts"],
        ["skills", "installed"],
        ["sessions"],
      ]),
    );
  });

  it("sanitizes the Pi directory without projecting providers", async () => {
    settingsFormMock = createSettingsFormMock({
      settings: {
        ...serverSettings,
        piConfigDir: "  /custom/pi  ",
      },
    });

    const { result } = renderHook(() => useSettings());

    await act(async () => {
      await result.current.saveSettings(undefined, { silent: true });
    });

    const payload = mutateAsyncMock.mock.calls[0][0] as Settings;
    expect(payload.piConfigDir).toBe("/custom/pi");
    expect(syncCurrentProvidersLiveMock).not.toHaveBeenCalled();
    expect(invalidatePiDirectoryCachesMock).toHaveBeenCalledTimes(1);
  });

  it("auto-saves the persisted directory, not an unsaved draft", async () => {
    // Directory rows only commit on the explicit Save button. An unrelated
    // auto-save (a General tab toggle) must not smuggle the half-typed path in.
    serverSettings = {
      ...serverSettings,
      ompConfigDir: "/server/omp",
      hermesConfigDir: "/server/hermes",
    };
    useSettingsQueryMock.mockReturnValue({
      data: serverSettings,
      isLoading: false,
    });
    settingsFormMock = createSettingsFormMock({
      settings: {
        ...serverSettings,
        ompConfigDir: "/draft/omp",
        hermesConfigDir: "/draft/hermes",
      },
    });

    const { result } = renderHook(() => useSettings());

    await act(async () => {
      await result.current.autoSaveSettings({ launchOnStartup: true });
    });

    const payload = mutateAsyncMock.mock.calls[0][0] as Settings;
    expect(payload.ompConfigDir).toBe("/server/omp");
    expect(payload.hermesConfigDir).toBe("/server/hermes");
  });

  it("shows toast when Claude plugin sync fails but continues flow", async () => {
    // 设置服务器状态为 false,本地状态为 true,触发状态变化
    serverSettings = {
      ...serverSettings,
      enableClaudePluginIntegration: false,
    };
    useSettingsQueryMock.mockReturnValue({
      data: serverSettings,
      isLoading: false,
    });

    settingsFormMock = createSettingsFormMock({
      settings: {
        ...serverSettings,
        enableClaudePluginIntegration: true, // 状态改变
        language: "zh",
      },
    });
    directorySettingsMock = createDirectorySettingsMock({
      appConfigDir: "/override/app",
      initialAppConfigDir: "/prior/app",
    });

    applyClaudePluginConfigMock.mockRejectedValueOnce(new Error("sync failed"));

    const { result } = renderHook(() => useSettings());

    await act(async () => {
      await result.current.saveSettings();
    });

    expect(toastErrorMock).toHaveBeenCalled();
    const message = toastErrorMock.mock.calls.at(-1)?.[0] as string;
    expect(message).toContain("同步 Claude 插件失败");
    expect(metadataMock.setRequiresRestart).toHaveBeenCalledWith(true);
  });

  it("detects plugin toggle via live cache even when closure data is stale", async () => {
    // 模拟快速连切后的 race：useSettingsQueryMock 的 data 滞后停留在 false（closure 未更新），
    // 但 queryClient 缓存（getQueryData）实时值已为 true（上次持久化到 enabled），
    // form 里用户想切回 false。旧实现会因 data === form 而跳过副作用；新实现应读 prev=true 并执行。
    serverSettings = {
      ...serverSettings,
      enableClaudePluginIntegration: false,
    };
    useSettingsQueryMock.mockReturnValue({
      data: serverSettings,
      isLoading: false,
    });

    settingsFormMock = createSettingsFormMock({
      settings: {
        ...serverSettings,
        enableClaudePluginIntegration: false,
        language: "zh",
      },
    });
    directorySettingsMock = createDirectorySettingsMock();

    // 缓存里的"真实上次值"是 true（enabled），与 closure data(false) 有时序差
    getQueryDataMock.mockImplementation(() => ({
      ...serverSettings,
      enableClaudePluginIntegration: true,
    }));

    const { result } = renderHook(() => useSettings());

    await act(async () => {
      await result.current.saveSettings(undefined, { silent: true });
    });

    // 修复生效：读的是缓存实时值 true，payload=false，差异触发 clear_claude_config
    expect(applyClaudePluginConfigMock).toHaveBeenCalledWith({
      official: true,
    });
    expect(syncCurrentProvidersLiveMock).toHaveBeenCalled();
  });

  it("resets form, language and directories using server data", () => {
    serverSettings = {
      ...serverSettings,
      claudeConfigDir: "  /server/claude  ",
      codexConfigDir: "   ",
      language: "zh",
    };
    useSettingsQueryMock.mockReturnValue({
      data: serverSettings,
      isLoading: false,
    });

    settingsFormMock = createSettingsFormMock({
      settings: {
        ...serverSettings,
        language: "zh",
      },
      initialLanguage: "zh",
    });
    directorySettingsMock = createDirectorySettingsMock();

    const { result } = renderHook(() => useSettings());

    act(() => {
      result.current.resetSettings();
    });

    expect(settingsFormMock.resetSettings).toHaveBeenCalledWith(serverSettings);
    expect(settingsFormMock.syncLanguage).toHaveBeenCalledWith(
      settingsFormMock.initialLanguage,
    );
    expect(directorySettingsMock.resetAllDirectories).toHaveBeenCalledWith({
      claude: "/server/claude",
      codex: undefined,
      gemini: "/server/gemini",
      grokbuild: undefined,
      opencode: "/server/opencode",
      openclaw: "/server/openclaw",
      hermes: "/server/hermes",
      pi: "/server/pi",
    });
    expect(metadataMock.setRequiresRestart).toHaveBeenCalledWith(false);
  });

  it("returns null immediately when settings state is missing", async () => {
    settingsFormMock = createSettingsFormMock({
      settings: null,
    });

    const { result } = renderHook(() => useSettings());

    let resultValue: { requiresRestart: boolean } | null = null;
    await act(async () => {
      resultValue = await result.current.saveSettings();
    });

    expect(resultValue).toBeNull();
    expect(mutateAsyncMock).not.toHaveBeenCalled();
    expect(setAppConfigDirOverrideMock).not.toHaveBeenCalled();
  });

  it("throws when save mutation rejects and keeps restart flag untouched", async () => {
    settingsFormMock = createSettingsFormMock();
    directorySettingsMock = createDirectorySettingsMock({
      appConfigDir: "/override/app",
      initialAppConfigDir: "/override/app",
    });
    const rejection = new Error("save failed");
    mutateAsyncMock.mockRejectedValueOnce(rejection);

    const { result } = renderHook(() => useSettings());

    await expect(
      act(async () => {
        await result.current.saveSettings();
      }),
    ).rejects.toThrow("save failed");

    expect(setAppConfigDirOverrideMock).not.toHaveBeenCalled();
    expect(metadataMock.setRequiresRestart).not.toHaveBeenCalledWith(true);
  });

  it("accumulates same-frame autoSaveSettings calls without reverting earlier toggles", async () => {
    serverSettings = {
      ...serverSettings,
      launchOnStartup: false,
      showInTray: true,
    };
    useSettingsQueryMock.mockReturnValue({
      data: serverSettings,
      isLoading: false,
    });
    settingsFormMock = createSettingsFormMock({
      settings: {
        ...serverSettings,
        language: "zh",
      },
    });

    let resolveFirstSave!: () => void;
    mutateAsyncMock.mockImplementationOnce(
      () =>
        new Promise<boolean>((resolve) => {
          resolveFirstSave = () => resolve(true);
        }),
    );

    const { result } = renderHook(() => useSettings());

    await act(async () => {
      const first = result.current.autoSaveSettings({ launchOnStartup: true });
      const second = result.current.autoSaveSettings({ showInTray: false });

      // 第一次保存还在途，第二次应排队等待，不会并发乱序写盘
      await Promise.resolve();
      expect(mutateAsyncMock).toHaveBeenCalledTimes(1);

      resolveFirstSave();
      await Promise.all([first, second]);
    });

    expect(mutateAsyncMock).toHaveBeenCalledTimes(2);
    const firstPayload = mutateAsyncMock.mock.calls[0][0] as Settings;
    const secondPayload = mutateAsyncMock.mock.calls[1][0] as Settings;
    expect(firstPayload.launchOnStartup).toBe(true);
    expect(firstPayload.showInTray).toBe(true);
    expect(secondPayload.launchOnStartup).toBe(true);
    expect(secondPayload.showInTray).toBe(false);
    // 开机自启只在第一次真正变化时调用，第二次不应按旧快照重复调用
    expect(setAutoLaunchMock).toHaveBeenCalledTimes(1);
    expect(setAutoLaunchMock).toHaveBeenCalledWith(true);
  });

  it("compares auto-launch and onboarding side effects against the latest auto-saved state", async () => {
    serverSettings = {
      ...serverSettings,
      launchOnStartup: false,
      skipClaudeOnboarding: false,
    };
    useSettingsQueryMock.mockReturnValue({
      data: serverSettings,
      isLoading: false,
    });
    settingsFormMock = createSettingsFormMock({
      settings: {
        ...serverSettings,
        language: "zh",
      },
    });

    const { result } = renderHook(() => useSettings());

    await act(async () => {
      await Promise.all([
        result.current.autoSaveSettings({ launchOnStartup: true }),
        result.current.autoSaveSettings({ launchOnStartup: false }),
        result.current.autoSaveSettings({ skipClaudeOnboarding: true }),
        result.current.autoSaveSettings({ skipClaudeOnboarding: false }),
      ]);
    });

    expect(setAutoLaunchMock).toHaveBeenNthCalledWith(1, true);
    expect(setAutoLaunchMock).toHaveBeenNthCalledWith(2, false);
    expect(applyClaudeOnboardingSkipMock).toHaveBeenCalledTimes(1);
    expect(clearClaudeOnboardingSkipMock).toHaveBeenCalledTimes(1);
  });

  it("does not leak a failed queued auto-save into subsequent saves", async () => {
    serverSettings = {
      ...serverSettings,
      launchOnStartup: false,
      showInTray: true,
    };
    useSettingsQueryMock.mockReturnValue({
      data: serverSettings,
      isLoading: false,
    });
    settingsFormMock = createSettingsFormMock({
      settings: {
        ...serverSettings,
        language: "zh",
      },
    });

    mutateAsyncMock
      .mockRejectedValueOnce(new Error("disk full"))
      .mockResolvedValueOnce(true);

    const { result } = renderHook(() => useSettings());

    let firstError: unknown;
    await act(async () => {
      const first = result.current
        .autoSaveSettings({ launchOnStartup: true })
        .catch((error) => {
          firstError = error;
        });
      const second = result.current.autoSaveSettings({ showInTray: false });
      await Promise.all([first, second]);
    });

    expect(firstError).toBeInstanceOf(Error);
    expect(mutateAsyncMock).toHaveBeenCalledTimes(2);
    const secondPayload = mutateAsyncMock.mock.calls[1][0] as Settings;
    expect(secondPayload.launchOnStartup).toBe(false);
    expect(secondPayload.showInTray).toBe(false);
    expect(setAutoLaunchMock).not.toHaveBeenCalled();
  });

  it("does not save an optimistic value after a failed save crosses a render", async () => {
    serverSettings = {
      ...serverSettings,
      launchOnStartup: false,
      showInTray: true,
    };
    useSettingsQueryMock.mockReturnValue({
      data: serverSettings,
      isLoading: false,
    });

    let formSettings = { ...serverSettings, language: "zh" };
    settingsFormMock = createSettingsFormMock({
      settings: formSettings,
      updateSettings: (updates: Partial<typeof formSettings>) => {
        formSettings = { ...formSettings, ...updates };
        settingsFormMock.settings = formSettings;
      },
    });

    let rejectFirstSave!: (error: Error) => void;
    mutateAsyncMock.mockImplementationOnce(
      () =>
        new Promise<boolean>((_resolve, reject) => {
          rejectFirstSave = reject;
        }),
    );

    const { result, rerender } = renderHook(() => useSettings());
    let firstSave!: Promise<unknown>;
    act(() => {
      result.current.updateSettings({ launchOnStartup: true });
      firstSave = result.current
        .autoSaveSettings({ launchOnStartup: true })
        .catch(() => {
          // Match SettingsPage's optimistic rollback without forcing a render
          // before the next queued save starts.
          result.current.updateSettings({ launchOnStartup: false });
        });
    });

    await act(async () => {
      await Promise.resolve();
    });
    rerender();

    let secondSave!: Promise<unknown>;
    act(() => {
      result.current.updateSettings({ showInTray: false });
      secondSave = result.current.autoSaveSettings({ showInTray: false });
    });
    rerender();

    await act(async () => {
      rejectFirstSave(new Error("disk full"));
      await Promise.all([firstSave, secondSave]);
    });

    const secondPayload = mutateAsyncMock.mock.calls[1][0] as Settings;
    expect(secondPayload.launchOnStartup).toBe(false);
    expect(secondPayload.showInTray).toBe(false);
    expect(setAutoLaunchMock).not.toHaveBeenCalled();
  });

  it("uses refreshed settings as the autosave baseline before the form rerenders", async () => {
    serverSettings = {
      ...serverSettings,
      skillStorageLocation: "cc_switch",
      skillSyncMethod: "auto",
    };
    useSettingsQueryMock.mockReturnValue({
      data: serverSettings,
      isLoading: false,
    });
    getQueryDataMock.mockReturnValue(serverSettings);
    const staleFormSettings = { ...serverSettings, language: "zh" };
    settingsFormMock = createSettingsFormMock({
      settings: staleFormSettings,
    });

    const { result, rerender } = renderHook(() => useSettings());

    // Simulate a successful Skills migration updating the settings cache while
    // the form still holds the pre-migration snapshot.
    serverSettings = {
      ...serverSettings,
      skillStorageLocation: "unified",
    };
    useSettingsQueryMock.mockReturnValue({
      data: serverSettings,
      isLoading: false,
    });
    getQueryDataMock.mockReturnValue(serverSettings);
    rerender();

    await act(async () => {
      await result.current.autoSaveSettings({ skillSyncMethod: "copy" });
    });

    const payload = mutateAsyncMock.mock.calls[0][0] as Settings;
    expect(payload.skillStorageLocation).toBe("unified");
    expect(payload.skillSyncMethod).toBe("copy");
  });

  it("rolls back launchOnStartup when enabling auto-launch fails on autosave", async () => {
    serverSettings = { ...serverSettings, launchOnStartup: false };
    useSettingsQueryMock.mockReturnValue({
      data: serverSettings,
      isLoading: false,
    });
    settingsFormMock = createSettingsFormMock({
      settings: { ...serverSettings, language: "zh" },
    });
    setAutoLaunchMock.mockRejectedValueOnce(new Error("enable failed"));

    const { result } = renderHook(() => useSettings());

    await act(async () => {
      await result.current.autoSaveSettings({ launchOnStartup: true });
    });

    expect(setAutoLaunchMock).toHaveBeenCalledWith(true);
    expect(mutateAsyncMock).toHaveBeenCalledTimes(2);
    const firstPayload = mutateAsyncMock.mock.calls[0][0] as Settings;
    const secondPayload = mutateAsyncMock.mock.calls[1][0] as Settings;
    expect(firstPayload.launchOnStartup).toBe(true);
    expect(secondPayload.launchOnStartup).toBe(false);
    expect(settingsFormMock.updateSettings).toHaveBeenCalledWith({
      launchOnStartup: false,
    });
  });

  it("does not roll back when disabling auto-launch fails on autosave", async () => {
    // 启动项已不存在时 macOS/Windows 的 disable 会报错；此时必须保留
    // 已保存的关闭状态，不能回滚成开启，否则开关再也关不掉。
    serverSettings = { ...serverSettings, launchOnStartup: true };
    useSettingsQueryMock.mockReturnValue({
      data: serverSettings,
      isLoading: false,
    });
    settingsFormMock = createSettingsFormMock({
      settings: { ...serverSettings, language: "zh" },
    });
    setAutoLaunchMock.mockRejectedValueOnce(new Error("login item not found"));

    const { result } = renderHook(() => useSettings());

    await act(async () => {
      await result.current.autoSaveSettings({ launchOnStartup: false });
    });

    expect(setAutoLaunchMock).toHaveBeenCalledWith(false);
    expect(mutateAsyncMock).toHaveBeenCalledTimes(1);
    const payload = mutateAsyncMock.mock.calls[0][0] as Settings;
    expect(payload.launchOnStartup).toBe(false);
    expect(settingsFormMock.updateSettings).not.toHaveBeenCalledWith({
      launchOnStartup: true,
    });
  });

  it("rolls back launchOnStartup when enabling auto-launch fails on manual save", async () => {
    serverSettings = { ...serverSettings, launchOnStartup: false };
    useSettingsQueryMock.mockReturnValue({
      data: serverSettings,
      isLoading: false,
    });
    settingsFormMock = createSettingsFormMock({
      settings: { ...serverSettings, launchOnStartup: true, language: "zh" },
    });
    setAutoLaunchMock.mockRejectedValueOnce(new Error("enable failed"));

    const { result } = renderHook(() => useSettings());

    await act(async () => {
      await result.current.saveSettings();
    });

    expect(setAutoLaunchMock).toHaveBeenCalledWith(true);
    expect(mutateAsyncMock).toHaveBeenCalledTimes(2);
    const secondPayload = mutateAsyncMock.mock.calls[1][0] as Settings;
    expect(secondPayload.launchOnStartup).toBe(false);
    expect(settingsFormMock.updateSettings).toHaveBeenCalledWith({
      launchOnStartup: false,
    });
  });

  it("does not roll back when disabling auto-launch fails on manual save", async () => {
    serverSettings = { ...serverSettings, launchOnStartup: true };
    useSettingsQueryMock.mockReturnValue({
      data: serverSettings,
      isLoading: false,
    });
    settingsFormMock = createSettingsFormMock({
      settings: { ...serverSettings, launchOnStartup: false, language: "zh" },
    });
    setAutoLaunchMock.mockRejectedValueOnce(new Error("login item not found"));

    const { result } = renderHook(() => useSettings());

    await act(async () => {
      await result.current.saveSettings();
    });

    expect(setAutoLaunchMock).toHaveBeenCalledWith(false);
    expect(mutateAsyncMock).toHaveBeenCalledTimes(1);
    const payload = mutateAsyncMock.mock.calls[0][0] as Settings;
    expect(payload.launchOnStartup).toBe(false);
    expect(settingsFormMock.updateSettings).not.toHaveBeenCalledWith({
      launchOnStartup: true,
    });
  });
});
