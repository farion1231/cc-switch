// Intl formatters retain native ICU state. Reuse the small set used by a live
// dashboard, but bound the cache even if callers supply arbitrary locales/options.
const MAX_FORMATTERS = 32;
const numberFormatters = new Map<string, Intl.NumberFormat>();

export function getNumberFormatter(
  locale?: string,
  options: Intl.NumberFormatOptions = {},
): Intl.NumberFormat {
  const key = JSON.stringify([
    locale ?? null,
    Object.entries(options).sort(([left], [right]) =>
      left < right ? -1 : left > right ? 1 : 0,
    ),
  ]);
  const cached = numberFormatters.get(key);
  if (cached) return cached;
  const formatter = new Intl.NumberFormat(locale, options);
  if (numberFormatters.size >= MAX_FORMATTERS) {
    numberFormatters.delete(numberFormatters.keys().next().value!);
  }
  numberFormatters.set(key, formatter);
  return formatter;
}
