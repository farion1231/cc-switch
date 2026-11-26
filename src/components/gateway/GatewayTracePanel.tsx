import { useState } from "react";
import { useTranslation } from "react-i18next";
import { useGatewayTraces } from "@/lib/query/gateway";

const AGENT_FILTERS = [
  { id: undefined, label: "全部" },
  { id: "claude", label: "Claude Code" },
  { id: "codex", label: "Codex" },
];

/** 最近的路由轨迹：只显示进程内缓存，重启后清空。 */
export function GatewayTracePanel() {
  const { t } = useTranslation();
  const [agent, setAgent] = useState<string | undefined>(undefined);
  const query = useGatewayTraces(agent);

  return (
    <div className="space-y-3">
      <div className="flex flex-wrap items-center gap-2">
        <span className="text-caption text-fg-3">
          {t("gateway.traceHint", {
            defaultValue:
              "最近 50 次网关请求的路由轨迹；仅保存在当前进程内，重启后清空。",
          })}
        </span>
        <div className="flex gap-1">
          {AGENT_FILTERS.map((filter) => (
            <button
              key={filter.label}
              type="button"
              aria-pressed={agent === filter.id}
              className="rounded-control border border-border px-2 py-1 text-caption text-fg-2 aria-pressed:bg-subtle aria-pressed:text-fg-1"
              onClick={() => setAgent(filter.id)}
            >
              {filter.label}
            </button>
          ))}
        </div>
      </div>
      {query.isLoading ? (
        <div className="text-body text-fg-2">{t("common.loading")}</div>
      ) : (query.data ?? []).length === 0 ? (
        <div className="rounded-card border border-dashed border-border px-4 py-8 text-center text-body text-fg-2">
          {t("gateway.emptyTraces", {
            defaultValue:
              "还没有路由轨迹。通过网关发起一次请求后，这里会显示模型层和账号层的决策。",
          })}
        </div>
      ) : (
        <div className="space-y-2">
          {query.data?.map((trace) => (
            <div
              key={trace.requestId}
              className="rounded-card border border-border bg-surface px-4 py-3"
            >
              <div className="flex flex-wrap items-center gap-2">
                <span className="text-body font-medium text-fg-1">
                  {trace.requestedModel}
                </span>
                <span className="text-caption text-fg-3">
                  {trace.agentId} ·{" "}
                  {new Date(trace.createdAt * 1000).toLocaleString()}
                </span>
                <span className="ms-auto text-caption text-fg-2">
                  {trace.attempts.length}{" "}
                  {t("gateway.attempts", { defaultValue: "次尝试" })}
                </span>
              </div>
              {trace.finalTarget && (
                <div className="mt-1 text-caption text-fg-2">
                  {t("gateway.finalTarget", {
                    defaultValue: "最终目标：{{target}}",
                    target: trace.finalTarget,
                  })}
                </div>
              )}
              <div className="mt-2 grid gap-1">
                {trace.attempts.map((attempt, index) => {
                  const item = attempt as Record<string, unknown>;
                  return (
                    <div
                      key={`${trace.requestId}-${index}`}
                      className="rounded-control bg-subtle px-2 py-1 font-mono text-caption text-fg-2"
                    >
                      #{index + 1} {String(item.memberId ?? "")} /{" "}
                      {String(item.accountId ?? "")} ·{" "}
                      {String(item.upstreamModel ?? "")}
                    </div>
                  );
                })}
              </div>
              {trace.errors.length > 0 && (
                <div className="mt-2 text-caption text-danger">
                  {trace.errors.join(" · ")}
                </div>
              )}
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
