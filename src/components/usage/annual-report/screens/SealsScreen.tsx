import { useTranslation } from "react-i18next";
import type {
  AnnualBadge,
  AnnualBadgeCondition,
  AnnualBadgeTier,
  AnnualMetricId,
  AnnualMetricValue,
  AnnualReportData,
} from "../annualReportTypes";
import { BadgeGlyph } from "./shared/BadgeGlyph";
import { ScreenLayout } from "./shared/ScreenLayout";
import { useAnnualFormat } from "./shared/useAnnualFormat";
import { useAnnualMetrics } from "./shared/useAnnualMetrics";

const SUMMARY_TIERS: AnnualBadgeTier[] = [
  "prismatic",
  "gold",
  "silver",
  "bronze",
  "locked",
];

/** 只写数值看不懂的指标：`usage.annualReport.seals.brief.<metric>` 补上量词 */
const BRIEF_METRICS = new Set<AnnualMetricId>([
  "commands",
  "buildTests",
  "mcpServers",
  "regularModels",
  "regularTools",
  "subagents",
]);

/** 徽章名看不出数值指什么的指标：借用 `usage.annualReport.metrics.<metric>` 的说法 */
const NAMED_METRICS = new Set<AnnualMetricId>([
  "peakDayTokens",
  "multiToolDays",
]);

function BadgeItem({ badge }: { badge: AnnualBadge }) {
  const { t } = useTranslation();
  const { compact, int, percent } = useAnnualFormat();
  const { metricGap, metricText, metricValue } = useAnnualMetrics();
  const { current, next, tier } = badge;
  const tierText = (id: AnnualBadgeTier) => t(`usage.annualReport.tiers.${id}`);

  /** 印章下面只有一行：徽章名已说明是什么的只写数值 */
  const brief = (item: AnnualMetricValue) => {
    const value =
      item.unit === "tokens" ? compact(item.value) : metricValue(item);
    if (NAMED_METRICS.has(item.metric)) {
      return t(`usage.annualReport.metrics.${item.metric}`, { value });
    }
    return BRIEF_METRICS.has(item.metric)
      ? t(`usage.annualReport.seals.brief.${item.metric}`, { value })
      : value;
  };
  const bare = (unit: AnnualMetricValue["unit"], value: number) =>
    unit === "tokens"
      ? compact(value)
      : unit === "ratio"
        ? percent(value, 1)
        : int(value);
  const lockedText = ({ unit, value, gap }: AnnualBadgeCondition) =>
    t("usage.annualReport.seals.lockedGap", {
      value: bare(unit, value),
      // 比例向上取到 0.1%，免得写成差 0
      gap: bare(
        unit,
        unit === "ratio" ? Math.ceil(gap * 1000 - 1e-6) / 1000 : gap,
      ),
    });

  let value: string;
  let status: string;
  if (!badge.available) {
    value = t("usage.annualReport.seals.noData");
    status = value;
  } else {
    value =
      tier === "locked" && next ? lockedText(next.worst) : brief(current[0]);
    if (!next) {
      status = t("usage.annualReport.seals.maxed");
    } else {
      const { worst } = next;
      status =
        next.conditions.length > 1
          ? t("usage.annualReport.seals.toNextCondition", {
              tier: tierText(next.tier),
              target: metricText({ ...worst, value: worst.target }),
              gap: metricGap(worst),
            })
          : t("usage.annualReport.seals.toNext", {
              tier: tierText(next.tier),
              gap: metricGap(worst),
            });
    }
  }

  return (
    <li
      title={[...current.map(metricText), status].join(" · ")}
      className="flex min-w-0 flex-col items-center text-center"
    >
      <BadgeGlyph id={badge.id} tier={tier} />
      <h3 className="mt-3 text-[15px] font-bold leading-[1.45] group-data-[density=compact]/report:mt-2 group-data-[density=compact]/report:text-[14px] group-data-[density=compact]/report:leading-[1.4]">
        {t(`usage.annualReport.badges.${badge.id}`)}
      </h3>
      {/* 一行放不下时在「·」后面换行 */}
      <p className="mt-1.5 flex flex-wrap justify-center gap-x-[1ch] font-mono text-[13px] leading-[1.35] group-data-[density=compact]/report:mt-0.5 group-data-[density=compact]/report:text-[12px]">
        <span className="whitespace-nowrap">{tierText(tier)} ·</span>
        <span>{value}</span>
      </p>
      {badge.available && <p className="sr-only">{status}</p>}
    </li>
  );
}

interface SealsScreenProps {
  report: AnnualReportData;
  headingId: string;
}

export function SealsScreen({ report, headingId }: SealsScreenProps) {
  const { t } = useTranslation();
  const { int, percent } = useAnnualFormat();
  const { showcase, total, lit, tierCounts, level } = report.badges;

  return (
    <ScreenLayout
      headingId={headingId}
      title={t("usage.annualReport.seals.title", {
        lit,
        level: level.level,
        title: t(`usage.annualReport.titles.${level.titleId}`),
      })}
      note={t("usage.annualReport.seals.note")}
    >
      {/* --seal 是印章边长：1200×750 时 104、900×600 时 92，窗口矮了跟着缩 */}
      <div className="flex h-full flex-col gap-3 pt-3 [--seal:min(calc(min(100vh,900px)*0.2-46px),128px)] group-data-[density=compact]/report:gap-2 group-data-[density=compact]/report:[--seal:min(calc(100vh*0.65-298px),92px)]">
        <ul className="my-auto grid grid-cols-6 gap-x-5 gap-y-6 group-data-[density=compact]/report:gap-x-2 group-data-[density=compact]/report:gap-y-3">
          {showcase.map((badge) => (
            <BadgeItem key={badge.id} badge={badge} />
          ))}
        </ul>
        <div className="flex items-end justify-between gap-12 border-t-2 border-[var(--ar-rule)] pt-4 text-[15px] leading-[1.6] group-data-[density=compact]/report:gap-8 group-data-[density=compact]/report:pt-3 group-data-[density=compact]/report:text-[13px] group-data-[density=compact]/report:leading-[1.5]">
          <div className="min-w-0">
            <p>
              {t("usage.annualReport.seals.summary", {
                total,
                tiers: SUMMARY_TIERS.map(
                  (tier) =>
                    `${t(`usage.annualReport.tiers.${tier}`)} ${tierCounts[tier]}`,
                ).join(" · "),
              })}
            </p>
            <p>
              {t("usage.annualReport.seals.shown", { shown: showcase.length })}
            </p>
          </div>
          <div className="flex w-[460px] shrink-0 flex-col gap-2 group-data-[density=compact]/report:w-[360px] group-data-[density=compact]/report:gap-1.5">
            <div className="flex justify-between gap-3 whitespace-nowrap">
              <span className="font-bold">{int(level.xp)} XP</span>
              <span>
                {t("usage.annualReport.seals.levelUp", {
                  xp: int(level.xpToNext),
                  level: level.level + 1,
                  title: t(`usage.annualReport.titles.${level.nextTitleId}`),
                })}
              </span>
            </div>
            <div
              role="progressbar"
              aria-label={t("usage.annualReport.seals.levelProgress")}
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={Math.round(level.progress * 100)}
              aria-valuetext={percent(level.progress)}
              className="h-3.5 border-2 border-[var(--ar-ink)] text-[color:var(--ar-ink)] dark:border-[var(--ar-yellow)] dark:text-[color:var(--ar-yellow)]"
            >
              <div
                className="h-full bg-current"
                style={{ width: `${level.progress * 100}%` }}
              />
            </div>
          </div>
        </div>
      </div>
    </ScreenLayout>
  );
}
