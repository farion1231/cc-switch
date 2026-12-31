import { useTranslation } from "react-i18next";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import type { AppId } from "@/lib/api/types";
import type { AnnualReportData, AnnualToolRow } from "../annualReportTypes";
import { HeroNumber } from "./shared/HeroNumber";
import { ScreenLayout } from "./shared/ScreenLayout";
import { useAnnualFormat } from "./shared/useAnnualFormat";

/** 轻量模型占比低于这个数时，提醒小问题也在用大模型 */
const LOW_LIGHT_SHARE = 0.1;

const TOOL_COLOR: Partial<Record<string, string>> = {
  claude: "var(--agent-claude)",
  codex: "var(--agent-codex)",
  gemini: "var(--agent-gemini)",
  opencode: "var(--agent-opencode)",
  pi: "var(--agent-pi)",
};
const FALLBACK_COLORS = Object.values(TOOL_COLOR) as string[];
const OTHER_COLOR = "var(--control-off)";

/** 有主题色的工具用自己的颜色，其余从没用到的颜色里依次取，同屏不重复 */
function assignToolColors(rows: AnnualToolRow[]): string[] {
  const used = new Set(
    rows.map((row) => row.appType && TOOL_COLOR[row.appType]).filter(Boolean),
  );
  return rows.map((row) => {
    if (row.appType === null) return OTHER_COLOR;
    const own = TOOL_COLOR[row.appType];
    if (own) return own;
    const free = FALLBACK_COLORS.find((color) => !used.has(color));
    if (!free) return OTHER_COLOR;
    used.add(free);
    return free;
  });
}

interface LineupScreenProps {
  report: AnnualReportData;
  headingId: string;
}

