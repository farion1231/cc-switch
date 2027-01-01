/** 周一为一周第一天：0 = 周一 … 6 = 周日 */
export function weekdayIndex(date: Date): number {
  return (date.getDay() + 6) % 7;
}

/** 按有数据的天的四分位分档，避免个别高峰日把其余格子都压成最浅 */
export function buildHeatThresholds(values: (number | null)[]): number[] {
  const sorted = values
    .filter((v): v is number => v != null)
    .sort((a, b) => a - b);
  if (sorted.length === 0) return [Infinity, Infinity, Infinity];
  const at = (q: number) =>
    sorted[Math.min(sorted.length - 1, Math.floor(sorted.length * q))];
  return [at(0.25), at(0.5), at(0.75)];
}

/** 0 档是没有数据，1–4 档对应 --heat-1…4 */
export function heatLevelOf(
  value: number | null,
  thresholds: number[],
): 0 | 1 | 2 | 3 | 4 {
  if (value == null) return 0;
  if (value <= thresholds[0]) return 1;
  if (value <= thresholds[1]) return 2;
  if (value <= thresholds[2]) return 3;
  return 4;
}
