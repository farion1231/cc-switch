/** 性能指标（速度 / 首字）说明卡正文：1 句定义 +「路由 / ≈ 估算」两条口径对比。 */
export function MetricHelpBody({
  summary,
  routedLabel,
  routed,
  estimatedLabel,
  estimated,
}: {
  summary: string;
  routedLabel: string;
  routed: string;
  estimatedLabel: string;
  estimated: string;
}) {
  return (
    <>
      <span className="block">{summary}</span>{" "}
      <span className="mt-1.5 flex flex-col gap-1 border-t border-border/60 pt-1.5 text-fg-2">
        <span className="block">
          <span className="font-medium text-fg-1">{routedLabel}</span>
          {routed}
        </span>{" "}
        <span className="block">
          <span className="font-medium text-fg-1">{estimatedLabel}</span>
          {estimated}
        </span>
      </span>
    </>
  );
}
