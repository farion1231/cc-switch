import { invoke } from "@tauri-apps/api/core";

interface Candidate {
  id: string;
  user: string;
  account: string;
  expires_at: number | null;
}

export interface RestorePreview {
  candidates: Candidate[];
  managed_candidates: {
    id: string;
    display_name: string;
    reauth_required: boolean;
    identity_snapshot: string | null;
  }[];
  auth_snapshot: string | null;
  stash_snapshot: string | null;
  takeover_snapshot: string | null;
  context_snapshot: string | null;
  managed_snapshot: string | null;
}

interface TakeoverStatus {
  placeholder: boolean;
  proven: boolean;
  declaredByCard: boolean;
  stashCandidates: number;
  managedCandidates: number;
  needsRecovery: boolean;
}

export const codexRecovery = {
  statusKey: ["codex-takeover-status"] as const,
  status: () => invoke<TakeoverStatus>("codex_takeover_status"),
  preview: () => invoke<RestorePreview>("preview_codex_login_restore"),

  restore(
    preview: RestorePreview,
    source: "stash" | "managed",
    selected: string,
  ) {
    const snapshots = {
      authSnapshot: preview.auth_snapshot,
      stashSnapshot: preview.stash_snapshot,
      takeoverSnapshot: preview.takeover_snapshot,
    };
    if (source === "stash") {
      return invoke<void>("restore_codex_login", {
        selectedId: selected,
        ...snapshots,
      });
    }
    return invoke<void>("restore_codex_managed_login", {
      accountId: selected,
      identitySnapshot: preview.managed_candidates.find(
        (c) => c.id === selected,
      )?.identity_snapshot,
      contextSnapshot: preview.context_snapshot,
      managedSnapshot: preview.managed_snapshot,
      ...snapshots,
    });
  },
};
