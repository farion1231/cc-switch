import { Fragment, useId, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { ChevronDown } from "lucide-react";
import { Button } from "@/components/ui/button";
import { usageApi } from "@/lib/api/usage";
import { cn } from "@/lib/utils";
import type { HermesUsageRow } from "@/types/usage";
import { fmtInt, formatTokensCompact, getLocaleFromLanguage } from "./format";
import { usageTable } from "./usageTable";
import { HermesDailyTokens } from "./HermesDailyTokens";

const composition = [
  ["inputTokens", "usage.input"],
  ["outputTokens", "usage.output"],
  ["cacheReadTokens", "usage.hermesUsage.cacheRead"],
  ["cacheWriteTokens", "usage.logColumns.cacheWrite"],
  ["reasoningTokens", "usage.hermesUsage.reasoning"],
] as const;
const countFields = [
  "apiCalls",
  "totalTokens",
  ...composition.map(([field]) => field),
] as const;
const costFields = [
  ["actualCostUsd", "usage.hermesUsage.reported"],
  ["estimatedCostUsd", "usage.hermesUsage.estimate"],
] as const;

function addUsage(total: HermesUsageRow, row: HermesUsageRow) {
  for (const field of countFields) total[field] += row[field];
  for (const [field] of costFields) {
    if (row[field] != null && !row.subscriptionIncluded)
      total[field] = (total[field] ?? 0) + row[field];
  }
  return total;
}

function usageOptions(
  rows: HermesUsageRow[],
  field: "model" | "billingProvider",
) {
  const counts = new Map<string, number>();
  for (const row of rows)
    counts.set(row[field], (counts.get(row[field]) ?? 0) + row.apiCalls);
  return Array.from(counts, ([name, count]) => ({ name, count })).sort(
    (a, b) => b.count - a.count || a.name.localeCompare(b.name),
  );
}

export function useHermesUsage(enabled: boolean) {
  const { t } = useTranslation();
  const [selected, setSelected] = useState<string | null>();
  const [provider, setProvider] = useState<string>();
  const [model, setModel] = useState<string>();
  const [refresh, setRefresh] = useState(0);
  const query = useQuery({
    queryKey: ["hermes-usage"],
    queryFn: usageApi.getHermesUsage,
    enabled,
    retry: false,
    refetchInterval: false,
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  });
  const profiles = enabled ? (query.data ?? []) : [];
  const profile =
    profiles.length > 1
      ? profiles.find(({ name }) => name === selected)
      : undefined;
  const scope = profile ? [profile] : profiles;
  const scopedRows = scope.flatMap(({ rows }) => rows ?? []);
  const providerOptions = usageOptions(scopedRows, "billingProvider");
  const activeProvider = providerOptions.some(({ name }) => name === provider)
    ? provider
    : undefined;
  const modelOptions = (name: string | undefined) =>
    usageOptions(
      name === undefined
        ? scopedRows
        : scopedRows.filter(({ billingProvider }) => name === billingProvider),
      "model",
    );
  const activeModel = modelOptions(activeProvider).some(
    ({ name }) => name === model,
  )
    ? model
    : undefined;
  const pickScope = (
    nextProvider: string | undefined,
    nextModel: string | undefined,
  ) => {
    setProvider(nextProvider);
    setModel(nextModel);
  };
  const changeProfile = (name: string | null | undefined) => {
    setSelected(name);
    pickScope(undefined, undefined);
  };
  const labelFor = (name: string | null | undefined) =>
    name === undefined
      ? t("usage.hermesUsage.allProfiles")
      : (name ?? t("usage.hermesUsage.defaultProfile"));
  return {
    profiles,
    profile,
    scope,
    scopedRows,
    query,
    refresh,
    profileLabel: labelFor(profile?.name),
    profileOptions: [
      { name: undefined, label: labelFor(undefined) },
      ...profiles.map(({ name }) => ({ name, label: labelFor(name) })),
    ],
    changeProfile,
    providerOptions,
    modelOptions,
    activeProvider,
    activeModel,
    pickScope,
    refreshUsage: () => {
      setRefresh((value) => value + 1);
      void query.refetch();
    },
  };
}

function TokenComposition({
  row,
  locale,
}: {
  row: HermesUsageRow;
  locale: string;
}) {
  const { t } = useTranslation();
  return (
    <dl className="grid grid-cols-2 gap-x-4 gap-y-2 text-caption sm:grid-cols-5">
      {composition.map(([field, label]) => (
        <div key={field}>
          <dt className="text-fg-2">{t(label)}</dt>
          <dd className="tabular-nums">{fmtInt(row[field], locale)}</dd>
        </div>
      ))}
    </dl>
  );
}

function CumulativeModels({
  rows,
  locale,
}: {
  rows: HermesUsageRow[];
  locale: string;
}) {
  const { t } = useTranslation();
  const [expanded, setExpanded] = useState<string[]>([]);
  const detailsId = useId();
  const names = new Set<string>();
  const repeated = new Set<string>();
  for (const row of rows) {
    if (names.has(row.model)) repeated.add(row.model);
    names.add(row.model);
  }
  return (
    <div className={usageTable.scroller}>
      <table
        className={usageTable.table}
        aria-label={t("usage.hermesUsage.title")}
      >
        <thead>
          <tr className={usageTable.headRow}>
            {[
              "usage.model",
              "usage.tokens",
              "usage.hermesUsage.calls",
              "usage.hermesUsage.cost",
            ].map((key) => (
              <th
                key={key}
                scope="col"
                className={cn(usageTable.th, "whitespace-normal px-2 sm:px-4")}
              >
                {t(key)}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {rows.map((row, index) => {
            const key = JSON.stringify([
              row.model,
              row.billingProvider,
              row.task,
              row.subscriptionIncluded,
            ]);
            const open = expanded.includes(key);
            const id = `${detailsId}-${index}`;
            const task = row.task
              ? t("usage.hermesUsage.aux", { task: row.task })
              : t("usage.hermesUsage.main");
            const route = `${row.billingProvider || "—"} · ${task}${row.subscriptionIncluded ? ` · ${t("usage.hermesUsage.included")}` : ""}`;
            return (
              <Fragment key={key}>
                <tr className={usageTable.row}>
                  <td
                    className={cn(
                      usageTable.td,
                      "whitespace-normal px-2 sm:px-4",
                    )}
                  >
                    <button
                      type="button"
                      aria-expanded={open}
                      aria-controls={open ? id : undefined}
                      title={`${row.model || "—"} · ${route}`}
                      className="flex w-full items-center gap-1.5 rounded-control text-start focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                      onClick={() =>
                        setExpanded((prev) =>
                          open
                            ? prev.filter((item) => item !== key)
                            : [...prev, key],
                        )
                      }
                    >
                      <ChevronDown
                        aria-hidden="true"
                        className={cn(
                          "h-3.5 w-3.5 shrink-0 text-fg-2",
                          !open && "-rotate-90",
                        )}
                      />
                      <span className="min-w-0 [overflow-wrap:anywhere]">
                        <span className="font-mono text-caption">
                          {row.model || "—"}
                        </span>
                        {repeated.has(row.model) && (
                          <span className="block text-caption text-fg-2">
                            {route}
                          </span>
                        )}
                      </span>
                    </button>
                  </td>
                  <td
                    className={cn(usageTable.td, "px-2 tabular-nums sm:px-4")}
                  >
                    {fmtInt(row.totalTokens, locale)}
                  </td>
                  <td
                    className={cn(usageTable.td, "px-2 tabular-nums sm:px-4")}
                  >
                    {fmtInt(row.apiCalls, locale)}
                  </td>
                  <td
                    className={cn(
                      usageTable.td,
                      "whitespace-normal px-2 sm:px-4",
                    )}
                  >
                    {cost(row, locale, t, true)}
                  </td>
                </tr>
                {open && (
                  <tr id={id} className={usageTable.row}>
                    <td
                      colSpan={4}
                      className="bg-subtle px-4 py-2 text-body [overflow-wrap:anywhere]"
                    >
                      <p className="mb-2 text-caption text-fg-2">
                        {t("usage.hermesUsage.billingProvider")}:{" "}
                        {row.billingProvider || "—"} · {task}
                      </p>
                      <TokenComposition row={row} locale={locale} />
                    </td>
                  </tr>
                )}
              </Fragment>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}

function cost(
  row: HermesUsageRow,
  locale: string,
  t: ReturnType<typeof useTranslation>["t"],
  showSubscription: boolean,
) {
  if (showSubscription && row.subscriptionIncluded)
    return t("usage.hermesUsage.included");
  const usd = new Intl.NumberFormat(locale, {
    style: "currency",
    currency: "USD",
    maximumFractionDigits: 8,
  });
  const amounts = costFields.flatMap(([field, label]) =>
    row[field] == null
      ? []
      : [
          <div key={field} className="text-caption">
            <span className="text-fg-2">{t(label)}:</span>{" "}
            <span className="whitespace-nowrap tabular-nums">
              {usd.format(row[field])}
            </span>
          </div>,
        ],
  );
  return amounts.length ? amounts : "—";
}

function CumulativeOverview({
  totals,
  locale,
}: {
  totals: HermesUsageRow;
  locale: string;
}) {
  const { t } = useTranslation();
  const [more, setMore] = useState(false);
  const id = useId();
  return (
    <section
      aria-label={t("usage.hermesUsage.overview")}
      className="relative border-b border-border"
    >
      <dl className="grid grid-cols-[1fr_0.8fr_1.2fr] px-1 sm:grid-cols-3">
        {[
          [
            t("usage.hermesUsage.cumulativeTokens"),
            <span
              title={fmtInt(totals.totalTokens, locale)}
              className="text-metric leading-7 tabular-nums"
            >
              {formatTokensCompact(totals.totalTokens, locale)}
            </span>,
          ],
          [
            t("usage.hermesUsage.calls"),
            <span className="text-metric leading-7 tabular-nums">
              {fmtInt(totals.apiCalls, locale)}
            </span>,
          ],
          [t("usage.hermesUsage.cost"), cost(totals, locale, t, false)],
        ].map(([label, value], index) => (
          <div key={index} className="min-w-0 px-2 pb-3.5 pt-2.5 sm:px-3">
            <dt className="text-caption text-fg-2">{label}</dt>
            <dd className="mt-0.5 min-w-0 [overflow-wrap:anywhere]">{value}</dd>
          </div>
        ))}
      </dl>
      {more && (
        <div id={id} className="border-t border-border px-4 pb-4 pt-2">
          <TokenComposition row={totals} locale={locale} />
        </div>
      )}
      <Button
        type="button"
        variant="neutral"
        size="icon"
        aria-label={t("usage.metrics.more")}
        title={t("usage.metrics.more")}
        aria-expanded={more}
        aria-controls={more ? id : undefined}
        onClick={() => setMore(!more)}
        className="absolute bottom-0 left-1/2 z-10 h-6 w-6 -translate-x-1/2 translate-y-1/2 rounded-full p-0"
      >
        <ChevronDown
          aria-hidden="true"
          className={cn("h-3.5 w-3.5", more && "rotate-180")}
        />
      </Button>
    </section>
  );
}

export function HermesUsagePanel({
  usage,
}: {
  usage: ReturnType<typeof useHermesUsage>;
}) {
  const { t, i18n } = useTranslation();
  const locale = getLocaleFromLanguage(i18n.resolvedLanguage || i18n.language);
  const {
    query,
    profiles,
    profile,
    scope,
    scopedRows,
    activeProvider,
    activeModel,
    refresh,
  } = usage;
  const unavailable = scope.filter(({ rows }) => rows === null).length;
  const matches = (row: { model: string; billingProvider: string }) =>
    (activeProvider === undefined || row.billingProvider === activeProvider) &&
    (activeModel === undefined || row.model === activeModel);
  const groups = new Map<string, HermesUsageRow>();
  for (const row of scopedRows.filter(matches)) {
    const key = JSON.stringify([
      row.model,
      row.billingProvider,
      row.task,
      row.subscriptionIncluded,
    ]);
    const group = groups.get(key);
    if (group) addUsage(group, row);
    else groups.set(key, { ...row });
  }
  const rows = [...groups.values()].sort(
    (a, b) => b.totalTokens - a.totalTokens,
  );
  const first = rows[0];
  const totals = first
    ? rows.slice(1).reduce(addUsage, {
        ...first,
        actualCostUsd: first.subscriptionIncluded ? null : first.actualCostUsd,
        estimatedCostUsd: first.subscriptionIncluded
          ? null
          : first.estimatedCostUsd,
      })
    : undefined;

  return (
    <>
      {query.isFetching && !totals && (
        <p role="status" className={usageTable.empty}>
          {t("common.loading")}
        </p>
      )}
      {(query.isError || (unavailable > 0 && unavailable === scope.length)) && (
        <p role="alert" className={usageTable.empty}>
          {query.isError
            ? t("usage.hermesUsage.discoveryFailed")
            : t("usage.hermesUsage.unavailable")}
        </p>
      )}
      {!query.isPending && !query.isError && profiles.length === 0 && (
        <p className={usageTable.empty}>{t("usage.hermesUsage.noProfiles")}</p>
      )}
      {scope.length > unavailable && !totals && (
        <p className={usageTable.empty}>{t("usage.hermesUsage.empty")}</p>
      )}
      {totals ? (
        <HermesDailyTokens
          key={JSON.stringify([
            profile?.name,
            !!profile,
            refresh,
            query.dataUpdatedAt,
          ])}
          profile={profile?.name ?? null}
          allProfiles={!profile}
          matches={matches}
          locale={locale}
          cumulativeUnavailable={unavailable}
          canRead={!query.isError && !query.isFetching}
          overview={<CumulativeOverview totals={totals} locale={locale} />}
          cumulative={<CumulativeModels rows={rows} locale={locale} />}
        />
      ) : (
        unavailable > 0 &&
        unavailable < scope.length && (
          <p role="status" className="text-body text-fg-2">
            {t("usage.hermesUsage.partialProfiles", { count: unavailable })}
          </p>
        )
      )}
    </>
  );
}
