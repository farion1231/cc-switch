export const ACTIVE_PROVIDER_SENTINEL = "__active__";

export type AdeMessageRole = "user" | "agent" | "system";
export type AdeMessageStatus =
  | "streaming"
  | "completed"
  | "error"
  | "cancelled";

export interface AdeProviderOption {
  id: string;
  name: string;
  category?: string | null;
  icon?: string | null;
  isCurrent: boolean;
  isolatedSupported: boolean;
  unavailableReason?: string | null;
}

export interface AdeAvailableApp {
  appId: string;
  displayName: string;
  cliTool: string;
  installed: boolean;
  activeMode: string;
  activeProviderId?: string | null;
  providers: AdeProviderOption[];
}

export interface AdePersona {
  id: string;
  name: string;
  content: string;
  updatedAt: number;
}

export interface AdeTeamMember {
  id: string;
  name: string;
  appId: string;
  providerId: string;
  providerName: string;
  providerIcon?: string | null;
  isLead?: boolean;
  isTemp?: boolean;
  agentMd?: string | null;
  personaId?: string | null;
  workspaceDir?: string | null;
}

export interface AdeWorktreeMeta {
  branch: string;
  path: string;
  changedFiles: number;
  insertions: number;
  deletions: number;
}

export interface AdeMessage {
  id: string;
  roundId: string;
  role: AdeMessageRole;
  content: string;
  thinking?: string | null;
  createdAt: number;
  memberId?: string | null;
  memberName?: string | null;
  appId?: string | null;
  providerId?: string | null;
  providerName?: string | null;
  providerIcon?: string | null;
  isLead?: boolean;
  phase?: "dispatch" | "worker" | "synthesis" | null;
  assignedTask?: string | null;
  status: AdeMessageStatus;
  activity?: string | null;
  logs: string[];
  worktree?: AdeWorktreeMeta | null;
  workspaceDir?: string | null;
  isTemp?: boolean;
  processId?: string | null;
  pid?: number | null;
  error?: string | null;
}

export interface AdeProcessInfo {
  processId: string;
  pid?: number | null;
  threadId: string;
  roundId: string;
  messageId: string;
  memberId: string;
  memberName: string;
  appId: string;
  providerId: string;
  providerName: string;
  cwd?: string | null;
  startedAt: number;
}

export interface AdeThread {
  id: string;
  title: string;
  workspaceDir?: string | null;
  gitBranch?: string | null;
  worktreeIsolation: boolean;
  skipPermissions: boolean;
  members: AdeTeamMember[];
  messages: AdeMessage[];
  createdAt: number;
  updatedAt: number;
}

export interface AdeThreadSummary {
  id: string;
  title: string;
  workspaceDir?: string | null;
  gitBranch?: string | null;
  worktreeIsolation: boolean;
  members: AdeTeamMember[];
  updatedAt: number;
  messageCount: number;
}

export interface AdeBranchInfo {
  name: string;
  isCurrent: boolean;
}

export interface WorkspaceGitInfo {
  isGitRepo: boolean;
  repoRoot?: string | null;
  currentBranch?: string | null;
  hasCommits: boolean;
  error?: string | null;
}

export interface AdeStreamEvent {
  threadId: string;
  roundId: string;
  kind:
    | "message_created"
    | "process_started"
    | "delta"
    | "thinking"
    | "activity"
    | "log"
    | "status"
    | "round_done";
  message?: AdeMessage;
  messageId?: string;
  processId?: string;
  pid?: number;
  delta?: string;
  content?: string;
  thinking?: string | null;
  activity?: string;
  status?: AdeMessageStatus;
  worktree?: AdeWorktreeMeta;
  error?: string;
}

export interface AdeThreadPatch {
  title?: string;
  workspaceDir?: string | null;
  gitBranch?: string | null;
  worktreeIsolation?: boolean;
  skipPermissions?: boolean;
  members?: AdeTeamMember[];
  clearMessages?: boolean;
  appendSystemMessage?: string;
}
