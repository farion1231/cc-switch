import type { PropsWithChildren } from "react";
import { act, renderHook, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  useBulkToggleSkillApp,
  useDeleteSkillBackup,
  useRestoreSkillBackup,
  useSetSkillPreserveFiles,
  useToggleSkillApp,
  useUninstallSkill,
  useUpdateSkill,
} from "@/hooks/useSkills";
import type {
  InstalledSkill,
  SkillBackupEntry,
  SkillUpdateCheckResult,
} from "@/lib/api/skills";

const toggleAppMock = vi.hoisted(() => vi.fn());
const restoreBackupMock = vi.hoisted(() => vi.fn());
const uninstallMock = vi.hoisted(() => vi.fn());
const deleteBackupMock = vi.hoisted(() => vi.fn());
const updateSkillMock = vi.hoisted(() => vi.fn());
const setPreserveFilesMock = vi.hoisted(() => vi.fn());

vi.mock("@/lib/api/skills", () => ({
  skillsApi: {
    toggleApp: toggleAppMock,
    restoreBackup: restoreBackupMock,
    uninstallUnified: uninstallMock,
    deleteBackup: deleteBackupMock,
    updateSkill: updateSkillMock,
    setSkillPreserveFiles: setPreserveFilesMock,
  },
}));

function createWrapper(queryClient: QueryClient) {
  return function Wrapper({ children }: PropsWithChildren) {
    return (
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    );
  };
}

