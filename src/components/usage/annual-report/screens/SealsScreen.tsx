import { useLayoutEffect, useRef, useState, type CSSProperties } from "react";
import { useTranslation } from "react-i18next";
import { cn } from "@/lib/utils";
import type {
  AnnualBadge,
  AnnualBadgeId,
  AnnualReportData,
} from "../annualReportTypes";
import { BadgeGlyph } from "./shared/BadgeGlyph";
import { ScreenLayout } from "./shared/ScreenLayout";
import { useAnnualFormat } from "./shared/useAnnualFormat";
import { useAnnualMetrics } from "./shared/useAnnualMetrics";

/** 印章最小边长 */
const MIN_SEAL = 36;

/** 一行最多几枚：12 枚以内排 6 列，再多排 8 列 */
const columnsFor = (count: number) => (count <= 12 ? 6 : 8);

interface BadgeItemProps {
  badge: AnnualBadge;
  active: boolean;
  onActivate: () => void;
}

function BadgeItem({ badge, active, onActivate }: BadgeItemProps) {
  const { t } = useTranslation();
  const { metricText } = useAnnualMetrics();
  const [main] = badge.current;

  return (
    <li
      onMouseEnter={onActivate}
      onClick={onActivate}
      className="flex w-[calc(100%/var(--cols))] min-w-0 cursor-pointer flex-col items-center px-1 text-center"
    >
      <BadgeGlyph id={badge.id} tier={badge.tier} />
      <h3 className="mt-2.5 text-[15px] font-bold leading-[1.4] group-data-[density=compact]/report:mt-2 group-data-[density=compact]/report:text-[14px]">
        <button
          type="button"
          aria-pressed={active}
          onFocus={onActivate}
          className={cn(
            "rounded-sm underline-offset-4 outline-none focus-visible:ring-2 focus-visible:ring-[var(--ar-ink)]",
            active && "underline decoration-2",
          )}
        >
          {t(`usage.annualReport.badges.${badge.id}`)}
        </button>
      </h3>
      {/* 这行要自己把话说完整：徽章名是玩梗，补不了语境。不用等宽字，8 列时少折行 */}
      <p className="mt-1 text-balance text-[13px] leading-[1.35] group-data-[density=compact]/report:mt-0.5 group-data-[density=compact]/report:text-[12px]">
        {metricText(main)}
      </p>
    </li>
  );
}

interface SealsScreenProps {
  report: AnnualReportData;
  headingId: string;
}

export function SealsScreen({ report, headingId }: SealsScreenProps) {
  const { t, i18n } = useTranslation();
  const { int } = useAnnualFormat();
  const { metricText } = useAnnualMetrics();
  const { showcase, lit, level } = report.badges;
  const [activeId, setActiveId] = useState<AnnualBadgeId | null>(null);
  // 默认选中第一枚，底下的说明区不留空
  const active = showcase.find((badge) => badge.id === activeId) ?? showcase[0];
  const cols = columnsFor(showcase.length);
  const rows = Math.ceil(showcase.length / cols);

  // 文字折行多的语言放不下时，把印章缩到刚好放下；缩到底还不够就滚动
  const listRef = useRef<HTMLUListElement>(null);
  const [shrink, setShrink] = useState(0);
  useLayoutEffect(() => {
    const list = listRef.current;
    if (!list || typeof ResizeObserver === "undefined") return;
    const fit = () => {
      // 列宽不随印章变，所以文字高度固定，按行数平摊一次就准
      const items = [...list.children] as HTMLElement[];
      const seal = items[0]?.querySelector<HTMLElement>("span");
      if (!seal) return;
      const top = items[0].getBoundingClientRect().top;
      const bottom = Math.max(
        ...items.map((item) => item.getBoundingClientRect().bottom),
      );
      // 有富余时是负数，窗口拉大后印章能长回去
      const overflow = bottom - top - list.clientHeight;
      setShrink((current) => {
        const spare = seal.offsetHeight - MIN_SEAL;
        const next = Math.ceil(current + overflow / rows);
        return Math.max(0, Math.min(next, current + spare));
      });
    };
    fit();
    const observer = new ResizeObserver(fit);
    observer.observe(list);
    return () => observer.disconnect();
  }, [rows, showcase.length, i18n.language]);

  return (
    <ScreenLayout
      headingId={headingId}
      title={t("usage.annualReport.seals.title", {
        lit,
        level: level.level,
        title: t(`usage.annualReport.titles.${level.titleId}`),
      })}
      note={t("usage.annualReport.seals.note", { xp: int(level.xp) })}
    >
      {/* --seal 是印章边长：行数越多越小，窗口矮了也跟着缩 */}
      <div
        style={
          {
            "--cols": cols,
            "--rows": rows,
            "--shrink": `${shrink}px`,
          } as CSSProperties
        }
        className="flex h-full flex-col gap-3 pt-3 [--seal:max(36px,min(calc((min(100vh,900px)-250px)/var(--rows)-78px),104px)-var(--shrink))] group-data-[density=compact]/report:gap-2 group-data-[density=compact]/report:[--seal:max(36px,min(calc((100vh-230px)/var(--rows)-66px),92px)-var(--shrink))]"
      >
        <ul
          ref={listRef}
          className="flex min-h-0 flex-1 flex-wrap justify-center gap-y-4 overflow-y-auto [align-content:safe_center] group-data-[density=compact]/report:gap-y-2.5"
        >
          {showcase.map((badge) => (
            <BadgeItem
              key={badge.id}
              badge={badge}
              active={badge.id === active?.id}
              onActivate={() => setActiveId(badge.id)}
            />
          ))}
        </ul>
        {/* 只说点亮的这一档要什么、你做到了多少，不提更高的档 */}
        <div
          aria-live="polite"
          className="shrink-0 border-t-2 border-[var(--ar-rule)] pt-4 text-[15px] leading-[1.6] group-data-[density=compact]/report:pt-3 group-data-[density=compact]/report:text-[13px] group-data-[density=compact]/report:leading-[1.5]"
        >
          {active && (
            <>
              <p>
                <span className="font-bold">
                  {t(`usage.annualReport.badges.${active.id}`)} ·{" "}
                  {t(`usage.annualReport.tiers.${active.tier}`)}
                </span>{" "}
                {t("usage.annualReport.seals.bar", {
                  targets: active.earned
                    .map((item) => metricText({ ...item, value: item.target }))
                    .join(" · "),
                })}
              </p>
              <p>
                {t("usage.annualReport.seals.yours", {
                  values: active.earned.map(metricText).join(" · "),
                })}
              </p>
            </>
          )}
        </div>
      </div>
    </ScreenLayout>
  );
}
