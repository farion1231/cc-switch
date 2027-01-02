import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { getLocaleFromLanguage, getResolvedLang } from "../../../format";

/** 大数的单位：中日韩按万、亿，其余语言和用量页一样用 K / M / B */
const UNITS_BY_LANGUAGE: Record<string, [number, string][]> = {
  zh: [
    [1e8, "亿"],
    [1e4, "万"],
  ],
  "zh-TW": [
    [1e8, "億"],
    [1e4, "萬"],
  ],
  ja: [
    [1e8, "億"],
    [1e4, "万"],
  ],
  ko: [
    [1e8, "억"],
    [1e4, "만"],
  ],
};
const DEFAULT_UNITS: [number, string][] = [
  [1e9, "B"],
  [1e6, "M"],
  [1e3, "K"],
];

export interface AnnualNumberParts {
  number: string;
  /** 不够一个单位时是空串 */
  unit: string;
}

function parseDateKey(dateKey: string): Date {
  const [year, month, day] = dateKey.split("-").map(Number);
  return new Date(year, month - 1, day);
}

/** 年度报告各屏共用的数字和日期写法，跟随界面语言 */
export function useAnnualFormat() {
  const { i18n } = useTranslation();
  const lang = getResolvedLang(i18n);

  return useMemo(() => {
    const locale = getLocaleFromLanguage(lang);
    const units =
      UNITS_BY_LANGUAGE[locale] ??
      UNITS_BY_LANGUAGE[locale.split("-")[0]] ??
      DEFAULT_UNITS;
    const separator = units === DEFAULT_UNITS ? "" : " ";
    /** 默认去掉末尾的 0；minDigits 用来让一组数字小数位一致 */
    const number = (value: number, digits: number, minDigits = 0) =>
      new Intl.NumberFormat(locale, {
        maximumFractionDigits: digits,
        minimumFractionDigits: minDigits,
      }).format(value);
    const date = (value: Date, options: Intl.DateTimeFormatOptions) =>
      new Intl.DateTimeFormat(locale, options).format(value);

    /** 大字用的写法：数字和单位分开，数字最多三位有效数字 */
    const compactParts = (value: number): AnnualNumberParts => {
      const digitsOf = (scaled: number) =>
        scaled >= 100 ? 0 : scaled >= 10 ? 1 : 2;
      for (let i = 0; i < units.length; i++) {
        const [size, unit] = units[i];
        // 999.6M 进位成 1000M 时改用上一级单位
        const bigger = units[i - 1];
        if (value < size) continue;
        const scaled = value / size;
        const rounded = Number(scaled.toFixed(digitsOf(scaled)));
        if (bigger && rounded * size >= bigger[0]) {
          return {
            number: number(rounded * (size / bigger[0]), 2),
            unit: bigger[1],
          };
        }
        return { number: number(rounded, digitsOf(scaled)), unit };
      }
      return { number: number(Math.round(value), 0), unit: "" };
    };

    return {
      locale,
      number,
      /** 整数，带千分位 */
      int: (value: number) => number(Math.round(value), 0),
      compactParts,
      /** 正文里的大数：149 亿、1.14B */
      compact: (value: number) => {
        const { number: text, unit } = compactParts(value);
        return unit ? `${text}${separator}${unit}` : text;
      },
      /** 0..1 → 百分比；digits 是最多几位小数。不是 0 但四舍五入成 0 的写成 <1% */
      percent: (share: number, digits = 0, minDigits = 0) => {
        const smallest = 1 / 10 ** (digits + 2);
        const format = new Intl.NumberFormat(locale, {
          style: "percent",
          maximumFractionDigits: digits,
          minimumFractionDigits: minDigits,
        });
        return share > 0 && share < smallest / 2
          ? `<${format.format(smallest)}`
          : format.format(share);
      },
      /** YYYY-MM-DD → 11月18日 / Nov 18 */
      monthDay: (dateKey: string) =>
        date(parseDateKey(dateKey), { month: "long", day: "numeric" }),
      /** YYYY-MM-DD → 11月18日 / Nov 18，月份用缩写 */
      monthDayMedium: (dateKey: string) =>
        date(parseDateKey(dateKey), { month: "short", day: "numeric" }),
      /** YYYY-MM-DD → 大字用的短日期：11.18 / 11/18 / 18.11. */
      monthDayShort: (dateKey: string) =>
        locale.startsWith("zh")
          ? dateKey.slice(5).replace("-", ".")
          : date(parseDateKey(dateKey), { month: "numeric", day: "numeric" }),
      /** YYYY-MM-DD → 带年份 */
      fullDate: (dateKey: string) =>
        date(parseDateKey(dateKey), {
          year: "numeric",
          month: "long",
          day: "numeric",
        }),
      monthShort: (monthIndex: number) =>
        date(new Date(2026, monthIndex, 1), { month: "short" }),
      /** 0 = 周一；2026-01-05 是周一 */
      weekdayShort: (weekday: number) =>
        date(new Date(2026, 0, 5 + weekday), { weekday: "short" }),
      weekdayLong: (weekday: number) =>
        date(new Date(2026, 0, 5 + weekday), { weekday: "long" }),
    };
  }, [lang]);
}
