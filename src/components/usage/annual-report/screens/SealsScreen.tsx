import { useTranslation } from "react-i18next";
import type {
  AnnualBadge,
  AnnualBadgeTier,
  AnnualMetricId,
  AnnualReportData,
} from "../annualReportTypes";
import { BadgeGlyph } from "./shared/BadgeGlyph";
import { ScreenLayout } from "./shared/ScreenLayout";
import { useAnnualFormat } from "./shared/useAnnualFormat";
import { useAnnualMetrics } from "./shared/useAnnualMetrics";

const LEGEND_TIERS: AnnualBadgeTier[] = [
  "prismatic",
  "gold",
  "silver",
  "bronze",
  "locked",
];

/** 卡片上有短写法的指标：`usage.annualReport.seals.brief.<metric>` */
const BRIEF_METRICS = new Set<AnnualMetricId>([
  "outputTokens",
  "activeWeeks",
  "cacheHitRate",
  "weekendShare",
  "regularModels",
  "regularTools",
  "multiToolDays",
  "subagents",
  "commands",
  "buildTests",
  "skills",
  "skillCalls",
  "mcpServers",
  "mcpCalls",
]);

function BadgeCard({ badge }: { badge: AnnualBadge }) {
  const { t } = useTranslation();
  const { percent } = useAnnualFormat();
  const { metricText, metricValue, metricGap } = useAnnualMetrics();
  const { current, next, tier, tierIndex } = badge;

  const name = t(`usage.annualReport.badges.${badge.id}`);
  const tierName = t(`usage.annualReport.tiers.${tier}`);
  const nextName = next && t(`usage.annualReport.tiers.${next.tier}`);

  // 卡片窄：只写前两项，徽章名已经说明的部分用短写法；全文放 title
  const currentText = current
    .slice(0, 2)
    .map((item) =>
      BRIEF_METRICS.has(item.metric)
        ? t(`usage.annualReport.seals.brief.${item.metric}`, {
            value: metricValue(item),
          })
        : current.length > 1
          ? metricValue(item)
          : metricText(item),
    )
    .join(" · ");

  let status = t("usage.annualReport.seals.maxed");
  if (!badge.available) {
    status = t("usage.annualReport.seals.noData");
  } else if (next) {
    const { worst } = next;
    const gap = metricGap(worst);
    status =
      next.conditions.length > 1
        ? t("usage.annualReport.seals.toNextCondition", {
            tier: nextName,
            target: metricText({ ...worst, value: worst.target }),
            gap,
          })
        : t("usage.annualReport.seals.toNext", { tier: nextName, gap });
  }

  return (
    <li className="grid h-[84px] grid-cols-[60px_minmax(0,1fr)] items-center gap-[18px] border-t border-border group-data-[density=compact]/report:h-[74px] group-data-[density=compact]/report:grid-cols-[48px_minmax(0,1fr)] group-data-[density=compact]/report:gap-2.5">
      <BadgeGlyph id={badge.id} tier={tier} className="justify-self-center" />
      <div className="flex min-w-0 flex-col gap-[5px] group-data-[density=compact]/report:gap-[3px]">
        <div className="flex items-baseline justify-between gap-2.5 whitespace-nowrap leading-5 group-data-[density=compact]/report:gap-1.5 group-data-[density=compact]/report:leading-[17px]">
          <h3 className="text-[15px] font-semibold text-fg-1 group-data-[density=compact]/report:text-[13px]">
            {name}
          </h3>
          <span
            title={current.map(metricText).join(" · ")}
            className="truncate text-[13px] tabular-nums text-fg-2 group-data-[density=compact]/report:text-[11px]"
          >
            {currentText}
          </span>
        </div>
        <div className="flex items-center gap-2.5 group-data-[density=compact]/report:gap-2">
          <span className="min-w-10 shrink-0 text-[13px] font-bold leading-4 text-fg-1 group-data-[density=compact]/report:text-[12px]">
            {tierName}
          </span>
          <div
            role="progressbar"
            aria-label={name}
            aria-valuemin={0}
            aria-valuemax={4}
            aria-valuenow={tierIndex + (next?.progress ?? 0)}
            aria-valuetext={
              next
                ? t("usage.annualReport.seals.progress", {
                    tier: tierName,
                    next: nextName,
                    percent: percent(next.progress),
                  })
                : `${tierName}, ${status}`
            }
            className="flex flex-1 gap-[3px]"
          >
            {[0, 1, 2, 3].map((segment) => {
              const fill =
                segment < tierIndex
                  ? 1
                  : segment === tierIndex
                    ? (next?.progress ?? 0)
                    : 0;
              return (
                <span
                  key={segment}
                  className="h-1.5 flex-1 overflow-hidden rounded-[3px] bg-selected"
                >
                  <span
                    className="block h-full bg-fg-1"
                    style={{ width: `${fill * 100}%` }}
                  />
                </span>
              );
            })}
          </div>
        </div>
        <p className="text-[13px] leading-[1.3] text-fg-2 group-data-[density=compact]/report:text-[11px] group-data-[density=compact]/report:leading-[1.2]">
          {status}
        </p>
      </div>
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
      <div className="flex h-full flex-col justify-between pt-2 group-data-[density=compact]/report:pt-1">
        <p className="text-[13px] leading-5 text-fg-2 group-data-[density=compact]/report:text-[11px] group-data-[density=compact]/report:leading-4">
          {t("usage.annualReport.seals.hint")}
        </p>
        <ul className="grid grid-cols-3 gap-x-11 border-b border-border group-data-[density=compact]/report:gap-x-6">
          {showcase.map((badge) => (
            <BadgeCard key={badge.id} badge={badge} />
          ))}
        </ul>
        <div className="flex items-end justify-between gap-12 group-data-[density=compact]/report:gap-6">
          <div className="flex min-w-0 flex-col gap-2.5 group-data-[density=compact]/report:gap-1">
            <ul className="flex flex-wrap items-center gap-x-[22px] gap-y-1 pl-[5px] group-data-[density=compact]/report:gap-x-3.5">
              {LEGEND_TIERS.map((tier) => (
                <li
                  key={tier}
                  className="flex items-center gap-2 whitespace-nowrap text-[14px] font-semibold tabular-nums text-fg-1 group-data-[density=compact]/report:gap-1.5 group-data-[density=compact]/report:text-[12px]"
                >
                  <BadgeGlyph
                    tier={tier}
                    className="group-data-[density=compact]/report:h-4 group-data-[density=compact]/report:w-4"
                  />
                  {t(`usage.annualReport.tiers.${tier}`)} {tierCounts[tier]}
                </li>
              ))}
            </ul>
            <p className="text-[13px] leading-[1.4] text-fg-2 group-data-[density=compact]/report:text-[11px]">
              {t("usage.annualReport.seals.shown", {
                total,
                shown: showcase.length,
              })}
            </p>
          </div>
          <div className="flex w-[380px] shrink-0 flex-col gap-2 group-data-[density=compact]/report:w-[270px] group-data-[density=compact]/report:gap-1.5">
            <div className="flex items-baseline justify-between gap-3 whitespace-nowrap text-[14px] tabular-nums group-data-[density=compact]/report:text-[12px]">
              <span className="font-bold text-fg-1">{int(level.xp)} XP</span>
              <span className="text-fg-2">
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
              className="h-2 overflow-hidden rounded bg-selected"
            >
              <div
                className="h-full rounded bg-fg-1"
                style={{ width: `${level.progress * 100}%` }}
              />
            </div>
          </div>
        </div>
      </div>
    </ScreenLayout>
  );
}
