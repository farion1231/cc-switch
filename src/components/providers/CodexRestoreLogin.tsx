import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { useTranslation } from "react-i18next";
import { useQueryClient } from "@tanstack/react-query";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";

interface Candidate {
  id: string;
  user: string;
  account: string;
  expires_at: number | null;
}

interface Preview {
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

export function CodexRestoreLogin() {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const [open, setOpen] = useState(false);
  const [preview, setPreview] = useState<Preview | null>(null);
  const [selected, setSelected] = useState("");
  const [source, setSource] = useState<"stash" | "managed">("stash");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [done, setDone] = useState(false);

  const show = async () => {
    setOpen(true);
    setBusy(true);
    setError("");
    setDone(false);
    setSelected("");
    setPreview(null);
    try {
      setPreview(await invoke<Preview>("preview_codex_login_restore"));
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  const restore = async () => {
    if (!preview || !selected) return;
    setBusy(true);
    setError("");
    try {
      await invoke(
        source === "managed"
          ? "restore_codex_managed_login"
          : "restore_codex_login",
        {
          ...(source === "managed"
            ? {
                accountId: selected,
                identitySnapshot: preview.managed_candidates.find(
                  (candidate) => candidate.id === selected,
                )?.identity_snapshot,
                contextSnapshot: preview.context_snapshot,
                managedSnapshot: preview.managed_snapshot,
              }
            : { selectedId: selected }),
          authSnapshot: preview.auth_snapshot,
          stashSnapshot: preview.stash_snapshot,
          // 证明文件也要对得上：期间发生过新的接管时，后端会整批拒绝。
          takeoverSnapshot: preview.takeover_snapshot,
        },
      );
      setDone(true);
      setPreview(null);
      // 恢复之后横幅要立刻消失，不用等下一次定时检测。
      void queryClient.invalidateQueries({
        queryKey: ["codex-takeover-status"],
      });
      if (source === "managed") {
        void queryClient.invalidateQueries({
          queryKey: ["providers", "codex"],
        });
      }
    } catch (err) {
      setError(String(err));
      setPreview(null);
      setSelected("");
    } finally {
      setBusy(false);
    }
  };

  return (
    <>
      <button
        type="button"
        className="underline underline-offset-2"
        onClick={() => void show()}
      >
        {t("codexRestore.open", {
          defaultValue: "Restore a saved ChatGPT login",
        })}
      </button>
      <Dialog
        open={open}
        onOpenChange={(value) => {
          if (!busy) setOpen(value);
        }}
      >
        <DialogContent>
          <DialogHeader>
            <DialogTitle>
              {t("codexRestore.title", {
                defaultValue: "Restore a saved ChatGPT login",
              })}
            </DialogTitle>
            <DialogDescription>
              {t("codexRestore.description", {
                defaultValue:
                  "Choose a saved account. Restoring replaces the current API key login and saves that key on this device.",
              })}{" "}
              {t("codexRestore.managedWarning", {
                defaultValue:
                  "A managed account may contact the authentication service and update its refresh token, even if recovery cannot finish.",
              })}
            </DialogDescription>
          </DialogHeader>
          <div className="space-y-3 px-6 py-3">
            {busy && (
              <p role="status">
                {t("codexRestore.loading", { defaultValue: "Working…" })}
              </p>
            )}
            {error && (
              <p role="alert" className="text-sm text-danger-text">
                {error}
              </p>
            )}
            {done && (
              <p role="status">
                {t("codexRestore.success", {
                  defaultValue:
                    "Login restored. Codex may still ask you to sign in if the account has expired.",
                })}
              </p>
            )}
            {preview &&
              preview.candidates.length === 0 &&
              preview.managed_candidates.length === 0 && (
                <p>
                  {t("codexRestore.empty", {
                    defaultValue: "No saved ChatGPT logins are available.",
                  })}
                </p>
              )}
            {preview?.candidates.map((candidate) => {
              const usable =
                candidate.expires_at !== null &&
                candidate.expires_at * 1000 > Date.now();
              return (
                <label
                  key={candidate.id}
                  className="flex items-start gap-2 rounded-md border p-3 text-sm"
                >
                  <input
                    type="radio"
                    name="codex-restore-account"
                    value={candidate.id}
                    checked={source === "stash" && selected === candidate.id}
                    disabled={!usable || busy}
                    onChange={() => {
                      setSource("stash");
                      setSelected(candidate.id);
                    }}
                  />
                  <span className="min-w-0 break-all">
                    {candidate.user} · {candidate.account}
                    {!usable && (
                      <span>
                        {" "}
                        —{" "}
                        {t("codexRestore.unavailable", {
                          defaultValue:
                            "Expired or expiry unknown; sign in again",
                        })}
                      </span>
                    )}
                  </span>
                </label>
              );
            })}
            {preview?.managed_candidates.map((candidate) => (
              <label
                key={`managed-${candidate.id}`}
                className="flex items-start gap-2 rounded-md border p-3 text-sm"
              >
                <input
                  type="radio"
                  name="codex-restore-account"
                  value={candidate.id}
                  checked={source === "managed" && selected === candidate.id}
                  disabled={candidate.reauth_required || busy}
                  onChange={() => {
                    setSource("managed");
                    setSelected(candidate.id);
                  }}
                />
                <span className="min-w-0 break-all">
                  {candidate.display_name} ·{" "}
                  {t("codexRestore.managedSource", {
                    defaultValue: "CC Switch account",
                  })}
                  {candidate.reauth_required && (
                    <span>
                      {" "}
                      —{" "}
                      {t("codexRestore.reauth", {
                        defaultValue: "Sign in again to use this account",
                      })}
                    </span>
                  )}
                </span>
              </label>
            ))}
          </div>
          <DialogFooter>
            <Button
              type="button"
              variant="outline"
              disabled={busy}
              onClick={() => setOpen(false)}
            >
              {t("codexRestore.close", { defaultValue: "Close" })}
            </Button>
            {preview && (
              <Button
                type="button"
                disabled={busy || !selected}
                onClick={() => void restore()}
              >
                {t("codexRestore.confirm", {
                  defaultValue: "Restore selected login",
                })}
              </Button>
            )}
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}
