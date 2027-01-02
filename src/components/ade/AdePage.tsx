import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { listen } from "@tauri-apps/api/event";
import {
  Activity,
  Check,
  ChevronDown,
  Folder,
  GitFork,
  MessagesSquare,
  MoreHorizontal,
  ShieldAlert,
  Trash2,
  X,
} from "lucide-react";
import { adeApi } from "@/lib/api/ade";
import { settingsApi, type AppId } from "@/lib/api";
import { toast } from "@/lib/toast";
import { extractErrorMessage } from "@/utils/errorUtils";
import type {
  AdeAvailableApp,
  AdePersona,
  AdeStreamEvent,
  AdeTeamMember,
  AdeThread,
  AdeThreadSummary,
  WorkspaceGitInfo,
} from "@/types/ade";
import { AppPageHeader } from "@/components/shell/AppPageHeader";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { HoverTip } from "@/components/ui/hover-tip";
import { cn } from "@/lib/utils";
import { AdeBranchPopover } from "./AdeBranchPopover";
import { AdeComposer } from "./AdeComposer";
import { AdeMessageList } from "./AdeMessageList";
import { AdeTeamPopover } from "./AdeTeamPopover";
import { AdeThreadList } from "./AdeThreadList";
import {
  createMemberFromCandidate,
  ensureSingleLead,
  extractInlineTempMembers,
  parseSlashCommand,
  pathBaseName,
  resolveCandidateBySpec,
  SLASH_COMMANDS,
} from "./adeUtils";

function normalizeLoadedThread(loaded: AdeThread): AdeThread {
  const cleanedMessages = loaded.messages.filter(
    (m) =>
      !(
        m.role === "system" &&
        (m.content.trim() === "No running CLI processes." ||
          m.content.trim() === "ade.slash.psEmpty")
      ),
  );
  const hasWork = cleanedMessages.some(
    (m) => m.role === "user" || m.role === "agent",
  );
  return {
    ...loaded,
    messages: cleanedMessages,
    members: !hasWork && loaded.members.length > 0 ? [] : loaded.members,
  };
}

interface AdePageProps {
  onOpenApps: () => void;
  onOpenApp: (app: AppId) => void;
}

