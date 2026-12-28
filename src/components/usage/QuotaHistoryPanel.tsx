import { useState } from "react";
import { useTranslation } from "react-i18next";
import {
  CartesianGrid,
  Line,
  LineChart,
  ResponsiveContainer,
  Tooltip,
  XAxis,
  YAxis,
} from "recharts";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { useQuotaAccounts, useQuotaHistory } from "./QuotaRecorder";
import {
  estimateWindow,
  matches,
  type Account,
  type Sample,
} from "./quotaHistory";
import { TablePagination } from "./TablePagination";
import { getLocaleFromLanguage } from "./format";

const PAGE = 20;
const accountKey = (a: Account) => a.provider + ":" + a.id;

export function QuotaHistoryPanel() {
  const { t } = useTranslation();
  const { entries, update } = useQuotaHistory();
  const { accounts, loading, manual } = useQuotaAccounts(true);
  const [selected, setSelected] = useState("");
  const [confirm, setConfirm] = useState(false);
  const current =
    accounts.find((a) => accountKey(a) === selected) ??
    accounts.find((a) => entries.some((e) => matches(e, a) && e.since)) ??
    accounts[0];
  const entry = current && entries.find((e) => matches(e, current));

  function toggle(on: boolean) {
    const { provider, id } = current;
    setSelected(accountKey(current));
    update((all) => [
      ...all.filter((e) => !matches(e, current)),
      {
        provider,
        id,
        since: on ? Date.now() : null,
        samples: all.find((e) => matches(e, current))?.samples ?? [],
      },
    ]);
  }

  return (
    <div className="mx-auto max-w-4xl space-y-5 text-body text-fg-1">
      <div className="flex flex-wrap items-center gap-3">
        {current ? (
          <>
            <Select value={accountKey(current)} onValueChange={setSelected}>
              <SelectTrigger
                className="max-w-xs"
                aria-label={t("usage.quotaHistory.account")}
              >
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {accounts.map((a) => (
                  <SelectItem key={accountKey(a)} value={accountKey(a)}>
                    {a.label}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
            <label className="flex items-center gap-2">
              <Switch checked={!!entry?.since} onCheckedChange={toggle} />
              {t("usage.quotaHistory.record")}
            </label>
          </>
        ) : (
          <span>
            {t(loading ? "common.loading" : "usage.quotaHistory.noAccount")}
          </span>
        )}
        {entries.length > 0 && (
          <Button
            variant="quiet"
            size="compact"
            className="ms-auto"
            onClick={() => setConfirm(true)}
          >
            {t("usage.quotaHistory.clear")}
          </Button>
        )}
      </div>
      <p className="text-fg-2">
        {t(manual ? "usage.quotaHistory.manual" : "usage.quotaHistory.help")}
      </p>
      {!!entry?.samples.length && (
        <HistoryChart key={accountKey(entry)} samples={entry.samples} />
      )}
      {entry?.since && !entry.samples.length && (
        <p className="text-fg-3">{t("usage.quotaHistory.waiting")}</p>
      )}
      <ConfirmDialog
        isOpen={confirm}
        title={t("usage.quotaHistory.clear")}
        message={t("usage.quotaHistory.confirm")}
        confirmText={t("common.clear")}
        onCancel={() => setConfirm(false)}
        onConfirm={() => {
          update(() => []);
          setConfirm(false);
        }}
      />
    </div>
  );
}

function HistoryChart({ samples }: { samples: Sample[] }) {
  const { t, i18n } = useTranslation();
  const locale = getLocaleFromLanguage(
    i18n.resolvedLanguage || i18n.language || "en",
  );
  const date = new Intl.DateTimeFormat(locale, {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
  const percent = (n: number | null) =>
    n == null
      ? "—"
      : n.toLocaleString(locale, { maximumFractionDigits: 2 }) + "%";
  const [page, setPage] = useState(0);
  const totalPages = Math.ceil(samples.length / PAGE);
  const start = Math.min(page, totalPages - 1) * PAGE;
  const rows = samples
    .slice()
    .reverse()
    .slice(start, start + PAGE);
  const [tier, setTier] = useState<"weekly" | "fiveHour">("weekly");
  const tiers = (["weekly", "fiveHour"] as const).filter((key) =>
    samples.some((s) => s[key] != null),
  );
  const active = tiers.includes(tier) ? tier : tiers[0];
  const labels = {
    weekly: t("subscription.sevenDay"),
    fiveHour: t("subscription.fiveHour"),
  };
  const range = estimateWindow(samples);
  return (
    <>
      <section className="space-y-3 rounded-panel border border-border bg-surface p-4">
        <div className="flex items-center gap-2">
          <h2 className="me-auto text-section">
            {t("usage.quotaHistory.remaining")}
          </h2>
          {tiers.map((key) => (
            <Button
              key={key}
              variant={active === key ? "neutral" : "quiet"}
              size="compact"
              aria-pressed={active === key}
              onClick={() => setTier(key)}
            >
              {labels[key]}
            </Button>
          ))}
        </div>
        <ResponsiveContainer width="100%" height={190}>
          <LineChart
            data={samples}
            margin={{ top: 8, right: 16, bottom: 0, left: 0 }}
          >
            <CartesianGrid vertical={false} stroke="var(--chart-grid)" />
            <XAxis
              dataKey="at"
              type="number"
              domain={["dataMin", "dataMax"]}
              tickFormatter={(ms) => date.format(ms)}
              minTickGap={30}
              fontSize={11}
            />
            <YAxis
              domain={[0, 100]}
              width={44}
              tickFormatter={percent}
              fontSize={11}
            />
            <Tooltip
              labelFormatter={(ms) => date.format(Number(ms))}
              formatter={(value) => percent(Number(value))}
              contentStyle={{
                background: "var(--bg-card)",
                borderColor: "hsl(var(--border))",
              }}
            />
            <Line
              dataKey={active}
              name={labels[active]}
              type="stepAfter"
              stroke="var(--chart-usage)"
              strokeWidth={2}
              dot={samples.length < 40 ? { r: 2 } : false}
              isAnimationActive={false}
            />
          </LineChart>
        </ResponsiveContainer>
      </section>
      {active === "weekly" &&
        (range ? (
          <Estimate
            key={range.start + ":" + range.end}
            range={range}
            locale={locale}
            date={date}
          />
        ) : (
          <p className="text-fg-2">{t("usage.quotaHistory.minimum")}</p>
        ))}
      <div className="overflow-x-auto rounded-panel border border-border bg-surface">
        <table className="w-full text-start text-caption tabular-nums">
          <thead className="bg-subtle text-fg-2">
            <tr>
              {[
                t("usage.quotaHistory.time"),
                labels.fiveHour,
                labels.weekly,
                t("usage.quotaHistory.reset"),
              ].map((label) => (
                <th className="px-4 py-2 text-start font-medium" key={label}>
                  {label}
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {rows.map((row) => (
              <tr className="border-t border-border" key={row.at}>
                <td className="px-4 py-2">{date.format(row.at)}</td>
                <td className="px-4 py-2">{percent(row.fiveHour)}</td>
                <td className="px-4 py-2">{percent(row.weekly)}</td>
                <td className="px-4 py-2">
                  {row.reset ? date.format(row.reset) : "—"}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
        <TablePagination
          page={start / PAGE}
          total={samples.length}
          totalPages={totalPages}
          onPageChange={setPage}
        />
      </div>
    </>
  );
}

function Estimate({
  range,
  locale,
  date,
}: {
  range: NonNullable<ReturnType<typeof estimateWindow>>;
  locale: string;
  date: Intl.DateTimeFormat;
}) {
  const { t } = useTranslation();
  const [input, setInput] = useState("");
  const total = Math.round((Number(input) * 100) / range.drop);
  return (
    <section className="space-y-2 rounded-panel border border-border bg-surface p-4">
      <h2 className="text-section">{t("usage.quotaHistory.estimate")}</h2>
      <p>
        {date.format(range.start)} · {range.from.toLocaleString(locale)}% →{" "}
        {date.format(range.end)} · {range.to.toLocaleString(locale)}%
      </p>
      <div className="flex flex-wrap items-center gap-3">
        <label className="flex flex-wrap items-center gap-2">
          {t("usage.quotaHistory.tokens")}
          <Input
            className="w-40"
            inputMode="numeric"
            value={input}
            onChange={(e) => setInput(e.target.value)}
          />
        </label>
        <output className="text-section tabular-nums">
          {/^\d+$/.test(input) && Number.isSafeInteger(total) && total > 0
            ? "≈ " + total.toLocaleString(locale) + " Tokens"
            : "—"}
        </output>
      </div>
      <p className="text-caption text-fg-2">{t("usage.quotaHistory.caveat")}</p>
    </section>
  );
}