export function LineupScreen({ report, headingId }: LineupScreenProps) {
  const { t } = useTranslation();
  const { compact, int, percent } = useAnnualFormat();

  const rows = report.toolRows;
  const colors = assignToolColors(rows);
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
          model: topModel,
        })
      : t("usage.annualReport.lineup.titleToolOnly", { tool: toolName(top) });
  }

  return (
    <ScreenLayout
      headingId={headingId}
      title={title}
      titleClassName="line-clamp-2 break-words"
      note={t("usage.annualReport.lineup.note")}
    >
      <div className="grid h-full grid-cols-[400px_minmax(0,1fr)] gap-14 pt-[22px] group-data-[density=compact]/report:grid-cols-[290px_minmax(0,1fr)] group-data-[density=compact]/report:gap-7 group-data-[density=compact]/report:pt-3.5">
        <section className="flex min-h-0 flex-col justify-between">
          <div>
            <h3 className="text-[14px] font-semibold leading-5 text-fg-2 group-data-[density=compact]/report:text-[13px]">
              {t("usage.annualReport.lineup.tools")}
            </h3>
            {top && (
              <>
                <HeroNumber
                  value={int(top.share * 100)}
                  className="mt-3 gap-1.5 [--hero-size:216px] [--hero-width:330px] group-data-[density=compact]/report:mt-2.5 group-data-[density=compact]/report:[--hero-size:124px] group-data-[density=compact]/report:[--hero-width:230px]"
                >
                  <span className="text-[64px] font-bold leading-none text-fg-1 group-data-[density=compact]/report:text-[40px]">
                    %
                  </span>
                </HeroNumber>
                <p className="mt-4 text-[17px] font-semibold leading-6 text-fg-1 group-data-[density=compact]/report:mt-2.5 group-data-[density=compact]/report:text-[14px] group-data-[density=compact]/report:leading-5">
                  {t("usage.annualReport.lineup.topToolShare", {
                    tool: toolName(top),
                  })}
                </p>
              </>
            )}
          </div>
          <div className="flex flex-col gap-3 group-data-[density=compact]/report:gap-2.5">
            <div
              aria-hidden="true"
              className="flex h-5 gap-0.5 overflow-hidden rounded-[4px] group-data-[density=compact]/report:h-4"
            >
              {rows.map((row, index) => (
                <div
                  key={row.appType ?? "other"}
                  className="min-w-0.5"
                  style={{
                    flex: `${row.share} 1 0`,
                    background: colors[index],
                  }}
                />
              ))}
            </div>
            <ul className="border-b border-border">
              {rows.map((row, index) => (
                <li
                  key={row.appType ?? "other"}
                  className="grid h-9 grid-cols-[12px_minmax(0,1fr)_48px_72px] items-center gap-2.5 border-t border-border text-[15px] font-semibold tabular-nums text-fg-1 group-data-[density=compact]/report:h-7 group-data-[density=compact]/report:grid-cols-[12px_minmax(0,1fr)_40px_60px] group-data-[density=compact]/report:gap-2 group-data-[density=compact]/report:text-[13px]"
                >
                  <span
                    aria-hidden="true"
                    className="h-3 w-3 rounded-[3px]"
                    style={{ background: colors[index] }}
                  />
                  <span className="truncate">{toolName(row)}</span>
                  <span className="text-end">{percent(row.share)}</span>
                  <span className="whitespace-nowrap text-end text-[13px] font-normal text-fg-2 group-data-[density=compact]/report:text-[12px]">
                    {compact(row.tokens)}
                  </span>
                </li>
              ))}
            </ul>
          </div>
        </section>

        <section className="flex min-h-0 flex-col justify-between border-l border-border pl-14 group-data-[density=compact]/report:pl-7">
          <div className="flex flex-col gap-2.5 group-data-[density=compact]/report:gap-2">
            <h3 className="text-[14px] font-semibold leading-5 text-fg-2 group-data-[density=compact]/report:text-[13px]">
              {t("usage.annualReport.lineup.models")}
            </h3>
            <ol className="border-b border-border">
              {report.topModels.slice(0, 5).map((model, index) => (
                <li
                  key={model.model}
                  className="grid h-[62px] grid-cols-[24px_178px_minmax(0,1fr)_48px_64px] items-center gap-3.5 border-t border-border tabular-nums group-data-[density=compact]/report:h-11 group-data-[density=compact]/report:grid-cols-[18px_160px_minmax(0,1fr)_40px_60px] group-data-[density=compact]/report:gap-2.5"
                >
                  <span className="text-[13px] text-fg-3 group-data-[density=compact]/report:text-[12px]">
                    {String(index + 1).padStart(2, "0")}
                  </span>
                  <span
                    title={model.model}
                    className={`truncate font-mono text-[14px] text-fg-1 group-data-[density=compact]/report:text-[12px] ${index === 0 ? "font-semibold" : ""}`}
                  >
                    {model.model}
                  </span>
                  <span
                    aria-hidden="true"
                    className="h-3 overflow-hidden rounded-[3px] bg-subtle group-data-[density=compact]/report:h-2.5"
                  >
                    <span
                      className="block h-full rounded-[3px] bg-chart-usage"
                      style={{ width: `max(2px, ${model.share * 100}%)` }}
                    />
                  </span>
                  <span className="text-end text-[15px] font-semibold text-fg-1 group-data-[density=compact]/report:text-[13px]">
                    {percent(model.share)}
                  </span>
                  <span className="whitespace-nowrap text-end text-[13px] text-fg-2 group-data-[density=compact]/report:text-[12px]">
                    {compact(model.tokens)}
                  </span>
                </li>
              ))}
            </ol>
          </div>
          {report.topModels.length > 0 && (
            <p className="text-balance text-[17px] font-semibold leading-[1.5] text-fg-1 group-data-[density=compact]/report:text-[14px]">
              {report.lightModelShare === 0
                ? t("usage.annualReport.lineup.lightNone")
                : t(
                    report.lightModelShare < LOW_LIGHT_SHARE
                      ? "usage.annualReport.lineup.lightLow"
                      : "usage.annualReport.lineup.lightHigh",
                    { share: percent(report.lightModelShare) },
                  )}
            </p>
          )}
        </section>
      </div>
    </ScreenLayout>
  );
}
