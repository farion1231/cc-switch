import { useLayoutEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { cn } from "@/lib/utils";
import { PERSONA_HEADLINE_CLAUSES } from "../annualPersona";
import type {
  AnnualAdvice,
  AnnualReportData,
  AnnualTone,
} from "../annualReportTypes";
import { HeroNumber } from "./shared/HeroNumber";
import { ScreenLayout } from "./shared/ScreenLayout";
import { useAnnualMetrics } from "./shared/useAnnualMetrics";

const TONES: AnnualTone[] = ["neutral", "roast"];
/** 等级那一块至少留这么高，不够就少写一句说明 */
const MIN_LEVEL_HEIGHT = 96;

interface AdviceSectionProps {
  label: string;
  items: AnnualAdvice[];
  /** 圆章的底色和字色 */
  markClassName: string;
}

function AdviceSection({ label, items, markClassName }: AdviceSectionProps) {
  const { copyText, metricText } = useAnnualMetrics();
  if (items.length === 0) return null;
  return (
    <section className="flex min-h-0 gap-5 group-data-[density=compact]/report:gap-4">
      <h3
        className={cn(
          "flex h-[72px] w-[72px] shrink-0 items-center justify-center rounded-full font-bold leading-none group-data-[density=compact]/report:h-16 group-data-[density=compact]/report:w-16",
          // 中文是一个字，其他语言是一个词
          label.length === 1
            ? "text-[38px] group-data-[density=compact]/report:text-[34px]"
            : label.length <= 3
              ? "text-[22px] group-data-[density=compact]/report:text-[20px]"
              : "text-[15px] group-data-[density=compact]/report:text-[14px]",
          markClassName,
        )}
      >
        {label}
      </h3>
      <ul className="flex min-w-0 flex-1 flex-col border-b border-[var(--ar-rule)]">
        {items.map((item) => (
          // 行高照设计稿；窗口矮或文字长时，各行一起让出留白
          <li
            key={item.id}
            className="flex shrink basis-[70px] flex-col justify-center gap-1 border-t border-[var(--ar-rule)] py-1.5 group-data-[density=compact]/report:basis-[81px]"
          >
            <span className="text-[17px] font-bold leading-[1.4] group-data-[density=compact]/report:text-[16px] group-data-[density=compact]/report:leading-[1.35]">
              {copyText(item.text)}
            </span>
            <span className="font-mono text-[13px] leading-[1.35] text-[color:var(--ar-muted)]">
              {item.evidence.map(metricText).join(" · ")}
            </span>
          </li>
        ))}
      </ul>
    </section>
  );
}

interface PortraitScreenProps {
  report: AnnualReportData;
  headingId: string;
}

export function PortraitScreen({ report, headingId }: PortraitScreenProps) {
  const { t, i18n } = useTranslation();
  const { copyText, metricText } = useAnnualMetrics();
  const [tone, setTone] = useState<AnnualTone>("neutral");
  const { clauses, evidence, dos, donts } = report.persona;
  const { level } = report.badges;
  const hasAdvice = dos.length + donts.length > 0;
  // 右侧的宜 / 忌占 500 / 420 宽，左列让开
  const leftColumn =
    hasAdvice && "pr-[564px] group-data-[density=compact]/report:pr-[456px]";

  const headlines = clauses
    .slice(0, PERSONA_HEADLINE_CLAUSES)
    .map((clause) => copyText(clause.headline[tone]));
  const headline =
    headlines.length > 1
      ? t("usage.annualReport.portrait.headlineJoin", {
          first: headlines[0],
          second: headlines[1],
        })
      : headlines[0];
  // 说明把每一句都接上；放不下时从后面一句一句地去掉，标题用到的两句留着
  const bodyRef = useRef<HTMLDivElement>(null);
  const [shown, setShown] = useState(clauses.length);
  // 窗口大小一变就从全部句子重新量起
  const [measure, setMeasure] = useState(0);
  useLayoutEffect(() => {
    const body = bodyRef.current;
    if (!body || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => setMeasure((n) => n + 1));
    observer.observe(body);
    return () => observer.disconnect();
  }, []);
  useLayoutEffect(() => {
    setShown(clauses.length);
  }, [clauses.length, tone, i18n.language, measure]);
  useLayoutEffect(() => {
    const body = bodyRef.current;
    if (!body || shown <= PERSONA_HEADLINE_CLAUSES) return;
    // 等级大字用的是剩下的高度：压得太矮就少写一句。jsdom 里量不出高度，不减
    const level = body.lastElementChild;
    if (!level || body.clientHeight === 0) return;
    if (level.getBoundingClientRect().height < MIN_LEVEL_HEIGHT) {
      setShown(shown - 1);
    }
  }, [shown, tone, i18n.language, measure]);
  const detail = clauses
    .slice(0, shown)
    .map((clause) => copyText(clause.detail[tone]))
    .reduce((first, second) =>
      t("usage.annualReport.portrait.detailJoin", { first, second }),
    );
  // 依据标签跟着留下的句子走，估算金额一直留着
  const chips = evidence.filter(
    (_, index) => index < shown || index >= clauses.length,
  );

  return (
    <div className="relative h-full pt-16 group-data-[density=compact]/report:pt-14">
      <div
        role="group"
        aria-label={t("usage.annualReport.portrait.tone")}
        className="absolute left-0 top-0 flex"
      >
        {TONES.map((value) => (
          <button
            key={value}
            type="button"
            aria-pressed={tone === value}
            onClick={() => setTone(value)}
            className={cn(
              // 焦点框要压在相邻按钮上面
              "h-11 border-2 border-[var(--ar-ink)] px-[18px] text-[15px] font-bold underline-offset-4 hover:underline focus-visible:relative [&+&]:-ml-0.5 group-data-[density=compact]/report:h-[38px]",
              tone === value &&
                "bg-[var(--ar-ink)] text-[color:var(--ar-paper)]",
            )}
          >
            {t(`usage.annualReport.portrait.${value}`)}
          </button>
        ))}
      </div>
      <ScreenLayout
        headingId={headingId}
        titleClassName={cn("leading-[1.25]", leftColumn)}
        title={headline}
        note={hasAdvice ? t("usage.annualReport.portrait.note") : null}
      >
        <div
          ref={bodyRef}
          className={cn(
            "flex h-full flex-col gap-4 pt-3.5 group-data-[density=compact]/report:gap-2.5 group-data-[density=compact]/report:pt-2.5",
            leftColumn,
          )}
        >
          <p className="max-w-[30em] text-[17px] leading-[1.7] group-data-[density=compact]/report:text-[15px] group-data-[density=compact]/report:leading-[1.5]">
            {/* 「0–5 点」整个不拆行 */}
            {detail.replace(/(\d)–(\d+) /g, "$1–\u2060$2\u00a0")}
          </p>
          {tone === "roast" && (
            <ul className="flex flex-wrap gap-2 group-data-[density=compact]/report:gap-1.5">
              {chips.map((item) => (
                <li
                  key={item.metric}
                  className="border border-[var(--ar-ink)] px-2 py-1 font-mono text-[13px] leading-[1.35] group-data-[density=compact]/report:px-[7px] group-data-[density=compact]/report:py-[3px] group-data-[density=compact]/report:text-[12px]"
                >
                  {metricText(item)}
                </li>
              ))}
            </ul>
          )}
          {/* 等级的大字用掉剩下的高度，文案越长字越小 */}
          <div className="flex min-h-[72px] flex-1 items-end gap-6 [container-type:size] group-data-[density=compact]/report:gap-[18px]">
            <div className="flex shrink-0 items-baseline gap-2 font-bold text-[color:var(--ar-hero)]">
              <span className="text-[min(64px,45cqh)] leading-[0.8] [font-family:var(--ar-display)]">
                Lv.
              </span>
              <HeroNumber
                value={String(level.level)}
                className="[--hero-size:min(220px,120cqh)] [--hero-width:190px] group-data-[density=compact]/report:[--hero-size:min(250px,120cqh)] group-data-[density=compact]/report:[--hero-width:110px]"
              />
            </div>
            <div className="flex min-w-0 flex-col gap-1.5 pb-1 group-data-[density=compact]/report:gap-1">
              <p className="text-[28px] font-bold leading-[1.3] group-data-[density=compact]/report:text-[26px]">
                {t(`usage.annualReport.titles.${level.titleId}`)}
              </p>
              <p className="max-w-[19em] text-balance text-[14px] leading-[1.5] text-[color:var(--ar-muted)] group-data-[density=compact]/report:text-[13px] group-data-[density=compact]/report:leading-[1.4]">
                {t("usage.annualReport.portrait.levelHint")}
              </p>
            </div>
          </div>
        </div>
        {hasAdvice && (
          <div className="absolute bottom-[68px] right-0 top-0 flex w-[500px] flex-col gap-[22px] group-data-[density=compact]/report:bottom-[54px] group-data-[density=compact]/report:w-[420px] group-data-[density=compact]/report:justify-between group-data-[density=compact]/report:gap-3">
            <AdviceSection
              label={t("usage.annualReport.portrait.do")}
              items={dos}
              markClassName="bg-[var(--ar-red)] text-[color:var(--ar-cream)] dark:text-[color:var(--ar-black)]"
            />
            <AdviceSection
              label={t("usage.annualReport.portrait.dont")}
              items={donts}
              markClassName="bg-[var(--ar-ink)] text-[color:var(--ar-paper)]"
            />
          </div>
        )}
      </ScreenLayout>
    </div>
  );
}
