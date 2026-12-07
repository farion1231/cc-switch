import { invoke } from "@tauri-apps/api/core";
import { useTranslation } from "react-i18next";
import { useQuery } from "@tanstack/react-query";
import { CodexRestoreLogin } from "./CodexRestoreLogin";

/** `codex_takeover_status` 的返回形状（camelCase）。 */
interface TakeoverStatus {
  placeholder: boolean;
  proven: boolean;
  declaredByCard: boolean;
  stashCandidates: number;
  managedCandidates: number;
  needsRecovery: boolean;
}

/** 检测结果的查询键：恢复成功后由 `CodexRestoreLogin` 主动失效。 */
export const CODEX_TAKEOVER_STATUS_QUERY_KEY = [
  "codex-takeover-status",
] as const;

/**
 * #8390 的可见提示：`auth.json` 里是纯 API Key 时，在供应商列表顶部给一条提示和恢复入口。
 *
 * 只靠「文件是纯 Key」会误报——用户自己 `codex login --api-key`、或者卡里就声明了一个
 * Key，形状完全一样。所以横幅只在**有证据**时出现（`needsRecovery`：有接管证明，或者
 * 本机存着可还原的登录），标题再按证据强弱分三档。检测失败静默隐藏。
 *
 * 状态用 `useQuery` 定时重取：恢复完成、或者用户切换供应商之后，横幅要能自己消失。
 */
export function CodexTakeoverNotice() {
  const { t } = useTranslation();
  const { data: status } = useQuery({
    queryKey: CODEX_TAKEOVER_STATUS_QUERY_KEY,
    queryFn: () => invoke<TakeoverStatus>("codex_takeover_status"),
    staleTime: 0,
    // 本地两次文件读，代价可以忽略；换来的是一致性（恢复 / 切换之后不留旧横幅）。
    refetchInterval: 3_000,
    refetchOnWindowFocus: true,
    retry: false,
  });

  if (!status?.needsRecovery) return null;

  const title = status.proven
    ? t("codexTakeover.title", {
        defaultValue: "Codex 的登录态被占位 API Key 覆盖了",
      })
    : status.declaredByCard
      ? t("codexTakeover.titleDeclared", {
          defaultValue: "Codex 当前用的是卡片里声明的 API Key",
        })
      : t("codexTakeover.titleCandidate", {
          defaultValue: "Codex 当前是 API Key 登录",
        });

  return (
    <div
      role="alert"
      data-testid="codex-takeover-notice"
      className="rounded-panel border border-warning-border bg-warning-subtle p-3 text-sm"
    >
      <p className="m-0 font-semibold">{title}</p>
      <p className="m-0 mt-1 text-fg-2">
        {status.stashCandidates > 0 || status.managedCandidates > 0
          ? t("codexTakeover.recoverable", {
              defaultValue:
                "本机存有可还原的 ChatGPT 登录（登录暂存 {{stash}} 个 / 托管账号 {{managed}} 个）。恢复会把登录写回 Codex；不恢复的话，Codex 用当前的 API Key 请求很可能继续失败。",
              stash: status.stashCandidates,
              managed: status.managedCandidates,
            })
          : t("codexTakeover.signInAgain", {
              defaultValue:
                "本机没有可自动还原的登录。请在 Codex 里重新登录，或先用官方账号登录一次再切回来。",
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
