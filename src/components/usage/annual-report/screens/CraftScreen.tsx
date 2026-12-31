import { X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { cn } from "@/lib/utils";
import type {
  AnnualActivityCount,
  AnnualReportData,
} from "../annualReportTypes";
import { HeroNumber } from "./shared/HeroNumber";
import { ScreenLayout } from "./shared/ScreenLayout";
import { useAnnualFormat } from "./shared/useAnnualFormat";

/** 每 100 条里失败几条；只要有失败或成功就至少占一格，不四舍五入成 0 */
function failedPer100({ succeeded, failed }: AnnualActivityCount): number {
  if (failed === 0) return 0;
  if (succeeded === 0) return 100;
  const rounded = Math.round((failed / (succeeded + failed)) * 100);
  return Math.min(99, Math.max(1, rounded));
}

// 反色卡片上的红：往卡片文字色靠，浅色、深色下都看得清
const FAILED_ON_INVERSE =
  "border-[1.5px] border-current text-[color-mix(in_srgb,var(--danger)_65%,var(--inverse-fg))]";

function ResultMatrix({ failed }: { failed: number }) {
  const { t } = useTranslation();
  const succeeded = 100 - failed;
  return (
    <div className="flex w-[296px] shrink-0 flex-col gap-3.5 rounded-dialog bg-inverse p-5 text-inverse-fg">
      <div
        role="img"
        aria-label={t("usage.annualReport.craft.matrixLabel", {
          succeeded,
          failed,
        })}
        className="grid grid-cols-10 gap-1"
      >
        {Array.from({ length: 100 }, (_, index) =>
          index < succeeded ? (
            <span
              key={index}
              className="aspect-square rounded-[4px] bg-inverse-fg"
            />
          ) : (
            <span
              key={index}
              className={cn(
                "flex aspect-square items-center justify-center rounded-[4px]",
                FAILED_ON_INVERSE,
              )}
            >
              <X className="h-3.5 w-3.5" strokeWidth={3} />
            </span>
          ),
        )}
      </div>
      <div className="flex flex-wrap justify-between gap-x-3 gap-y-1 text-[13px] font-medium leading-4">
        <span className="flex items-center gap-1.5">
          <span
            aria-hidden="true"
            className="h-3 w-3 rounded-[3px] bg-inverse-fg"
          />
          {t("usage.annualReport.craft.succeeded", { succeeded })}
        </span>
        <span className="flex items-center gap-1.5">
          <span
            aria-hidden="true"
            className={cn("h-3 w-3 rounded-[3px]", FAILED_ON_INVERSE)}
          />
          {t("usage.annualReport.craft.failed", { failed })}
        </span>
      </div>
    </div>
  );
}

interface CraftScreenProps {
  report: AnnualReportData;
  headingId: string;
}

export function CraftScreen({ report, headingId }: CraftScreenProps) {
  const { t } = useTranslation();
  const { int, compact, percent, fullDate } = useAnnualFormat();
  const { activity } = report;
  // 没有活动数据时外壳不登记这一屏
  if (!activity) return null;

  const { buildTests, commands, mcp } = activity;
  const stats = [
    {
      label: t("usage.annualReport.craft.commits"),
      value: activity.commits.succeeded,
      hint: t("usage.annualReport.craft.commitsHint"),
    },
    {
      label: t("usage.annualReport.craft.buildTests"),
      value: buildTests.total,
      hint:
        buildTests.successRate == null
          ? t("usage.annualReport.craft.resultUnknown")
          : t("usage.annualReport.craft.buildTestsHint", {
              rate: percent(buildTests.successRate, 1),
            }),
    },
    {
      label: t("usage.annualReport.craft.mcp"),
      value: mcp.total,
      hint:
        mcp.successRate == null
          ? t("usage.annualReport.craft.mcpHintUnknown", {
              servers: int(activity.mcpServers),
            })
          : t("usage.annualReport.craft.mcpHint", {
              servers: int(activity.mcpServers),
              rate: percent(mcp.successRate, 1),
            }),
    },
    {
      label: t("usage.annualReport.craft.skills"),
      value: activity.skill.total,
      hint: t("usage.annualReport.craft.skillsHint", {
        skills: int(activity.skills),
        rare: int(activity.skillsUsedOnceOrTwice),
      }),
    },
    {
      label: t("usage.annualReport.craft.subagents"),
      value: activity.subagents.total,
      hint: t("usage.annualReport.craft.subagentsHint"),
    },
  ];

  return (
    <div className="relative h-full">
      <ScreenLayout
        headingId={headingId}
        // 宽版：标题和大数字占左上，与右上角的卡片等高；紧凑版：排成一行
        titleClassName="flex h-[328px] flex-col justify-between pb-2 group-data-[density=compact]/report:h-auto group-data-[density=compact]/report:flex-row group-data-[density=compact]/report:items-baseline group-data-[density=compact]/report:justify-start group-data-[density=compact]/report:gap-2.5 group-data-[density=compact]/report:pb-0"
        title={
          <>
            <span>{t("usage.annualReport.craft.title")} </span>
            <HeroNumber
              value={int(commands.total)}
              className="gap-4 [--hero-size:178px] [--hero-width:590px] group-data-[density=compact]/report:gap-2.5 group-data-[density=compact]/report:[--hero-size:36px] group-data-[density=compact]/report:[--hero-width:300px]"
            >
              <span> {t("usage.annualReport.craft.commandsUnit")}</span>
            </HeroNumber>
          </>
        }
        note={t("usage.annualReport.craft.note", {
          date: fullDate(activity.from),
        })}
      >
        <div className="flex h-full flex-col justify-end pt-6 group-data-[density=compact]/report:flex-row group-data-[density=compact]/report:items-start group-data-[density=compact]/report:gap-8 group-data-[density=compact]/report:pt-4">
          {commands.successRate != null && (
            <div className="absolute right-0 top-0 group-data-[density=compact]/report:static">
              <ResultMatrix failed={failedPer100(commands)} />
            </div>
          )}
          <dl className="grid grid-cols-5 border-t border-border pt-5 group-data-[density=compact]/report:min-w-0 group-data-[density=compact]/report:flex-1 group-data-[density=compact]/report:grid-cols-1 group-data-[density=compact]/report:border-b group-data-[density=compact]/report:border-t-0 group-data-[density=compact]/report:pt-0">
            {stats.map((stat) => (
              <div
                key={stat.label}
                className="flex min-w-0 flex-col gap-1.5 border-l border-border px-4 first:border-l-0 first:pl-0 last:pr-0 group-data-[density=compact]/report:grid group-data-[density=compact]/report:h-[65px] group-data-[density=compact]/report:grid-cols-[minmax(0,1fr)_auto] group-data-[density=compact]/report:content-center group-data-[density=compact]/report:items-center group-data-[density=compact]/report:gap-x-4 group-data-[density=compact]/report:gap-y-0.5 group-data-[density=compact]/report:border-l-0 group-data-[density=compact]/report:border-t group-data-[density=compact]/report:px-0"
              >
                <dt className="text-[14px] leading-5 text-fg-2 group-data-[density=compact]/report:font-semibold group-data-[density=compact]/report:text-fg-1">
                  {stat.label}
                </dt>
                <dd className="text-[44px] font-bold leading-none tracking-[-0.02em] tabular-nums text-fg-1 group-data-[density=compact]/report:col-start-2 group-data-[density=compact]/report:row-span-2 group-data-[density=compact]/report:row-start-1 group-data-[density=compact]/report:text-[30px]">
                  {stat.value < 1_000_000
                    ? int(stat.value)
                    : compact(stat.value)}
                </dd>
                <dd className="text-[13px] leading-[1.45] text-fg-2 group-data-[density=compact]/report:text-[12px] group-data-[density=compact]/report:leading-[1.35]">
                  {stat.hint}
                </dd>
              </div>
            ))}
          </dl>
        </div>
      </ScreenLayout>
    </div>
  );
}
