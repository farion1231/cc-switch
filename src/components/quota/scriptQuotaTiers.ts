import type { UsageData } from "@/types";
import type { QuotaTier } from "@/types/subscription";

function isPercentage(value: unknown): value is number {
  return typeof value === "number" && value >= 0 && value <= 100;
}

// A script opts in for the entire result. Mixed results keep the existing
// multi-plan view so balance and invalid-account rows remain visible.
export function scriptQuotaTiers(data: UsageData[]): QuotaTier[] | null {
  const tiers: QuotaTier[] = [];
  for (const row of data) {
    if (row.unit !== "%" || row.isValid === false || !row.extra) return null;

    let extra: { displayMode?: unknown; resetsAt?: unknown } | null;
    try {
      extra = JSON.parse(row.extra);
    } catch {
      return null;
    }
    if (extra?.displayMode !== "token_plan") return null;

    const used =
      row.used ?? (isPercentage(row.remaining) ? 100 - row.remaining : null);
    if (!isPercentage(used)) return null;

    const resetsAt = extra.resetsAt;
    tiers.push({
      name: row.planName?.trim() || "—",
      utilization: used,
      resetsAt:
        typeof resetsAt === "string" && Number.isFinite(Date.parse(resetsAt))
          ? resetsAt
          : null,
      paceWindow: row.paceWindow,
    });
  }
  return tiers.length ? tiers : null;
}