describe("Skills management mutation hooks", () => {
  beforeEach(() => {
    toggleAppMock.mockReset();
    restoreBackupMock.mockReset();
    uninstallMock.mockReset();
    deleteBackupMock.mockReset();
    updateSkillMock.mockReset();
    setPreserveFilesMock.mockReset();
  });

  it("stays pending until the refreshed skill list is available", async () => {
    let releaseInvalidation: (() => void) | undefined;
    const invalidationPending = new Promise<void>((resolve) => {
      releaseInvalidation = resolve;
    });
    toggleAppMock.mockResolvedValue(undefined);
    const queryClient = new QueryClient({
      defaultOptions: { mutations: { retry: false } },
    });
    const invalidateSpy = vi
      .spyOn(queryClient, "invalidateQueries")
      .mockImplementation(() => invalidationPending);
    const { result } = renderHook(() => useBulkToggleSkillApp(), {
      wrapper: createWrapper(queryClient),
    });

    let mutation!: Promise<unknown>;
    act(() => {
      mutation = result.current.mutateAsync({
        ids: ["alpha", "beta"],
        app: "claude",
        enabled: true,
      });
    });

    await waitFor(() => expect(toggleAppMock).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(invalidateSpy).toHaveBeenCalledTimes(1));
    expect(result.current.isPending).toBe(true);

    releaseInvalidation?.();
    await act(async () => {
      await mutation;
    });

    expect(invalidateSpy).toHaveBeenCalledWith({
      queryKey: ["skills", "installed"],
    });
    await waitFor(() => expect(result.current.isPending).toBe(false));
  });

  it("keeps a single toggle pending until the refreshed list is available", async () => {
    let releaseInvalidation: (() => void) | undefined;
    const invalidationPending = new Promise<void>((resolve) => {
      releaseInvalidation = resolve;
    });
    toggleAppMock.mockResolvedValueOnce(undefined);
    const queryClient = new QueryClient({
      defaultOptions: { mutations: { retry: false } },
    });
    const invalidateSpy = vi
      .spyOn(queryClient, "invalidateQueries")
      .mockImplementation(() => invalidationPending);
    const { result } = renderHook(() => useToggleSkillApp(), {
      wrapper: createWrapper(queryClient),
    });

    let mutation!: Promise<unknown>;
    act(() => {
      mutation = result.current.mutateAsync({
        id: "alpha",
        app: "claude",
        enabled: true,
      });
    });

    await waitFor(() => expect(invalidateSpy).toHaveBeenCalledTimes(1));
    expect(result.current.isPending).toBe(true);

    releaseInvalidation?.();
    await act(async () => {
      await mutation;
    });
    await waitFor(() => expect(result.current.isPending).toBe(false));
  });

  it("rolls back only the failed cell when two toggles overlap", async () => {
    const skill = (id: string): InstalledSkill => ({
      id,
      name: id,
      directory: id,
      apps: {
        claude: false,
        codex: false,
        gemini: false,
        opencode: false,
        openclaw: false,
        hermes: false,
        pi: false,
      },
      installedAt: 0,
      updatedAt: 0,
    });
    let rejectAlpha: ((error: Error) => void) | undefined;
    toggleAppMock
      .mockImplementationOnce(
        () =>
          new Promise((_resolve, reject) => {
            rejectAlpha = reject;
          }),
      )
      .mockResolvedValueOnce(undefined);
    const queryClient = new QueryClient({
      defaultOptions: { mutations: { retry: false } },
    });
    queryClient.setQueryData<InstalledSkill[]>(
      ["skills", "installed"],
      [skill("alpha"), skill("beta")],
    );
    const invalidateSpy = vi.spyOn(queryClient, "invalidateQueries");
    const { result } = renderHook(
      () => ({ first: useToggleSkillApp(), second: useToggleSkillApp() }),
      { wrapper: createWrapper(queryClient) },
    );

    let failing!: Promise<unknown>;
    act(() => {
      failing = result.current.first
        .mutateAsync({ id: "alpha", app: "claude", enabled: true })
        .catch((error: unknown) => error);
    });
    await waitFor(() => expect(toggleAppMock).toHaveBeenCalledTimes(1));
    await act(async () => {
      await result.current.second.mutateAsync({
        id: "beta",
        app: "claude",
        enabled: true,
      });
    });
    await act(async () => {
      rejectAlpha?.(new Error("conflict"));
      await failing;
    });

    const apps = queryClient
      .getQueryData<InstalledSkill[]>(["skills", "installed"])
      ?.map((item) => [item.id, item.apps.claude]);
    expect(apps).toEqual([
      ["alpha", false],
      ["beta", true],
    ]);
    // 失败的那次也要重新拉列表，以后端为准
    expect(invalidateSpy).toHaveBeenCalledTimes(2);
  });

  it("keeps backup restore pending until installed skills and backups refresh", async () => {
    let releaseInvalidation: (() => void) | undefined;
    const invalidationPending = new Promise<void>((resolve) => {
      releaseInvalidation = resolve;
    });
    restoreBackupMock.mockResolvedValueOnce(undefined);
    const queryClient = new QueryClient({
      defaultOptions: { mutations: { retry: false } },
    });
    const invalidateSpy = vi
      .spyOn(queryClient, "invalidateQueries")
      .mockImplementation(() => invalidationPending);
    const { result } = renderHook(() => useRestoreSkillBackup(), {
      wrapper: createWrapper(queryClient),
    });

    let mutation!: Promise<unknown>;
    act(() => {
      mutation = result.current.mutateAsync({
        backupId: "backup-1",
        currentApp: "claude",
      });
    });

    await waitFor(() => expect(invalidateSpy).toHaveBeenCalledTimes(2));
    expect(invalidateSpy).toHaveBeenCalledWith({
      queryKey: ["skills", "installed"],
    });
    expect(invalidateSpy).toHaveBeenCalledWith({
      queryKey: ["skills", "backups"],
    });
    expect(result.current.isPending).toBe(true);

    releaseInvalidation?.();
    await act(async () => {
      await mutation;
    });
    await waitFor(() => expect(result.current.isPending).toBe(false));
  });

  it("also refreshes installed skills and backups when restore rejects", async () => {
    let releaseInvalidation: (() => void) | undefined;
    const invalidationPending = new Promise<void>((resolve) => {
      releaseInvalidation = resolve;
    });
    restoreBackupMock.mockRejectedValueOnce(new Error("sync failed"));
    const queryClient = new QueryClient({
      defaultOptions: { mutations: { retry: false } },
    });
    const invalidateSpy = vi
      .spyOn(queryClient, "invalidateQueries")
      .mockImplementation(() => invalidationPending);
    const { result } = renderHook(() => useRestoreSkillBackup(), {
      wrapper: createWrapper(queryClient),
    });

    let mutation!: Promise<unknown>;
    act(() => {
      mutation = result.current.mutateAsync({
        backupId: "backup-1",
        currentApp: "claude",
      });
      void mutation.catch(() => undefined);
    });

    await waitFor(() => expect(invalidateSpy).toHaveBeenCalledTimes(2));
    expect(result.current.isPending).toBe(true);
    expect(invalidateSpy).toHaveBeenCalledWith({
      queryKey: ["skills", "installed"],
    });
    expect(invalidateSpy).toHaveBeenCalledWith({
      queryKey: ["skills", "backups"],
    });

    releaseInvalidation?.();
    await act(async () => {
      await expect(mutation).rejects.toThrow("sync failed");
    });
    await waitFor(() => expect(result.current.isPending).toBe(false));
  });

  it("removes an uninstalled Skill from cached update results", async () => {
    uninstallMock.mockResolvedValueOnce({ backupPath: null });
    const queryClient = new QueryClient({
      defaultOptions: { mutations: { retry: false } },
    });
    const failures = [
      { owner: "o", name: "r", branch: "main", error: "network down" },
    ];
    queryClient.setQueryData<SkillUpdateCheckResult>(["skills", "updates"], {
      updates: [
        { id: "alpha", name: "Alpha", remoteHash: "alpha-remote" },
        { id: "beta", name: "Beta", remoteHash: "beta-remote" },
      ],
      failures,
    });
    const { result } = renderHook(() => useUninstallSkill(), {
      wrapper: createWrapper(queryClient),
    });

    await act(async () => {
      await result.current.mutateAsync("alpha");
    });

    expect(
      queryClient.getQueryData<SkillUpdateCheckResult>(["skills", "updates"]),
    ).toEqual({
      updates: [{ id: "beta", name: "Beta", remoteHash: "beta-remote" }],
      failures,
    });
  });

  it("keeps a rejected uninstall pending until backups and unmanaged Skills refresh", async () => {
    let releaseInvalidation: (() => void) | undefined;
    const invalidationPending = new Promise<void>((resolve) => {
      releaseInvalidation = resolve;
    });
    uninstallMock.mockRejectedValueOnce(new Error("remove failed"));
    const queryClient = new QueryClient({
      defaultOptions: { mutations: { retry: false } },
    });
    const invalidateSpy = vi
      .spyOn(queryClient, "invalidateQueries")
      .mockImplementation(() => invalidationPending);
    const { result } = renderHook(() => useUninstallSkill(), {
      wrapper: createWrapper(queryClient),
    });

    let mutation!: Promise<unknown>;
    act(() => {
      mutation = result.current.mutateAsync("alpha");
      void mutation.catch(() => undefined);
    });

    await waitFor(() => expect(invalidateSpy).toHaveBeenCalledTimes(2));
    expect(result.current.isPending).toBe(true);
    expect(invalidateSpy).toHaveBeenCalledWith({
      queryKey: ["skills", "backups"],
    });
    expect(invalidateSpy).toHaveBeenCalledWith({
      queryKey: ["skills", "unmanaged"],
    });

    releaseInvalidation?.();
    await act(async () => {
      await expect(mutation).rejects.toThrow("remove failed");
    });
    await waitFor(() => expect(result.current.isPending).toBe(false));
  });

  it("keeps a rejected update pending until backups refresh", async () => {
    let releaseInvalidation: (() => void) | undefined;
    const invalidationPending = new Promise<void>((resolve) => {
      releaseInvalidation = resolve;
    });
    updateSkillMock.mockRejectedValueOnce(new Error("replace failed"));
    const queryClient = new QueryClient({
      defaultOptions: { mutations: { retry: false } },
    });
    const invalidateSpy = vi
      .spyOn(queryClient, "invalidateQueries")
      .mockImplementation(() => invalidationPending);
    const { result } = renderHook(() => useUpdateSkill(), {
      wrapper: createWrapper(queryClient),
    });

    let mutation!: Promise<unknown>;
    act(() => {
      mutation = result.current.mutateAsync("alpha");
      void mutation.catch(() => undefined);
    });

    await waitFor(() => expect(invalidateSpy).toHaveBeenCalledTimes(1));
    expect(result.current.isPending).toBe(true);
    expect(invalidateSpy).toHaveBeenCalledWith({
      queryKey: ["skills", "backups"],
    });

    releaseInvalidation?.();
    await act(async () => {
      await expect(mutation).rejects.toThrow("replace failed");
    });
    await waitFor(() => expect(result.current.isPending).toBe(false));
  });

  it("keeps a rejected backup deletion pending until backups refresh", async () => {
    let releaseInvalidation: (() => void) | undefined;
    const invalidationPending = new Promise<void>((resolve) => {
      releaseInvalidation = resolve;
    });
    deleteBackupMock.mockRejectedValueOnce(new Error("partial delete"));
    const queryClient = new QueryClient({
      defaultOptions: { mutations: { retry: false } },
    });
    const invalidateSpy = vi
      .spyOn(queryClient, "invalidateQueries")
      .mockImplementation(() => invalidationPending);
    const { result } = renderHook(() => useDeleteSkillBackup(), {
      wrapper: createWrapper(queryClient),
    });

    let mutation!: Promise<unknown>;
    act(() => {
      mutation = result.current.mutateAsync("backup-1");
      void mutation.catch(() => undefined);
    });

    await waitFor(() => expect(invalidateSpy).toHaveBeenCalledTimes(1));
    expect(result.current.isPending).toBe(true);
    expect(invalidateSpy).toHaveBeenCalledWith({
      queryKey: ["skills", "backups"],
    });

    releaseInvalidation?.();
    await act(async () => {
      await expect(mutation).rejects.toThrow("partial delete");
    });
    await waitFor(() => expect(result.current.isPending).toBe(false));
  });

  it("removes a successfully deleted backup before a refresh failure", async () => {
    deleteBackupMock.mockResolvedValueOnce(true);
    const queryClient = new QueryClient({
      defaultOptions: { mutations: { retry: false } },
    });
    queryClient.setQueryData<SkillBackupEntry[]>(
      ["skills", "backups"],
      [
        { backupId: "backup-1" } as SkillBackupEntry,
        { backupId: "backup-2" } as SkillBackupEntry,
      ],
    );
    vi.spyOn(queryClient, "invalidateQueries").mockRejectedValueOnce(
      new Error("refresh failed"),
    );
    const { result } = renderHook(() => useDeleteSkillBackup(), {
      wrapper: createWrapper(queryClient),
    });

    await act(async () => {
      await expect(result.current.mutateAsync("backup-1")).rejects.toThrow(
        "refresh failed",
      );
    });

    expect(
      queryClient.getQueryData<SkillBackupEntry[]>(["skills", "backups"]),
    ).toEqual([{ backupId: "backup-2" }]);
  });

  it("merges the saved preserveFiles without overwriting cached Pi/Omp state", async () => {
    const cached: InstalledSkill = {
      id: "alpha",
      name: "Alpha",
      directory: "alpha",
      apps: {
        claude: false,
        codex: false,
        gemini: false,
        opencode: false,
        openclaw: false,
        hermes: false,
        pi: true,
        omp: true,
      },
      installedAt: 0,
      updatedAt: 0,
      preserveFiles: [".env"],
    };
    const other: InstalledSkill = { ...cached, id: "beta", directory: "beta" };
    const saved = {
      ...cached,
      apps: { ...cached.apps, pi: false, omp: false },
      preserveFiles: [".env", "runtime.conf"],
    };
    setPreserveFilesMock.mockResolvedValueOnce(saved);
    const queryClient = new QueryClient({
      defaultOptions: { mutations: { retry: false } },
    });
    queryClient.setQueryData<InstalledSkill[]>(
      ["skills", "installed"],
      [cached, other],
    );
    const { result } = renderHook(() => useSetSkillPreserveFiles(), {
      wrapper: createWrapper(queryClient),
    });

    await act(async () => {
      await result.current.mutateAsync({
        id: "alpha",
        files: [".env", "runtime.conf"],
      });
    });

    const updated = queryClient.getQueryData<InstalledSkill[]>([
      "skills",
      "installed",
    ]);
    expect(updated?.[0].preserveFiles).toEqual([".env", "runtime.conf"]);
    expect(updated?.[0].apps.pi).toBe(true);
    expect(updated?.[0].apps.omp).toBe(true);
    expect(updated?.[1]).toBe(other);
  });
});
