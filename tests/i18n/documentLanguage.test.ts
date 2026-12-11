import { afterEach, describe, expect, it } from "vitest";
import i18n, { i18nReady, syncLanguageFromSettings } from "@/i18n";
import { syncDocumentLanguage } from "@/i18n/languages";

describe("document language", () => {
  afterEach(async () => {
    await i18nReady;
    localStorage.removeItem("language");
    await i18n.changeLanguage("en");
  });

  it("follows the interface language as a BCP 47 tag", async () => {
    await i18nReady;

    const expected: Array<[string, string]> = [
      ["en", "en"],
      ["zh", "zh-CN"],
      ["zh-TW", "zh-TW"],
      ["de", "de"],
      ["ja", "ja"],
      ["ko", "ko"],
      ["tr", "tr"],
      ["ru", "ru"],
    ];
    for (const [language, tag] of expected) {
      await i18n.changeLanguage(language);
      expect(document.documentElement.lang).toBe(tag);
    }
  });

  it("updates when the saved settings correct the startup language", async () => {
    await i18nReady;
    await i18n.changeLanguage("en");
    expect(document.documentElement.lang).toBe("en");

    await syncLanguageFromSettings("ja");

    expect(document.documentElement.lang).toBe("ja");
  });

  it("syncs from a stored language without i18n and ignores unknown values", () => {
    // 托盘配置页不加载 i18n，直接用主窗口存的语言
    syncDocumentLanguage("zh");
    expect(document.documentElement.lang).toBe("zh-CN");

    syncDocumentLanguage("fr");
    syncDocumentLanguage(null);
    expect(document.documentElement.lang).toBe("zh-CN");
  });
});
