import { invoke } from "@tauri-apps/api/core";
import type {
  AdeAvailableApp,
  AdeBranchInfo,
  AdeMessage,
  AdePersona,
  AdeProcessInfo,
  AdeTeamMember,
  AdeThread,
  AdeThreadPatch,
  AdeThreadSummary,
  WorkspaceGitInfo,
} from "@/types/ade";

export const adeApi = {
  getAvailableAgents: () =>
    invoke<AdeAvailableApp[]>("ade_get_available_agents"),

  inspectWorkspace: (path: string) =>
    invoke<WorkspaceGitInfo>("ade_inspect_workspace", { path }),

  listThreads: () => invoke<AdeThreadSummary[]>("ade_list_threads"),

  getThread: (id: string) => invoke<AdeThread>("ade_get_thread", { id }),

  createThread: (params: {
    title?: string;
    workspaceDir?: string | null;
    worktreeIsolation?: boolean;
    skipPermissions?: boolean;
    members: AdeTeamMember[];
  }) =>
    invoke<AdeThread>("ade_create_thread", {
      title: params.title,
      workspaceDir: params.workspaceDir ?? null,
      worktreeIsolation: params.worktreeIsolation,
      skipPermissions: params.skipPermissions,
      members: params.members,
    }),

  updateThread: (id: string, patch: AdeThreadPatch) =>
    invoke<AdeThread>("ade_update_thread", { id, patch }),

  deleteThread: (id: string) => invoke<boolean>("ade_delete_thread", { id }),

  sendMessage: (
    threadId: string,
    content: string,
    adHocMembers?: AdeTeamMember[],
  ) =>
    invoke<AdeMessage>("ade_send_message", {
      threadId,
      content,
      adHocMembers:
        adHocMembers && adHocMembers.length > 0 ? adHocMembers : undefined,
    }),

  cancelRun: (threadId: string) =>
    invoke<boolean>("ade_cancel_run", { threadId }),

  listProcesses: (threadId?: string) =>
    invoke<AdeProcessInfo[]>("ade_list_processes", {
      threadId: threadId ?? null,
    }),

  cancelProcess: (processId: string) =>
    invoke<boolean>("ade_cancel_process", { processId }),

  mergeWorktree: (threadId: string, messageId: string) =>
    invoke<string>("ade_merge_worktree", { threadId, messageId }),

  cleanupWorktrees: (threadId: string) =>
    invoke<boolean>("ade_cleanup_worktrees", { threadId }),

  listPersonas: () => invoke<AdePersona[]>("ade_list_personas"),

  savePersona: (params: {
    id?: string | null;
    name: string;
    content: string;
  }) =>
    invoke<AdePersona>("ade_save_persona", {
      id: params.id ?? null,
      name: params.name,
      content: params.content,
    }),

  deletePersona: (id: string) => invoke<boolean>("ade_delete_persona", { id }),

  listBranches: (path: string) =>
    invoke<AdeBranchInfo[]>("ade_list_branches", { path }),

  switchBranch: (params: {
    path: string;
    branch: string;
    create?: boolean;
    switchWorkingTree?: boolean;
  }) =>
    invoke<WorkspaceGitInfo>("ade_switch_branch", {
      path: params.path,
      branch: params.branch,
      create: params.create ?? false,
      switchWorkingTree: params.switchWorkingTree ?? true,
    }),
};
