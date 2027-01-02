import { useTranslation } from "react-i18next";
import type {
  AnnualActivityCount,
  AnnualReportData,
} from "../annualReportTypes";
import { ScreenLayout } from "./shared/ScreenLayout";
import { useAnnualFormat } from "./shared/useAnnualFormat";

/** 每 100 条里失败几条；只要有失败或成功就至少占一格，不四舍五入成 0 */
function failedPer100({ succeeded, failed }: AnnualActivityCount): number {
  if (failed === 0) return 0;
  if (succeeded === 0) return 100;
  const rounded = Math.round((failed / (succeeded + failed)) * 100);
  return Math.min(99, Math.max(1, rounded));
}

const SUCCEEDED = "bg-[var(--ar-ink)] dark:bg-[var(--ar-cream)]";
const FAILED = "bg-[var(--ar-red)]";

function ResultMatrix({ failed }: { failed: number }) {
  const { t } = useTranslation();
  const succeeded = 100 - failed;
  const legend = [
    {
      color: SUCCEEDED,
      text: t("usage.annualReport.craft.succeeded", { succeeded }),
    },
    { color: FAILED, text: t("usage.annualReport.craft.failed", { failed }) },
  ];
  return (
    <div className="flex w-[var(--matrix)] shrink-0 flex-col gap-3.5 group-data-[density=compact]/report:gap-3">
      <div
        role="img"
        aria-label={t("usage.annualReport.craft.matrixLabel", {
          succeeded,
          failed,
        })}
        className="grid h-[var(--matrix)] grid-cols-10 grid-rows-10 gap-1.5 group-data-[density=compact]/report:gap-[5px]"
      >
        {Array.from({ length: 100 }, (_, index) => (
          <span
            key={index}
            className={index < succeeded ? SUCCEEDED : FAILED}
          />
        ))}
      </div>
      {/* 比 100 格宽时伸到右侧列表下面，不换行：矮窗口里换行会挤到页脚 */}
      <div className="flex w-max gap-x-6 text-[14px] leading-5 group-data-[density=compact]/report:gap-x-5 group-data-[density=compact]/report:text-[13px] group-data-[density=compact]/report:leading-[18px]">
        {legend.map(({ color, text }) => (
          <span key={color} className="flex items-center gap-2">
            <span
              aria-hidden="true"
              className={`h-3.5 w-3.5 shrink-0 ${color}`}
            />
            {text}
          </span>
        ))}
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
    <ScreenLayout
      headingId={headingId}
      title={t("usage.annualReport.craft.title", {
        commands: int(commands.total),
      })}
      note={t("usage.annualReport.craft.note", {
        date: fullDate(activity.from),
      })}
    >
      {/* --matrix 是 100 格的边长，右侧五行和它等高。1200×750 时 394、900×600 时 340，
          随窗口伸缩，留出图例和页脚的高度 */}
      <div className="flex items-start gap-16 pt-7 [--matrix:min(calc(min(100vh,900px)-356px),480px)] group-data-[density=compact]/report:gap-9 group-data-[density=compact]/report:pt-4 group-data-[density=compact]/report:[--matrix:min(calc(100vh-260px),calc(100vw-545px),440px)]">
        {commands.successRate != null && (
          <ResultMatrix failed={failedPer100(commands)} />
        )}
        <dl className="grid h-[var(--matrix)] min-w-0 flex-1 grid-rows-5 border-b border-[var(--ar-rule)]">
          {stats.map((stat) => (
            <div
              key={stat.label}
              className="grid grid-cols-[128px_144px_minmax(0,1fr)] items-center gap-x-4 border-t border-[var(--ar-rule)] group-data-[density=compact]/report:grid-cols-[minmax(0,1fr)_auto] group-data-[density=compact]/report:content-center group-data-[density=compact]/report:gap-y-[3px]"
            >
              <dt className="text-[16px] font-bold leading-[1.3] group-data-[density=compact]/report:leading-[1.4]">
                {stat.label}
              </dt>
              <dd className="whitespace-nowrap text-[40px] font-bold leading-none text-[color:var(--ar-hero)] [font-family:var(--ar-display)] group-data-[density=compact]/report:col-start-2 group-data-[density=compact]/report:row-span-2 group-data-[density=compact]/report:row-start-1 group-data-[density=compact]/report:text-[44px]">
                {stat.value < 1_000_000 ? int(stat.value) : compact(stat.value)}
              </dd>
              <dd className="text-[14px] leading-[1.5] group-data-[density=compact]/report:col-start-1 group-data-[density=compact]/report:text-[13px] group-data-[density=compact]/report:leading-[1.35]">
                {stat.hint}
              </dd>
            </div>
          ))}
        </dl>
      </div>
    </ScreenLayout>
  );
}
