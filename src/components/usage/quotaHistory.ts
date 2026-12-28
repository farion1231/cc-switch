import { z } from "zod";
import type { SubscriptionQuota } from "@/types/subscription";

const time = z.number().int().positive().max(8.64e15);
const percent = z.number().min(0).max(100).nullable();
const sample = z.object({
  at: time,
  weekly: percent,
  reset: time.nullable(),
  fiveHour: percent,
});
export type Sample = z.infer<typeof sample>;

const history = z.array(
  z.object({
    provider: z.enum(["codex_oauth", "claude_official"]),
    id: z.string().min(1),
    since: time.nullable(),
    samples: z.array(sample),
  }),
);
export type HistoryEntry = z.infer<typeof history>[number];
export type Account = Pick<HistoryEntry, "provider" | "id">;

const WEEK = 7 * 86_400_000;
// Keep storage bounded even if a card refreshes more often than the recorder.
const MAX_SAMPLES = 2_016;
const KEY = "cc-switch.usage.quotaHistory.v1";

export function matches(a: Account, b: Account) {
  return a.provider === b.provider && a.id === b.id;
}

function prune(entries: HistoryEntry[]) {
  const cutoff = Date.now() - 2 * WEEK;
  return entries
    .map((entry) => ({
      ...entry,
      samples: entry.samples.filter((s) => s.at >= cutoff).slice(-MAX_SAMPLES),
    }))
    .filter((entry) => entry.since || entry.samples.length);
}

export function saveHistory(entries: HistoryEntry[]) {
  const next = prune(entries);
  if (next.length) localStorage.setItem(KEY, JSON.stringify(next));
  else localStorage.removeItem(KEY);
  return next;
}

export function loadHistory(): HistoryEntry[] {
  try {
    const raw = localStorage.getItem(KEY);
    if (!raw) return [];
    const entries = history.parse(JSON.parse(raw));
    const next = prune(entries);
    if (JSON.stringify(next) !== raw) saveHistory(next);
    return next;
  } catch {
    return [];
  }
}

// Keep only the two shared windows. A model-specific tier must never be
// mistaken for the account's weekly allowance.
export function toSample(quota: SubscriptionQuota): Sample | null {
  const at = quota.queriedAt;
  if (
    !quota.success ||
    !at ||
    !Number.isSafeInteger(at) ||
    at < 0 ||
    at > Date.now()
  )
    return null;
  const tier = (name: string) => quota.tiers.find((t) => t.name === name);
  const remaining = (name: string) => {
    const used = tier(name)?.utilization;
    return typeof used === "number" && used >= 0 && used <= 100
      ? 100 - used
      : null;
  };
  const weekly = remaining("seven_day");
  const fiveHour = remaining("five_hour");
  if (weekly == null && fiveHour == null) return null;
  const reset = Date.parse(tier("seven_day")?.resetsAt ?? "");
  return {
    at,
    weekly,
    fiveHour,
    reset: weekly != null && reset > at && reset <= at + WEEK ? reset : null,
  };
}

export function appendSample(
  entries: HistoryEntry[],
  account: Account,
  point: Sample,
) {
  const entry = entries.find((e) => matches(e, account));
  // queriedAt can be the time of a cached result. Never re-date or replay it.
  if (
    !entry?.since ||
    point.at < entry.since ||
    point.at <= (entry.samples.at(-1)?.at ?? 0)
  )
    return entries;
  return entries.map((e) =>
    e === entry ? { ...e, samples: [...e.samples, point] } : e,
  );
}

// Only the most recent uninterrupted decline with a known, unchanged reset.
// A refill, even within a single window, starts a new baseline.
export function estimateWindow(samples: Sample[]) {
  const last = samples.at(-1);
  if (!last?.reset || last.weekly == null) return null;
  let start = last.at;
  let remaining = last.weekly;
  for (let i = samples.length - 2; i >= 0; i--) {
    const prev = samples[i];
    if (
      prev.reset !== last.reset ||
      prev.weekly == null ||
      prev.weekly < remaining
    )
      break;
    start = prev.at;
    remaining = prev.weekly;
  }
  const drop = remaining - last.weekly;
  return drop >= 5
    ? { start, end: last.at, from: remaining, to: last.weekly, drop }
    : null;
}
