import { useId, useState, type ReactNode } from "react";
import { useMutation } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import {
  Bar,
  BarChart,
  CartesianGrid,
  ResponsiveContainer,
  Tooltip,
  XAxis,
  YAxis,
} from "recharts";
import { ChartColumn } from "lucide-react";
import { PageTabs } from "@/components/ui/page-tabs";
import { Button } from "@/components/ui/button";
import { usageApi } from "@/lib/api/usage";
import { cn } from "@/lib/utils";
import type { HermesModelTokens } from "@/types/usage";
import { fmtInt } from "./format";
import { usageTable } from "./usageTable";

const dayMs = 86_400_000;
const dailyCell = cn(usageTable.td, "px-2 first:ps-2 last:pe-2");
const dailyValue = cn(dailyCell, "whitespace-normal [overflow-wrap:anywhere]");
const dayNumber = (date: string) => Date.parse(date) / dayMs;
const formatDay = (day: number) =>
  new Date(day * dayMs).toISOString().slice(0, 10);

export function HermesDailyTokens({
  profile,
  allProfiles,
  matches,
  locale,
  cumulativeUnavailable,
  canRead,
  overview,
  cumulative,
}: {
  profile: string | null;
  allProfiles: boolean;
  matches: (row: HermesModelTokens) => boolean;
  locale: string;
  cumulativeUnavailable: number;
  canRead: boolean;
  overview: ReactNode;
  cumulative: ReactNode;
}) {
  const { t } = useTranslation();
  const [from, setFrom] = useState("");
  const [to, setTo] = useState("");
  const [detail, setDetail] = useState<"models" | "daily">("models");
  const panelId = useId();
  const logNoteId = useId();
  const daily = useMutation({
    mutationFn: usageApi.getHermesDailyUsage,
    retry: false,
    networkMode: "always",
    onSuccess: (result) => {
      if (result.some(({ usage }) => usage?.days.length)) setDetail("daily");
    },
  });
  const result = daily.data;
  const readable = result?.flatMap(({ usage }) => (usage ? [usage] : [])) ?? [];
  const unavailable = (result?.length ?? 0) - readable.length;
  const days = new Map<string, Map<string, HermesModelTokens>>();
  let sourceTotal = 0;
  let assigned = 0;
  for (const usage of readable) {
    for (const source of usage.sources) {
      if (matches(source)) sourceTotal += source.totalTokens;
    }
    for (const { date, models } of usage.days) {
      for (const model of models) {
        if (!matches(model)) continue;
        assigned += model.totalTokens;
        const groups = days.get(date) ?? new Map<string, HermesModelTokens>();
        const key = JSON.stringify([model.model, model.billingProvider]);
        const group = groups.get(key);
        if (group) group.totalTokens += model.totalTokens;
        else groups.set(key, { ...model });
        days.set(date, groups);
      }
    }
  }
  // Only dated evidence can be put in a range. Coverage always uses the same
  // all-date, model/provider-filtered SQLite sources as the attributed tokens.
  const invalidRange = !!(from && to && from > to);
  const points = [...days.keys()].sort().flatMap((date) => {
    if (invalidRange || (from && date < from) || (to && date > to)) return [];
    const models = [...days.get(date)!.values()].sort(
      (a, b) => b.totalTokens - a.totalTokens,
    );
    return [
      {
        date,
        day: dayNumber(date),
        models,
        tokens: models.reduce((sum, row) => sum + row.totalTokens, 0),
      },
    ];
  });
  const inRange = points.reduce((sum, point) => sum + point.tokens, 0);
  const missing = readable.every(({ logs }) => logs === "missing");
  const limited = !missing && readable.some(({ logs }) => logs !== "scanned");
  const dateInputClass =
    "rounded-control border border-border bg-surface px-2 py-1";
  const fmt = (value: number) => fmtInt(value, locale);
  const hasRead = !!result || daily.isError;
  const visibleDetail = readable.length > 0 ? detail : "models";
  const noMatches = t(
    days.size > 0
      ? "usage.hermesUsage.daily.noRangeMatches"
      : "usage.hermesUsage.daily.noMatches",
  );
  return (
    <>
      <section className="shrink-0 overflow-hidden rounded-panel border border-border bg-surface">
        {overview}
        <div className="space-y-2 px-4 pb-4 pt-5 text-body">
          {canRead && (
            <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5">
              <Button
                type="button"
                variant="neutral"
                size="regular"
                disabled={daily.isPending}
                aria-describedby={
                  !hasRead && !daily.isPending ? logNoteId : undefined
                }
                onClick={() => daily.mutate({ profile, allProfiles })}
              >
                <ChartColumn aria-hidden="true" className="h-3.5 w-3.5" />
                {t(
                  hasRead
                    ? "usage.hermesUsage.daily.reload"
                    : "usage.hermesUsage.daily.load",
                )}
              </Button>
              {!hasRead && !daily.isPending && (
                <span id={logNoteId} className="text-caption text-fg-2">
                  {t("usage.hermesUsage.daily.logNote")}
                </span>
              )}
              {daily.isPending && (
                <span role="status" className="text-caption text-fg-2">
                  {t("common.loading")}
                </span>
              )}
            </div>
          )}
          {(cumulativeUnavailable > 0 || unavailable > 0) && (
            <div
              role="status"
              className="flex flex-wrap items-baseline gap-x-2 text-caption text-fg-2"
            >
              <span>{t("usage.hermesUsage.partialLabel")}</span>
              {cumulativeUnavailable > 0 && (
                <span>
                  {t("usage.hermesUsage.partialCumulative", {
                    count: cumulativeUnavailable,
                  })}
                </span>
              )}
              {unavailable > 0 && (
                <span>
                  {t("usage.hermesUsage.partialDaily", { count: unavailable })}
                </span>
              )}
            </div>
          )}
          {(daily.isError || (result && !readable.length)) && (
            <p role="status" className="text-fg-2">
              {t("usage.hermesUsage.daily.unavailable")}
            </p>
          )}
          {readable.length > 0 && (
            <>
              <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
                <span className="font-medium">
                  {t("usage.hermesUsage.daily.title")}
                </span>
                <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
                  <label className="flex flex-col gap-1 text-caption sm:flex-row sm:items-center sm:gap-2">
                    {t("usage.hermesUsage.daily.from")}
                    <input
                      type="date"
                      className={dateInputClass}
                      value={from}
                      onChange={(event) => setFrom(event.target.value)}
                    />
                  </label>
                  <label className="flex flex-col gap-1 text-caption sm:flex-row sm:items-center sm:gap-2">
                    {t("usage.hermesUsage.daily.to")}
                    <input
                      type="date"
                      className={dateInputClass}
                      value={to}
                      onChange={(event) => setTo(event.target.value)}
                    />
                  </label>
                </div>
                {!invalidRange && (
                  <span className="text-caption text-fg-2">
                    {t(
                      from || to
                        ? "usage.hermesUsage.daily.inRange"
                        : "usage.hermesUsage.daily.allDated",
                      { tokens: points.length ? fmt(inRange) : "—" },
                    )}
                  </span>
                )}
              </div>
              {missing && (
                <p role="status" className="text-caption text-fg-2">
                  {t("usage.hermesUsage.daily.missing")}
                </p>
              )}
              {invalidRange ? (
                <p role="alert">{t("usage.hermesUsage.daily.invalidRange")}</p>
              ) : points.length ? (
                <div role="img" aria-label={t("usage.hermesUsage.daily.chart")}>
                  <ResponsiveContainer width="100%" height={180}>
                    <BarChart
                      data={points}
                      margin={{ top: 8, right: 12, bottom: 0, left: 0 }}
                    >
                      <CartesianGrid
                        vertical={false}
                        stroke="var(--chart-grid)"
                      />
                      <XAxis
                        dataKey="day"
                        type="number"
                        domain={[
                          (from ? dayNumber(from) : points[0].day) - 0.5,
                          (to ? dayNumber(to) : points[points.length - 1].day) +
                            0.5,
                        ]}
                        ticks={points.map(({ day }) => day)}
                        tickFormatter={formatDay}
                        tick={{ fontSize: 11 }}
                        minTickGap={18}
                      />
                      <YAxis allowDecimals={false} tick={{ fontSize: 11 }} />
                      <Tooltip
                        labelFormatter={(day) => formatDay(Number(day))}
                        formatter={(tokens) => [
                          fmt(Number(tokens)),
                          t("usage.tokens"),
                        ]}
                      />
                      <Bar
                        dataKey="tokens"
                        maxBarSize={36}
                        fill="var(--chart-usage)"
                        isAnimationActive={false}
                      />
                    </BarChart>
                  </ResponsiveContainer>
                </div>
              ) : (
                !missing && <p className="text-fg-2">{noMatches}</p>
              )}
              <details className="text-caption text-fg-2">
                <summary className="cursor-pointer rounded-control focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring">
                  <span className="inline-flex max-w-[calc(100%-1rem)] flex-wrap gap-x-2 align-top">
                    <span>
                      {t("usage.hermesUsage.daily.coverage", {
                        assigned: fmt(assigned),
                        total: fmt(sourceTotal),
                      })}
                    </span>
                    <span>
                      {t("usage.hermesUsage.daily.unassigned", {
                        tokens: fmt(sourceTotal - assigned),
                      })}
                    </span>
                  </span>
                </summary>
                <p className="mt-1">
                  {t("usage.hermesUsage.daily.coverageScope")}
                </p>
                {limited && <p>{t("usage.hermesUsage.daily.limited")}</p>}
              </details>
            </>
          )}
        </div>
      </section>
      <section
        aria-label={t("usage.tabs.label")}
        className="flex shrink-0 flex-col overflow-hidden rounded-panel border border-border bg-surface"
      >
        <PageTabs<"models" | "daily">
          aria-label={t("usage.tabs.label")}
          className="h-11 pe-2 ps-4"
          idPrefix={panelId}
          controls={`${panelId}-panel`}
          items={[
            { value: "models", label: t("usage.hermesUsage.modelDetails") },
            {
              value: "daily",
              label: t("usage.hermesUsage.daily.details"),
              disabled: !readable.length,
            },
          ]}
          value={visibleDetail}
          onValueChange={setDetail}
        />
        <div
          role="tabpanel"
          id={`${panelId}-panel`}
          aria-labelledby={`${panelId}-${visibleDetail}`}
        >
          {visibleDetail === "models" ? (
            cumulative
          ) : !invalidRange && points.length ? (
            <div className={usageTable.scroller}>
              <table
                className={usageTable.table}
                aria-label={t("usage.hermesUsage.daily.title")}
              >
                <thead>
                  <tr className={usageTable.headRow}>
                    {[
                      "usage.hermesUsage.daily.date",
                      "usage.model",
                      "usage.hermesUsage.billingProvider",
                      "usage.tokens",
                    ].map((label) => (
                      <th
                        key={label}
                        scope="col"
                        className={cn(
                          usageTable.th,
                          "whitespace-normal px-2 first:ps-2 last:pe-2",
                        )}
                      >
                        {t(label)}
                      </th>
                    ))}
                  </tr>
                </thead>
                <tbody>
                  {points.flatMap(({ date, models }) =>
                    models.map((row) => (
                      <tr
                        key={JSON.stringify([
                          date,
                          row.model,
                          row.billingProvider,
                        ])}
                        className={usageTable.row}
                      >
                        <td className={dailyCell}>{date}</td>
                        <td className={dailyValue}>{row.model || "—"}</td>
                        <td className={dailyValue}>
                          {row.billingProvider || "—"}
                        </td>
                        <td className={dailyCell}>{fmt(row.totalTokens)}</td>
                      </tr>
                    )),
                  )}
                </tbody>
              </table>
            </div>
          ) : (
            <p className={usageTable.empty}>
              {invalidRange
                ? t("usage.hermesUsage.daily.invalidRange")
                : missing
                  ? t("usage.hermesUsage.daily.missing")
                  : noMatches}
            </p>
          )}
        </div>
      </section>
    </>
  );
}
