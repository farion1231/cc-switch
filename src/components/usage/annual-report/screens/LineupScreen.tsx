import { useTranslation } from "react-i18next";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import type { AppId } from "@/lib/api/types";
import type { AnnualReportData, AnnualToolRow } from "../annualReportTypes";
import { ScreenLayout } from "./shared/ScreenLayout";
import { useAnnualFormat } from "./shared/useAnnualFormat";

/** 轻量模型占比低于这个数时，提醒小问题也在用大模型 */
const LOW_LIGHT_SHARE = 0.1;

/** 工具行最多 4 行 */
const TOOL_COLORS = [
  "var(--ar-red)",
  "var(--ar-blue)",
  "var(--ar-ink)",
  "var(--ar-yellow)",
];

/** 标题里的模型名超过这个长度就省略中间 */
const TITLE_MODEL_MAX = 30;
/** 列表里省略中间时，结尾保留几个字符 */
const MODEL_TAIL = 9;

function shortenMiddle(text: string, max: number): string {
  if (text.length <= max) return text;
  const tail = Math.floor((max - 1) / 2);
  return `${text.slice(0, max - 1 - tail)}…${text.slice(-tail)}`;
}

/** 放不下时省略中间，前缀和版本后缀都看得到；完整名字仍在文本和提示里 */
function ModelName({ name }: { name: string }) {
  return (
    <span
      title={name}
      className="flex min-w-0 whitespace-pre font-mono text-[15px] group-data-[density=compact]/report:text-[14px]"
    >
      <span className="truncate">{name.slice(0, -MODEL_TAIL)}</span>
      <span className="shrink-0">{name.slice(-MODEL_TAIL)}</span>
    </span>
  );
}

interface LineupScreenProps {
  report: AnnualReportData;
  headingId: string;
}

export function LineupScreen({ report, headingId }: LineupScreenProps) {
  const { t } = useTranslation();
  const { compact, percent } = useAnnualFormat();

  const rows = report.toolRows;
  const toolName = (row: AnnualToolRow) =>
    row.appType === null
      ? t("usage.annualReport.lineup.otherTools", { count: row.toolCount })
      : (APP_DISPLAY_NAME[row.appType as AppId] ?? row.appType);
  const top = rows[0];
  const topModel = report.topModels[0]?.model;

  let title = t("usage.annualReport.lineup.titleGeneric");
  if (top) {
    title = topModel
      ? t("usage.annualReport.lineup.title", {
          tool: toolName(top),
          model: shortenMiddle(topModel, TITLE_MODEL_MAX),
        })
      : t("usage.annualReport.lineup.titleToolOnly", { tool: toolName(top) });
  }

  const sectionTitle =
    "shrink-0 text-[16px] font-bold leading-[1.3] group-data-[density=compact]/report:text-[15px]";
  const smallNumber =
    "whitespace-nowrap font-mono text-[13px] text-[color:var(--ar-muted)]";

  return (
    <ScreenLayout
      headingId={headingId}
      title={title}
      titleClassName="line-clamp-2 break-words"
      note={t("usage.annualReport.lineup.note")}
    >
      <div className="flex h-full flex-col gap-6 pt-6 group-data-[density=compact]/report:gap-3 group-data-[density=compact]/report:pt-3">
        <section className="flex shrink-0 flex-col gap-2.5 group-data-[density=compact]/report:gap-2">
          <h3 className={sectionTitle}>
            {t("usage.annualReport.lineup.tools")}
          </h3>
          <div
            role="img"
            aria-label={t("usage.annualReport.lineup.toolsLabel", {
              parts: rows
                .map((row) => `${toolName(row)} ${percent(row.share)}`)
                .join(", "),
            })}
            className="flex h-16 group-data-[density=compact]/report:h-[clamp(36px,8vh,54px)] dark:gap-[3px]"
          >
            {rows.map((row, index) => (
              <div
                key={row.appType ?? "other"}
                className="min-w-0.5"
                style={{
                  flex: `${row.share} 1 0`,
                  background: TOOL_COLORS[index],
                }}
              />
            ))}
          </div>
          <ul className="flex flex-wrap gap-x-9 gap-y-1 group-data-[density=compact]/report:gap-x-6">
            {rows.map((row, index) => (
              <li
                key={row.appType ?? "other"}
                className="flex items-center gap-2.5 whitespace-nowrap group-data-[density=compact]/report:gap-2"
              >
                <span
                  aria-hidden="true"
                  className="h-3.5 w-3.5"
                  style={{ background: TOOL_COLORS[index] }}
                />
                <span className="text-[15px] font-bold leading-[1.4]">
                  {toolName(row)}
                </span>
                <span className={smallNumber}>
                  {percent(row.share)} · {compact(row.tokens)}
                </span>
              </li>
            ))}
          </ul>
        </section>

        {report.topModels.length > 0 && (
          <section className="flex min-h-0 flex-1 flex-col gap-2.5 group-data-[density=compact]/report:gap-2">
            <h3 className={sectionTitle}>
              {t("usage.annualReport.lineup.models")}
            </h3>
            {/* 行高跟着窗口走：标题折成两行时也放得下 */}
            <ol className="flex min-h-0 flex-col border-b border-[var(--ar-rule)]">
              {report.topModels.slice(0, 5).map((model, index) => (
                <li
                  key={model.model}
                  className="grid h-[clamp(46px,6.2vh,56px)] min-h-0 shrink grid-cols-[28px_230px_minmax(0,1fr)_56px_84px] items-center gap-4 border-t border-[var(--ar-rule)] group-data-[density=compact]/report:h-10 group-data-[density=compact]/report:grid-cols-[22px_164px_minmax(0,1fr)_44px_66px] group-data-[density=compact]/report:gap-3"
                >
                  <span className={smallNumber}>
                    {String(index + 1).padStart(2, "0")}
                  </span>
                  <ModelName name={model.model} />
                  <span aria-hidden="true" className="relative h-2.5">
                    <span className="absolute inset-0 bg-[var(--ar-ink)] opacity-10 dark:opacity-[0.14]" />
                    <span
                      className={`absolute inset-y-0 left-0 ${index === 0 ? "bg-[var(--ar-red)]" : "bg-[var(--ar-ink)]"}`}
                      style={{ width: `max(2px, ${model.share * 100}%)` }}
                    />
                  </span>
                  <span className="text-end text-[15px] font-bold tabular-nums">
                    {percent(model.share)}
                  </span>
                  <span className={`${smallNumber} text-end`}>
                    {compact(model.tokens)}
                  </span>
                </li>
              ))}
            </ol>
            <p className="shrink-0 text-[15px] leading-[1.5] text-[color:var(--ar-muted)] group-data-[density=compact]/report:text-[14px] group-data-[density=compact]/report:leading-[1.4]">
              {report.lightModelShare === 0
                ? t("usage.annualReport.lineup.lightNone")
                : t(
                    report.lightModelShare < LOW_LIGHT_SHARE
                      ? "usage.annualReport.lineup.lightLow"
                      : "usage.annualReport.lineup.lightHigh",
                    { share: percent(report.lightModelShare) },
                  )}
            </p>
          </section>
        )}
      </div>
    </ScreenLayout>
  );
}
