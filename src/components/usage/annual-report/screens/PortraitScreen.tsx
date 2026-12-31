import { useState } from "react";
import { useTranslation } from "react-i18next";
import { cn } from "@/lib/utils";
import type {
  AnnualAdvice,
  AnnualReportData,
  AnnualTone,
} from "../annualReportTypes";
import { ScreenLayout } from "./shared/ScreenLayout";
import { useAnnualMetrics } from "./shared/useAnnualMetrics";

const TONES: AnnualTone[] = ["neutral", "roast"];

interface AdviceSectionProps {
  label: string;
  items: AnnualAdvice[];
  /** 宜是实底，忌是线框 */
  solid?: boolean;
}

function AdviceSection({ label, items, solid }: AdviceSectionProps) {
  const { copyText, metricText } = useAnnualMetrics();
  if (items.length === 0) return null;
  return (
    <section className="grid grid-cols-[64px_minmax(0,1fr)] gap-[22px] group-data-[density=compact]/report:grid-cols-[52px_minmax(0,1fr)] group-data-[density=compact]/report:gap-4">
      <h3
        className={cn(
          "mt-1.5 flex h-16 w-16 items-center justify-center rounded-[17px] font-bold leading-none group-data-[density=compact]/report:h-[52px] group-data-[density=compact]/report:w-[52px] group-data-[density=compact]/report:rounded-[14px]",
          // 中文是一个字，其他语言是一个词
          label.length === 1
            ? "text-[30px] group-data-[density=compact]/report:text-[24px]"
            : label.length <= 3
              ? "text-[20px] group-data-[density=compact]/report:text-[17px]"
              : "text-[15px] group-data-[density=compact]/report:text-[13px]",
          solid
            ? "bg-inverse text-inverse-fg"
            : "border-[1.5px] border-fg-1 text-fg-1",
        )}
      >
        {label}
      </h3>
      <ul className="border-b border-border">
        {items.map((item) => (
          <li
            key={item.id}
            className="flex flex-col gap-1 border-t border-border py-[13px] group-data-[density=compact]/report:gap-0.5 group-data-[density=compact]/report:py-2"
          >
            <span className="text-[19px] font-semibold leading-[1.35] text-fg-1 group-data-[density=compact]/report:text-[14px]">
              {copyText(item.text)}
            </span>
            <span className="text-[13px] leading-[1.4] tabular-nums text-fg-2 group-data-[density=compact]/report:text-[12px]">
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
  const { t } = useTranslation();
  const { copyText, metricText } = useAnnualMetrics();
  const [tone, setTone] = useState<AnnualTone>("neutral");
  const { clauses, evidence, dos, donts } = report.persona;
  const { level } = report.badges;
  const hasAdvice = dos.length + donts.length > 0;

  const join = (kind: "headline" | "detail") => {
    const [first, second] = clauses.map((clause) =>
      copyText(clause[kind][tone]),
    );
    return second
      ? t(`usage.annualReport.portrait.${kind}Join`, { first, second })
      : first;
  };

  return (
    <div className="relative h-full pt-[64px] group-data-[density=compact]/report:pt-[46px]">
      <div
        role="group"
        aria-label={t("usage.annualReport.portrait.tone")}
        className="absolute left-0 top-0 flex gap-[3px] rounded-panel bg-subtle p-[3px]"
      >
        {TONES.map((value) => (
          <button
            key={value}
            type="button"
            aria-pressed={tone === value}
            onClick={() => setTone(value)}
            className={cn(
              "h-11 rounded-[7px] px-[22px] text-[15px] font-semibold outline-none transition-colors focus-visible:ring-2 focus-visible:ring-ring group-data-[density=compact]/report:h-8 group-data-[density=compact]/report:px-4 group-data-[density=compact]/report:text-[13px]",
              tone === value
                ? "bg-inverse text-inverse-fg"
                : "text-fg-2 hover:text-fg-1",
            )}
          >
            {t(`usage.annualReport.portrait.${value}`)}
          </button>
        ))}
      </div>
      <ScreenLayout
        headingId={headingId}
        titleClassName={cn(
          "leading-[1.25]",
          hasAdvice &&
            "pr-[564px] group-data-[density=compact]/report:pr-[404px]",
        )}
        title={join("headline")}
        note={t("usage.annualReport.portrait.note")}
      >
        <div
          className={cn(
            "flex h-full flex-col justify-between gap-4 pt-3 group-data-[density=compact]/report:pt-2",
            hasAdvice &&
              "pr-[564px] group-data-[density=compact]/report:pr-[404px]",
          )}
        >
          <div className="flex flex-col items-start gap-3.5 group-data-[density=compact]/report:gap-2.5">
            <p className="max-w-[30em] text-balance text-[17px] leading-[1.55] text-fg-2 group-data-[density=compact]/report:text-[14px]">
              {/* 「0–5 点」中间不换行 */}
              {join("detail").replace(/(\d)–(?=\d)/g, "$1–\u2060")}
            </p>
            {tone === "roast" && (
              <ul className="flex flex-wrap gap-2 group-data-[density=compact]/report:gap-1.5">
                {evidence.map((item) => (
                  <li
                    key={item.metric}
                    className="rounded-control border border-border-strong px-2.5 py-1 text-[13px] leading-[1.4] tabular-nums text-fg-2 group-data-[density=compact]/report:px-2 group-data-[density=compact]/report:py-0.5 group-data-[density=compact]/report:text-[12px]"
                  >
                    {metricText(item)}
                  </li>
                ))}
              </ul>
            )}
          </div>
          <div className="flex flex-col gap-3 group-data-[density=compact]/report:gap-2">
            <div className="flex items-baseline gap-5 whitespace-nowrap group-data-[density=compact]/report:gap-3.5">
              <span className="-ml-1 text-[116px] font-extrabold leading-[0.8] tracking-[-0.045em] text-action-hover dark:text-action-text group-data-[density=compact]/report:text-[84px]">
                Lv.{level.level}
              </span>
              <span className="text-[34px] font-bold leading-none tracking-[-0.02em] text-fg-1 group-data-[density=compact]/report:text-[24px]">
                {t(`usage.annualReport.titles.${level.titleId}`)}
              </span>
            </div>
            <p className="text-[13px] leading-[1.5] text-fg-2 group-data-[density=compact]/report:text-[12px]">
              {t("usage.annualReport.portrait.levelHint")}
            </p>
          </div>
        </div>
        {hasAdvice && (
          <div className="absolute bottom-[68px] right-0 top-0 flex w-[500px] flex-col justify-center gap-8 group-data-[density=compact]/report:bottom-[52px] group-data-[density=compact]/report:w-[376px] group-data-[density=compact]/report:gap-5">
            <AdviceSection
              solid
              label={t("usage.annualReport.portrait.do")}
              items={dos}
            />
            <AdviceSection
              label={t("usage.annualReport.portrait.dont")}
              items={donts}
            />
          </div>
        )}
      </ScreenLayout>
    </div>
  );
}
