import { describe, expect, it, vi } from "vitest";

describe("bounded Intl reuse", () => {
  it("shares native formatters across repeated dashboard renders", async () => {
    vi.resetModules();
    const NativeNumberFormat = Intl.NumberFormat;
    const construct = vi
      .spyOn(Intl, "NumberFormat")
      .mockImplementation(
        (locale, options) => new NativeNumberFormat(locale, options),
      );
    try {
      const { getNumberFormatter } = await import("@/lib/intlFormatters");
      for (let i = 0; i < 10_000; i++) {
        expect(getNumberFormatter("de-DE").format(1234)).toBe("1.234");
      }
      expect(construct).toHaveBeenCalledTimes(1);
      const first = getNumberFormatter("en-US", { maximumFractionDigits: 0 });
      for (let i = 1; i <= 40; i++) {
        getNumberFormatter("en-US", {
          minimumIntegerDigits: i < 21 ? i : i - 20,
          useGrouping: i < 21,
        });
      }
      expect(
        getNumberFormatter("en-US", { maximumFractionDigits: 0 }),
      ).not.toBe(first);
      expect(getNumberFormatter("zh-TW").format(1234.5)).toBe(
        new NativeNumberFormat("zh-TW").format(1234.5),
      );
    } finally {
      construct.mockRestore();
    }
  });
});

it("normalizes option order while keeping distinct locales and precision separate", async () => {
  const { getNumberFormatter } = await import("@/lib/intlFormatters");
  const first = getNumberFormatter("en-US", {
    minimumFractionDigits: 2,
    maximumFractionDigits: 2,
  });
  expect(
    getNumberFormatter("en-US", {
      maximumFractionDigits: 2,
      minimumFractionDigits: 2,
    }),
  ).toBe(first);
  expect(first.format(1234.567)).toBe("1,234.57");
  expect(
    getNumberFormatter("en-US", { maximumFractionDigits: 0 }).format(1234.567),
  ).toBe("1,235");
  expect(
    getNumberFormatter("de-DE", { maximumFractionDigits: 2 }).format(1234.567),
  ).toBe("1.234,57");
});