export function AdePage({ onOpenApps, onOpenApp }: AdePageProps) {
  const { t } = useTranslation();
  const [availableApps, setAvailableApps] = useState<AdeAvailableApp[]>([]);
  const [personas, setPersonas] = useState<AdePersona[]>([]);
  const [threads, setThreads] = useState<AdeThreadSummary[]>([]);
  const [activeThread, setActiveThread] = useState<AdeThread | null>(null);
  const [gitInfo, setGitInfo] = useState<WorkspaceGitInfo | null>(null);
  const [composerValue, setComposerValue] = useState("");
  const [tempMembers, setTempMembers] = useState<AdeTeamMember[]>([]);
  const [loading, setLoading] = useState(true);
  const [creating, setCreating] = useState(false);
  const [mergingMessageId, setMergingMessageId] = useState<string | null>(null);
  const activeThreadIdRef = useRef<string | null>(null);
  const pendingPatchRef = useRef<Promise<unknown>>(Promise.resolve());
  const composerTextareaRef = useRef<HTMLTextAreaElement>(null);
  const tRef = useRef(t);
  tRef.current = t;
  activeThreadIdRef.current = activeThread?.id ?? null;

  const refreshSummaries = useCallback(async () => {
    const list = await adeApi.listThreads();
    setThreads(list);
    return list;
  }, []);

  // New threads intentionally start with zero pre-assigned members so users pick with @ or /.
  const createNewThread = useCallback(
    async (workspaceDir?: string | null) => {
      setCreating(true);
      try {
        const thread = await adeApi.createThread({
          title: tRef.current("ade.defaultThreadTitle"),
          workspaceDir: workspaceDir ?? null,
          worktreeIsolation: false,
          skipPermissions: true,
          members: [],
        });
        setActiveThread(thread);
        setTempMembers([]);
        await refreshSummaries();
        return thread;
      } catch (error) {
        toast.error(tRef.current("ade.createFailed"), {
          description: extractErrorMessage(error) || undefined,
        });
        return null;
      } finally {
        setCreating(false);
      }
    },
    [refreshSummaries],
  );

  // Initial load: detect installed CLI apps + load existing thread or create an empty one.
  useEffect(() => {
    let cancelled = false;
    void (async () => {
      try {
        const [apps, list, loadedPersonas] = await Promise.all([
          adeApi.getAvailableAgents(),
          adeApi.listThreads(),
          adeApi.listPersonas().catch(() => [] as AdePersona[]),
        ]);
        if (cancelled) return;
        setAvailableApps(apps);
        setPersonas(loadedPersonas);
        setThreads(list);
        if (list.length > 0) {
          const loaded = await adeApi.getThread(list[0].id);
          if (!cancelled) setActiveThread(normalizeLoadedThread(loaded));
        } else {
          await createNewThread();
        }
      } catch (error) {
        if (!cancelled) {
          toast.error(tRef.current("ade.loadFailed"), {
            description: extractErrorMessage(error) || undefined,
          });
        }
      } finally {
        if (!cancelled) setLoading(false);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [createNewThread]);

  // Inspect git repository status whenever workspace directory changes.
  useEffect(() => {
    const dir = activeThread?.workspaceDir;
    if (!dir) {
      setGitInfo(null);
      return;
    }
    let cancelled = false;
    adeApi
      .inspectWorkspace(dir)
      .then((info) => {
        if (!cancelled) setGitInfo(info);
      })
      .catch(() => {
        if (!cancelled) setGitInfo(null);
      });
    return () => {
      cancelled = true;
    };
  }, [activeThread?.workspaceDir]);

  // Real-time stream listener for active thread messages and per-process OS PID updates.
  // Guards against React StrictMode double-mount leaking a duplicate async Tauri listener.
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void listen<AdeStreamEvent>("ade:stream", (event) => {
      if (disposed) return;
      const payload = event.payload;
      if (payload.threadId !== activeThreadIdRef.current) {
        if (payload.kind === "round_done") {
          void refreshSummaries();
        }
        return;
      }

      setActiveThread((prev) => {
        if (!prev || prev.id !== payload.threadId) return prev;
        if (payload.kind === "message_created" && payload.message) {
          const incoming = payload.message;
          if (prev.messages.some((m) => m.id === incoming.id)) return prev;
          const nextTitle =
            incoming.role === "user" && prev.messages.length === 0
              ? incoming.content.split("\n")[0]?.trim().slice(0, 36) ||
                prev.title
              : prev.title;
          return {
            ...prev,
            title: nextTitle,
            messages: [...prev.messages, incoming],
            updatedAt: Date.now(),
          };
        }
        if (payload.kind === "process_started" && payload.messageId) {
          return {
            ...prev,
            messages: prev.messages.map((m) =>
              m.id === payload.messageId
                ? {
                    ...m,
                    processId: payload.processId ?? m.processId,
                    pid: payload.pid ?? m.pid,
                  }
                : m,
            ),
          };
        }
        if (payload.kind === "delta" && payload.messageId && payload.delta) {
          return {
            ...prev,
            messages: prev.messages.map((m) =>
              m.id === payload.messageId
                ? { ...m, content: m.content + payload.delta }
                : m,
            ),
          };
        }
        if (payload.kind === "thinking" && payload.messageId && payload.delta) {
          return {
            ...prev,
            messages: prev.messages.map((m) =>
              m.id === payload.messageId
                ? { ...m, thinking: (m.thinking ?? "") + payload.delta }
                : m,
            ),
          };
        }
        if (payload.kind === "activity" && payload.messageId) {
          return {
            ...prev,
            messages: prev.messages.map((m) =>
              m.id === payload.messageId
                ? { ...m, activity: payload.activity ?? null }
                : m,
            ),
          };
        }
        if (payload.kind === "log" && payload.messageId && payload.delta) {
          return {
            ...prev,
            messages: prev.messages.map((m) =>
              m.id === payload.messageId
                ? {
                    ...m,
                    logs:
                      m.logs.length < 40
                        ? [...m.logs, payload.delta as string]
                        : m.logs,
                  }
                : m,
            ),
          };
        }
        if (payload.kind === "status" && payload.messageId) {
          return {
            ...prev,
            messages: prev.messages.map((m) =>
              m.id === payload.messageId
                ? {
                    ...m,
                    content:
                      payload.content !== undefined
                        ? payload.content
                        : m.content,
                    thinking:
                      payload.thinking !== undefined
                        ? payload.thinking
                        : m.thinking,
                    status: payload.status ?? m.status,
                    activity: null,
                    worktree: payload.worktree ?? m.worktree,
                    error: payload.error ?? m.error,
                  }
                : m,
            ),
          };
        }
        return prev;
      });

      if (payload.kind === "round_done" || payload.kind === "message_created") {
        void refreshSummaries();
      }
    }).then((fn) => {
      if (disposed) {
        fn();
      } else {
        unlisten = fn;
      }
    });

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [refreshSummaries]);

  const handleSelectThread = async (id: string) => {
    try {
      const thread = await adeApi.getThread(id);
      setActiveThread(normalizeLoadedThread(thread));
      setTempMembers([]);
    } catch (error) {
      toast.error(t("ade.loadFailed"), {
        description: extractErrorMessage(error) || undefined,
      });
    }
  };

  const handleDeleteThread = async (id: string) => {
    try {
      await adeApi.deleteThread(id);
      const list = await refreshSummaries();
      if (activeThread?.id === id) {
        if (list.length > 0) {
          const next = await adeApi.getThread(list[0].id);
          setActiveThread(normalizeLoadedThread(next));
          setTempMembers([]);
        } else {
          await createNewThread();
        }
      }
    } catch (error) {
      toast.error(t("ade.deleteFailed"), {
        description: extractErrorMessage(error) || undefined,
      });
    }
  };

  const patchActiveThread = (
    patch: Parameters<typeof adeApi.updateThread>[1],
  ) => {
    if (!activeThread) return Promise.resolve();
    const targetId = activeThread.id;
    const normalizedMembers = patch.members
      ? ensureSingleLead(patch.members)
      : undefined;
    const normalizedPatch = normalizedMembers
      ? { ...patch, members: normalizedMembers }
      : patch;

    if (normalizedMembers) {
      setActiveThread((prev) =>
        prev && prev.id === targetId
          ? { ...prev, members: normalizedMembers }
          : prev,
      );
    }

    const next = pendingPatchRef.current
      .catch(() => undefined)
      .then(async () => {
        try {
          const updated = await adeApi.updateThread(targetId, normalizedPatch);
          if (activeThreadIdRef.current === targetId) {
            setActiveThread(updated);
          }
          void refreshSummaries();
        } catch (error) {
          toast.error(t("ade.updateFailed"), {
            description: extractErrorMessage(error) || undefined,
          });
        }
      });
    pendingPatchRef.current = next;
    return next;
  };

  const handlePickWorkspace = async (explicitDir?: string) => {
    try {
      const picked = explicitDir || (await settingsApi.pickDirectory());
      if (picked && activeThread) {
        const info = await adeApi.inspectWorkspace(picked);
        setGitInfo(info);
        const memberHasWs = activeThread.members.some((m) =>
          Boolean(m.workspaceDir),
        );
        const wtReady = (info.isGitRepo && info.hasCommits) || memberHasWs;
        await patchActiveThread({
          workspaceDir: picked,
          gitBranch: info.currentBranch ?? null,
          worktreeIsolation: wtReady ? activeThread.worktreeIsolation : false,
        });
      }
    } catch (error) {
      toast.error(t("ade.updateFailed"), {
        description: extractErrorMessage(error) || undefined,
      });
    }
  };

  const handleToggleWorktree = async () => {
    if (!activeThread || isRunning) return;
    if (activeThread.worktreeIsolation) {
      await patchActiveThread({ worktreeIsolation: false });
      return;
    }

    const memberHasWs = activeThread.members.some((m) =>
      Boolean(m.workspaceDir),
    );
    if (!activeThread.workspaceDir && !memberHasWs) {
      try {
        const picked = await settingsApi.pickDirectory();
        if (!picked) return;
        const info = await adeApi.inspectWorkspace(picked);
        setGitInfo(info);
        if (info.isGitRepo && info.hasCommits) {
          await patchActiveThread({
            workspaceDir: picked,
            gitBranch: info.currentBranch ?? null,
            worktreeIsolation: true,
          });
          toast.success(t("ade.slash.worktreeOn"));
        } else {
          await patchActiveThread({
            workspaceDir: picked,
            gitBranch: info.currentBranch ?? null,
            worktreeIsolation: false,
          });
          toast.warning(
            info.error ||
              (info.isGitRepo && !info.hasCommits
                ? t("ade.worktreeNoCommits")
                : t("ade.worktreeRequiresGit")),
          );
        }
      } catch (error) {
        toast.error(t("ade.updateFailed"), {
          description: extractErrorMessage(error) || undefined,
        });
      }
      return;
    }

    if (activeThread.workspaceDir && !canUseWorktree) {
      try {
        const fresh = await adeApi.inspectWorkspace(activeThread.workspaceDir);
        setGitInfo(fresh);
        if (fresh.isGitRepo && fresh.hasCommits) {
          await patchActiveThread({ worktreeIsolation: true });
          toast.success(t("ade.slash.worktreeOn"));
        } else {
          toast.warning(
            fresh.error ||
              (fresh.isGitRepo && !fresh.hasCommits
                ? t("ade.worktreeNoCommits")
                : t("ade.worktreeRequiresGit")),
          );
        }
      } catch (error) {
        toast.error(t("ade.updateFailed"), {
          description: extractErrorMessage(error) || undefined,
        });
      }
      return;
    }

    await patchActiveThread({ worktreeIsolation: true });
    toast.success(t("ade.slash.worktreeOn"));
  };

  const handleSelectBranch = async (branch: string, create: boolean) => {
    if (!activeThread?.workspaceDir) return;
    try {
      const nextInfo = await adeApi.switchBranch({
        path: activeThread.workspaceDir,
        branch,
        create,
        switchWorkingTree: !activeThread.worktreeIsolation,
      });
      setGitInfo(nextInfo);
      await patchActiveThread({ gitBranch: branch });
      toast.success(
        create
          ? t("ade.branch.created", { branch })
          : t("ade.branch.switched", { branch }),
      );
    } catch (error) {
      toast.error(t("ade.branch.switchFailed"), {
        description: extractErrorMessage(error) || undefined,
      });
      throw error;
    }
  };

  const appendSystemNote = async (markdown: string) => {
    if (!activeThread) return;
    await patchActiveThread({ appendSystemMessage: markdown });
  };

  const handleExecuteSlash = async (rawInput: string) => {
    if (!activeThread) return;
    const parsed = parseSlashCommand(rawInput);
    if (!parsed) return;
    const { command, args } = parsed;

    switch (command) {
      case "help": {
        const lines = SLASH_COMMANDS.map((cmd) => {
          const argHint = cmd.argsHintKey ? ` ${t(cmd.argsHintKey)}` : "";
          return `- \`/${cmd.name}${argHint}\` — ${t(cmd.descKey)}`;
        });
        await appendSystemNote(
          `**${t("ade.slash.helpTitle")}**\n\n${lines.join("\n")}`,
        );
        return;
      }
      case "new":
        await createNewThread(null);
        return;
      case "clear":
        await patchActiveThread({ clearMessages: true });
        setTempMembers([]);
        return;
      case "cwd":
        await handlePickWorkspace(args || undefined);
        return;
      case "worktree": {
        const lower = args.toLowerCase();
        if (lower === "off" || lower === "false") {
          await patchActiveThread({ worktreeIsolation: false });
          toast.success(t("ade.slash.worktreeOff"));
          return;
        }
        if (
          (lower === "on" || lower === "true") &&
          activeThread.worktreeIsolation
        ) {
          return;
        }
        await handleToggleWorktree();
        return;
      }
      case "add": {
        if (!args) {
          setComposerValue("@");
          composerTextareaRef.current?.focus();
          return;
        }
        const resolved = resolveCandidateBySpec(
          args,
          availableApps,
          t("ade.activeProvider"),
        );
        if (!resolved) {
          toast.error(t("ade.slash.agentNotFound", { spec: args }));
          return;
        }
        const member = createMemberFromCandidate(
          resolved.app,
          resolved.provider,
          activeThread.members,
          t("ade.activeProvider"),
          { isTemp: false },
        );
        await patchActiveThread({
          members: ensureSingleLead([...activeThread.members, member]),
        });
        toast.success(t("ade.slash.memberAdded", { name: member.name }));
        return;
      }
      case "temp": {
        if (!args) {
          setComposerValue("@");
          composerTextareaRef.current?.focus();
          return;
        }
        const resolved = resolveCandidateBySpec(
          args,
          availableApps,
          t("ade.activeProvider"),
        );
        if (!resolved) {
          toast.error(t("ade.slash.agentNotFound", { spec: args }));
          return;
        }
        const member = createMemberFromCandidate(
          resolved.app,
          resolved.provider,
          [...activeThread.members, ...tempMembers],
          t("ade.activeProvider"),
          { isTemp: true },
        );
        setTempMembers((prev) => [...prev, member]);
        toast.success(t("ade.slash.tempAdded", { name: member.name }));
        return;
      }
      case "remove": {
        const target = args.replace(/^@/, "").trim().toLowerCase();
        if (!target) return;
        const match = activeThread.members.find(
          (m) =>
            m.name.toLowerCase() === target ||
            m.id.toLowerCase() === target ||
            m.appId.toLowerCase() === target,
        );
        if (!match) {
          toast.error(t("ade.slash.memberNotFound", { name: args }));
          return;
        }
        await patchActiveThread({
          members: activeThread.members.filter((m) => m.id !== match.id),
        });
        toast.success(t("ade.slash.memberRemoved", { name: match.name }));
        return;
      }
      case "lead": {
        const target = args.replace(/^@/, "").trim().toLowerCase();
        const match = activeThread.members.find(
          (m) =>
            m.name.toLowerCase() === target ||
            m.id.toLowerCase() === target ||
            m.appId.toLowerCase() === target,
        );
        if (!match) {
          toast.error(t("ade.slash.memberNotFound", { name: args }));
          return;
        }
        await patchActiveThread({
          members: activeThread.members.map((m) => ({
            ...m,
            isLead: m.id === match.id,
          })),
        });
        toast.success(t("ade.slash.leadChanged", { name: match.name }));
        return;
      }
      case "ps": {
        try {
          const procs = await adeApi.listProcesses(activeThread.id);
          if (procs.length === 0) {
            return;
          }
          const rows = procs.map(
            (p) =>
              `- **${p.memberName}** (\`${p.providerName}\`) — PID \`${p.pid ?? "-"}\``,
          );
          await appendSystemNote(
            `**${t("ade.slash.psTitle", { count: procs.length })}**\n\n${rows.join("\n")}`,
          );
        } catch (error) {
          toast.error(t("ade.loadFailed"), {
            description: extractErrorMessage(error) || undefined,
          });
        }
        return;
      }
      case "stop": {
        if (!args) {
          await handleCancel();
          return;
        }
        const procs = await adeApi.listProcesses(activeThread.id);
        const byPidOrId = procs.find(
          (p) =>
            String(p.pid ?? "") === args ||
            p.processId === args ||
            p.memberName.toLowerCase() === args.toLowerCase(),
        );
        if (byPidOrId) {
          await adeApi.cancelProcess(byPidOrId.processId);
          toast.success(
            t("ade.stopProcessDone", { name: byPidOrId.memberName }),
          );
        } else {
          toast.error(t("ade.slash.processNotFound", { target: args }));
        }
        return;
      }
      default:
        toast.error(t("ade.slash.unknownCommand", { command }));
    }
  };

  const handleSend = async () => {
    if (!activeThread) return;
    const text = composerValue.trim();
    if (!text) return;
    setComposerValue("");
    if (text.startsWith("/")) {
      await handleExecuteSlash(text);
      return;
    }
    const inlineExtras = extractInlineTempMembers(
      text,
      [...activeThread.members, ...tempMembers],
      availableApps,
      t("ade.activeProvider"),
    );
    const attachedTemp = [...tempMembers, ...inlineExtras];
    setTempMembers([]);
    try {
      await pendingPatchRef.current;
      await adeApi.sendMessage(activeThread.id, text, attachedTemp);
    } catch (error) {
      setComposerValue(text);
      setTempMembers(attachedTemp);
      toast.error(t("ade.sendFailed"), {
        description: extractErrorMessage(error) || undefined,
      });
    }
  };

  const handleCancel = async () => {
    if (!activeThread) return;
    const targetId = activeThread.id;
    try {
      await adeApi.cancelRun(targetId);
      const procs = await adeApi.listProcesses(targetId);
      if (procs.length === 0 && activeThreadIdRef.current === targetId) {
        const refreshed = await adeApi.getThread(targetId);
        if (activeThreadIdRef.current === targetId) {
          setActiveThread(normalizeLoadedThread(refreshed));
        }
      }
    } catch (error) {
      toast.error(t("ade.cancelFailed"), {
        description: extractErrorMessage(error) || undefined,
      });
    }
  };

  const handleCancelProcess = async (processId: string) => {
    const targetId = activeThread?.id ?? null;
    try {
      await adeApi.cancelProcess(processId);
      if (targetId) {
        const procs = await adeApi.listProcesses(targetId);
        if (
          !procs.some((p) => p.processId === processId) &&
          activeThreadIdRef.current === targetId
        ) {
          const refreshed = await adeApi.getThread(targetId);
          if (activeThreadIdRef.current === targetId) {
            setActiveThread(normalizeLoadedThread(refreshed));
          }
        }
      }
    } catch (error) {
      toast.error(t("ade.cancelFailed"), {
        description: extractErrorMessage(error) || undefined,
      });
    }
  };

  const handleMergeWorktree = async (messageId: string) => {
    if (!activeThread) return;
    setMergingMessageId(messageId);
    try {
      const summary = await adeApi.mergeWorktree(activeThread.id, messageId);
      const reloaded = await adeApi.getThread(activeThread.id);
      setActiveThread(reloaded);
      toast.success(t("ade.mergeSuccess"), { description: summary });
    } catch (error) {
      toast.error(t("ade.mergeFailed"), {
        description: extractErrorMessage(error) || undefined,
      });
    } finally {
      setMergingMessageId(null);
    }
  };

  const handleCleanupWorktrees = async () => {
    if (!activeThread) return;
    try {
      await adeApi.cleanupWorktrees(activeThread.id);
      const reloaded = await adeApi.getThread(activeThread.id);
      setActiveThread(reloaded);
      toast.success(t("ade.cleanupSuccess"));
    } catch (error) {
      toast.error(t("ade.cleanupFailed"), {
        description: extractErrorMessage(error) || undefined,
      });
    }
  };

  const handleQuickAddMember = (member: AdeTeamMember) => {
    if (!activeThread) return;
    void patchActiveThread({
      members: ensureSingleLead([...activeThread.members, member]),
    });
  };

  const handleSavePersona = async (params: {
    id?: string | null;
    name: string;
    content: string;
  }): Promise<AdePersona | null> => {
    try {
      const saved = await adeApi.savePersona(params);
      setPersonas((prev) => {
        const rest = prev.filter((p) => p.id !== saved.id);
        return [saved, ...rest];
      });
      toast.success(t("ade.persona.savedToast"));
      return saved;
    } catch (error) {
      toast.error(t("ade.updateFailed"), {
        description: extractErrorMessage(error) || undefined,
      });
      return null;
    }
  };

  const handleDeletePersona = async (id: string) => {
    try {
      await adeApi.deletePersona(id);
      setPersonas((prev) => prev.filter((p) => p.id !== id));
      toast.success(t("ade.persona.deletedToast"));
    } catch (error) {
      toast.error(t("ade.deleteFailed"), {
        description: extractErrorMessage(error) || undefined,
      });
    }
  };

  const streamingCount = useMemo(
    () =>
      activeThread?.messages.filter((m) => m.status === "streaming").length ??
      0,
    [activeThread?.messages],
  );
  const isRunning = streamingCount > 0;

  const hasInstalledApps = useMemo(
    () => availableApps.some((a) => a.installed),
    [availableApps],
  );

  const hasAnyWorktree = useMemo(
    () => activeThread?.messages.some((m) => Boolean(m.worktree)) ?? false,
    [activeThread?.messages],
  );

  const hasMemberWorkspace = useMemo(
    () => activeThread?.members.some((m) => Boolean(m.workspaceDir)) ?? false,
    [activeThread?.members],
  );

  const canUseWorktree = Boolean(
    (activeThread?.workspaceDir && gitInfo?.isGitRepo && gitInfo?.hasCommits) ||
      hasMemberWorkspace,
  );

  const worktreeTooltip = canUseWorktree
    ? t("ade.worktreeTip")
    : activeThread?.workspaceDir && gitInfo?.error
      ? gitInfo.error
      : activeThread?.workspaceDir && gitInfo?.isGitRepo && !gitInfo.hasCommits
        ? t("ade.worktreeNoCommits")
        : t("ade.worktreePickGitHint");

  const recentProjects = useMemo(() => {
    const seen = new Set<string>();
    const list: string[] = [];
    const add = (dir?: string | null) => {
      const trimmed = dir?.trim();
      if (!trimmed || seen.has(trimmed)) return;
      seen.add(trimmed);
      list.push(trimmed);
    };
    add(activeThread?.workspaceDir);
    for (const th of threads) {
      add(th.workspaceDir);
    }
    return list;
  }, [activeThread?.workspaceDir, threads]);

  const activeBranch = activeThread?.worktreeIsolation
    ? activeThread.gitBranch || gitInfo?.currentBranch || null
    : gitInfo?.currentBranch || activeThread?.gitBranch || null;

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <AppPageHeader
        icon={<MessagesSquare className="h-5 w-5" strokeWidth={1.5} />}
        title={activeThread?.title || t("nav.ade")}
        truncateTitle
        actions={
          activeThread && (
            <>
              {streamingCount > 0 && (
                <button
                  type="button"
                  onClick={() => void handleExecuteSlash("/ps")}
                  className="inline-flex h-control-sm items-center gap-1.5 rounded-control border border-border bg-subtle px-2.5 text-caption tabular-nums text-fg-2 hover:text-fg-1"
                >
                  <Activity className="h-3.5 w-3.5 animate-pulse text-action" />
                  <span>
                    {t("ade.runningProcesses", { count: streamingCount })}
                  </span>
                </button>
              )}

              <AdeTeamPopover
                members={activeThread.members}
                availableApps={availableApps}
                personas={personas}
                disabled={isRunning}
                onChange={(members) => void patchActiveThread({ members })}
                onSavePersona={handleSavePersona}
                onDeletePersona={handleDeletePersona}
                onOpenApps={onOpenApps}
                onOpenApp={onOpenApp}
              />

              <DropdownMenu>
                <DropdownMenuTrigger asChild>
                  <Button
                    variant="quiet"
                    size="icon-compact"
                    aria-label={t("ade.moreActions")}
                  >
                    <MoreHorizontal className="h-4 w-4" />
                  </Button>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="end" className="w-[210px]">
                  <DropdownMenuItem
                    onSelect={() =>
                      void patchActiveThread({
                        skipPermissions: !activeThread.skipPermissions,
                      })
                    }
                    className="gap-2"
                  >
                    <ShieldAlert
                      className={cn(
                        "h-3.5 w-3.5",
                        activeThread.skipPermissions
                          ? "text-warning-text"
                          : "text-fg-3",
                      )}
                    />
                    <span className="flex-1 truncate">
                      {t("ade.autoApproveLabel")}
                    </span>
                    <Check
                      className={cn(
                        "h-3.5 w-3.5 shrink-0",
                        activeThread.skipPermissions
                          ? "opacity-100"
                          : "opacity-0",
                      )}
                    />
                  </DropdownMenuItem>
                  {activeThread.messages.length > 0 && (
                    <DropdownMenuItem
                      onSelect={() => {
                        void patchActiveThread({ clearMessages: true });
                        setTempMembers([]);
                      }}
                      className="gap-2"
                    >
                      <Trash2 className="h-3.5 w-3.5 text-fg-3" />
                      <span>{t("ade.clearConversation")}</span>
                    </DropdownMenuItem>
                  )}
                  {hasAnyWorktree && (
                    <>
                      <DropdownMenuSeparator />
                      <DropdownMenuItem
                        onSelect={() => void handleCleanupWorktrees()}
                        className="gap-2 text-danger-text"
                      >
                        <Trash2 className="h-3.5 w-3.5" />
                        <span>{t("ade.cleanupWorktrees")}</span>
                      </DropdownMenuItem>
                    </>
                  )}
                </DropdownMenuContent>
              </DropdownMenu>
            </>
          )
        }
      />

      <div id="main-content" className="flex min-h-0 flex-1 overflow-hidden">
        <AdeThreadList
          threads={threads}
          activeThreadId={activeThread?.id ?? null}
          onSelect={(id) => void handleSelectThread(id)}
          onCreate={() => void createNewThread(null)}
          onDelete={(id) => void handleDeleteThread(id)}
          creating={creating}
        />

        <div className="flex min-w-0 flex-1 flex-col overflow-hidden">
          {loading ? (
            <div className="flex flex-1 items-center justify-center text-body text-fg-2">
              {t("common.loading")}
            </div>
          ) : (
            <>
              {activeThread && (
                <div className="flex h-10 shrink-0 items-center gap-2 border-b border-border bg-app px-6">
                  <DropdownMenu>
                    <HoverTip
                      content={
                        activeThread.workspaceDir || t("ade.pickWorkspaceHint")
                      }
                    >
                      <DropdownMenuTrigger asChild>
                        <button
                          type="button"
                          aria-label={t("ade.pickProject")}
                          className="inline-flex h-7 max-w-[220px] items-center gap-1.5 rounded-control border border-border bg-surface px-2 text-caption text-fg-2 transition-colors hover:bg-subtle hover:text-fg-1"
                        >
                          <Folder
                            className="h-3.5 w-3.5 shrink-0 text-fg-3"
                            strokeWidth={1.6}
                          />
                          <span className="truncate">
                            {activeThread.workspaceDir
                              ? pathBaseName(activeThread.workspaceDir)
                              : t("ade.pickProject")}
                          </span>
                          <ChevronDown className="h-3 w-3 shrink-0 text-fg-3" />
                        </button>
                      </DropdownMenuTrigger>
                    </HoverTip>
                    <DropdownMenuContent align="start" className="w-[260px]">
                      <DropdownMenuItem
                        onSelect={() => void handlePickWorkspace()}
                        className="gap-2"
                      >
                        <Folder className="h-3.5 w-3.5 text-fg-2" />
                        <span>{t("ade.browseProject")}</span>
                      </DropdownMenuItem>
                      {recentProjects.length > 0 && (
                        <>
                          <DropdownMenuSeparator />
                          <DropdownMenuLabel className="text-[11px] font-normal text-fg-3">
                            {t("ade.recentProjects")}
                          </DropdownMenuLabel>
                          {recentProjects.map((dir) => {
                            const selected = dir === activeThread.workspaceDir;
                            return (
                              <DropdownMenuItem
                                key={dir}
                                onSelect={() => void handlePickWorkspace(dir)}
                                className="gap-2"
                              >
                                <Check
                                  className={cn(
                                    "h-3.5 w-3.5 shrink-0",
                                    selected ? "opacity-100" : "opacity-0",
                                  )}
                                />
                                <div className="flex min-w-0 flex-1 flex-col">
                                  <span className="truncate font-medium text-fg-1">
                                    {pathBaseName(dir)}
                                  </span>
                                  <span className="truncate text-[11px] text-fg-3">
                                    {dir}
                                  </span>
                                </div>
                              </DropdownMenuItem>
                            );
                          })}
                        </>
                      )}
                      {activeThread.workspaceDir && (
                        <>
                          <DropdownMenuSeparator />
                          <DropdownMenuItem
                            onSelect={() =>
                              void patchActiveThread({
                                workspaceDir: null,
                                gitBranch: null,
                                worktreeIsolation: false,
                              })
                            }
                            className="gap-2 text-fg-2"
                          >
                            <X className="h-3.5 w-3.5" />
                            <span>{t("ade.clearProject")}</span>
                          </DropdownMenuItem>
                        </>
                      )}
                    </DropdownMenuContent>
                  </DropdownMenu>

                  {activeThread.workspaceDir && gitInfo?.isGitRepo && (
                    <AdeBranchPopover
                      workspaceDir={activeThread.workspaceDir}
                      activeBranch={activeBranch}
                      worktreeMode={activeThread.worktreeIsolation}
                      disabled={isRunning}
                      onSelectBranch={handleSelectBranch}
                    />
                  )}

                  <HoverTip content={worktreeTooltip}>
                    <button
                      type="button"
                      disabled={isRunning}
                      aria-pressed={activeThread.worktreeIsolation}
                      onClick={() => void handleToggleWorktree()}
                      className={cn(
                        "inline-flex h-7 items-center gap-1.5 rounded-control border px-2 text-caption font-medium transition-colors disabled:cursor-not-allowed disabled:opacity-45",
                        activeThread.worktreeIsolation
                          ? "border-route-border bg-route-soft text-route-text"
                          : "border-border bg-surface text-fg-2 hover:bg-subtle hover:text-fg-1",
                      )}
                    >
                      <GitFork className="h-3.5 w-3.5" strokeWidth={1.7} />
                      <span>{t("ade.worktreeToggle")}</span>
                    </button>
                  </HoverTip>

                  {activeThread.worktreeIsolation && activeBranch && (
                    <span className="ms-auto hidden truncate text-[11px] text-fg-3 sm:inline">
                      {t("ade.branch.worktreeActiveHint", {
                        branch: activeBranch,
                      })}
                    </span>
                  )}
                </div>
              )}

              <AdeMessageList
                messages={activeThread?.messages ?? []}
                members={activeThread?.members ?? []}
                availableApps={availableApps}
                workspaceDir={activeThread?.workspaceDir}
                hasInstalledApps={hasInstalledApps}
                mergingMessageId={mergingMessageId}
                onMergeWorktree={(id) => void handleMergeWorktree(id)}
                onCancelProcess={(processId) =>
                  void handleCancelProcess(processId)
                }
                onOpenApps={onOpenApps}
              />

              <AdeComposer
                value={composerValue}
                onChange={setComposerValue}
                members={activeThread?.members ?? []}
                tempMembers={tempMembers}
                availableApps={availableApps}
                onAddTempMember={(member) =>
                  setTempMembers((prev) =>
                    prev.some(
                      (m) =>
                        m.appId === member.appId &&
                        m.providerId === member.providerId,
                    )
                      ? prev
                      : [...prev, member],
                  )
                }
                onAddTempMembers={(incoming) =>
                  setTempMembers((prev) => {
                    const next = [...prev];
                    for (const member of incoming) {
                      if (
                        !next.some(
                          (m) =>
                            m.appId === member.appId &&
                            m.providerId === member.providerId,
                        )
                      ) {
                        next.push(member);
                      }
                    }
                    return next;
                  })
                }
                onRemoveTempMember={(id) =>
                  setTempMembers((prev) => prev.filter((m) => m.id !== id))
                }
                onQuickAddMember={handleQuickAddMember}
                onExecuteSlash={(cmd) => void handleExecuteSlash(cmd)}
                isRunning={isRunning}
                disabled={!activeThread || !hasInstalledApps}
                textareaRef={composerTextareaRef}
                onSend={() => void handleSend()}
                onCancel={() => void handleCancel()}
              />
            </>
          )}
        </div>
      </div>
    </div>
  );
}
