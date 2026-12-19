import { codexRecovery } from "@/lib/api/codexRecovery";
import { useTranslation } from "react-i18next";
import { useQuery } from "@tanstack/react-query";
import { CodexRestoreLogin } from "./CodexRestoreLogin";

/** 恢复成功时主动失效，定时检测外部登录变化。 */
export function CodexTakeoverNotice() {
  const { t } = useTranslation();
  const { data: status } = useQuery({
    queryKey: codexRecovery.statusKey,
    queryFn: codexRecovery.status,
    staleTime: 0,
    refetchInterval: 3_000,
    refetchOnWindowFocus: true,
    retry: false,
  });

  if (!status?.needsRecovery) return null;

  const title = status.proven
    ? t("codexTakeover.title", {
        defaultValue: "Codex is signed in with a placeholder API key",
      })
    : t("codexTakeover.titleCandidate", {
        defaultValue: "Codex is signed in with an API key",
      });

  return (
    <div
      role="alert"
      data-testid="codex-takeover-notice"
      className="rounded-panel border border-warning bg-warning-soft p-3 text-sm"
    >
      <p className="m-0 font-semibold">{title}</p>
      <p className="m-0 mt-1 text-fg-2">
        {status.stashCandidates > 0 || status.managedCandidates > 0
          ? t("codexTakeover.recoverable", {
              defaultValue:
                "This device holds a ChatGPT login that can be restored ({{stash}} in the login stash, {{managed}} managed accounts). Restoring writes it back to Codex; without it, Codex will likely keep failing while signed in with the current API key.",
              stash: status.stashCandidates,
              managed: status.managedCandidates,
            })
          : t("codexTakeover.signInAgain", {
              defaultValue:
                "This device has no login that can be restored automatically. Sign in again in Codex, or sign in with an official account and switch back.",
            })}
      </p>
      {status.stashCandidates > 0 || status.managedCandidates > 0 ? (
        <p className="m-0 mt-2">
          <CodexRestoreLogin />
        </p>
      ) : null}
    </div>
  );
}
