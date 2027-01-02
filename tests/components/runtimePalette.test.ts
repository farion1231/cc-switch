import { describe, expect, it } from "vitest";
import { runtimeColor } from "@/components/usage/runtimePalette";
import { KNOWN_APP_TYPES } from "@/types/usage";

/** #rrggbb → OKLab，两色的直线距离接近人眼看到的差别 */
function oklab(hex: string) {
  const [r, g, b] = [1, 3, 5].map((i) => {
    const c = parseInt(hex.slice(i, i + 2), 16) / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  });
  const l = Math.cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459945 * b);
  const m = Math.cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b);
  const s = Math.cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);
  return [
    0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s,
    1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s,
    0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s,
  ];
}

describe("runtimeColor", () => {
  it("gives every usage app a color that is easy to tell apart", () => {
    const colors = KNOWN_APP_TYPES.map((app) => ({
      app,
      lab: oklab(runtimeColor(app)),
    }));
    const close = colors.flatMap((a, i) =>
      colors
        .slice(i + 1)
        .filter(
          (b) => !(Math.hypot(...a.lab.map((v, k) => v - b.lab[k])) >= 0.12),
        )
        .map((b) => `${a.app} / ${b.app}`),
    );
    expect(close).toEqual([]);
  });

  it("returns a stable color for an app it does not know", () => {
    expect(runtimeColor("new-cli")).toBe(runtimeColor("new-cli"));
    expect(runtimeColor("new-cli")).toMatch(/^oklch\(/);
  });
});
