import { describe, expect, it } from "vitest";
import en from "@/i18n/locales/en.json";
import de from "@/i18n/locales/de.json";
import ru from "@/i18n/locales/ru.json";
import zh from "@/i18n/locales/zh.json";
import zhTW from "@/i18n/locales/zh-TW.json";
import ja from "@/i18n/locales/ja.json";
import ko from "@/i18n/locales/ko.json";
import tr from "@/i18n/locales/tr.json";

const locales = {
  en,
  de,
  ru,
  zh,
  "zh-TW": zhTW,
  ja,
  ko,
  tr,
};

type Lang = keyof typeof locales;

const EXPECTED_LEFT: Record<Lang, string> = {
  en: "Key left {{value}}",
  de: "Restlimit {{value}}",
  ru: "Осталось {{value}}",
  zh: "Key 剩余 {{value}}",
  "zh-TW": "Key 剩餘 {{value}}",
  ja: "残り上限 {{value}}",
  ko: "남은 한도 {{value}}",
  tr: "Kalan limit {{value}}",
};

const EXPECTED_FULL: Record<Lang, string> = {
  en: "Remaining limit {{value}}",
  de: "Verbleibendes Limit {{value}}",
  ru: "Остаток лимита {{value}}",
  zh: "剩余额度 {{value}}",
  "zh-TW": "剩餘額度 {{value}}",
  ja: "残り上限 {{value}}",
  ko: "남은 한도 {{value}}",
  tr: "Kalan limit {{value}}",
};

const EXPECTED_USED: Record<Lang, string> = {
  en: "Used {{value}}",
  de: "Verbraucht {{value}}",
  ru: "Потрачено {{value}}",
  zh: "已用 {{value}}",
  "zh-TW": "已用 {{value}}",
  ja: "使用済み {{value}}",
  ko: "사용됨 {{value}}",
  tr: "Kullanılan {{value}}",
};

describe("OpenRouter key limit locale labels", () => {
  it("defines short main labels and full tooltip labels in every supported locale", () => {
    for (const lang of Object.keys(locales) as Lang[]) {
      const quota = locales[lang].quota;
      expect(quota.remainingLimit, lang + " remainingLimit").toBe(
        EXPECTED_LEFT[lang],
      );
      expect(quota.remainingLimitFull, lang + " remainingLimitFull").toBe(
        EXPECTED_FULL[lang],
      );
      expect(quota.usedAmount, lang + " usedAmount").toBe(EXPECTED_USED[lang]);

      for (const key of [
        "remainingLimit",
        "remainingLimitFull",
        "usedAmount",
      ] as const) {
        expect(quota[key], lang + " " + key).toContain("{{value}}");
      }

      expect(quota.remainingLimit).not.toBe(quota.balance);
      expect(quota.remainingLimitFull).not.toBe(quota.balance);
    }
  });
});
